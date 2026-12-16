use std::sync::Arc;

use aide::axum::ApiRouter;
use aide::axum::routing::{get_with, patch_with, post_with};
use axum::extract::{Path, State};
use axum::{Extension, Json};
use axum_extra::extract::CookieJar;
use hyper::StatusCode;
use tower::util::option_layer;
use tracing::{instrument, warn};
use uuid::Uuid;

use super::auth::{OptionalUser, RequiredAdminUser, RequiredUser};
use crate::ComhairleState;
use crate::error::ComhairleError;
use crate::middleware::rate_limit::RateLimitLayers;
use crate::middleware::request_logging::{ClientIp, ClientUserAgent};
use crate::models::event_attendance::{self, CreateEventAttendance};
use crate::models::invites::{
    CreateInviteDTO, DailyResponseStats, InviteStatus, InviteType, PartialInvite,
};
use crate::models::users::{User, get_or_create_user_by_email};
use crate::models::{self, breakout_plan, conversation, event, scheduled_email, workflow};
use crate::routes::auth::{create_session_cookie, issue_refresh_token};
use crate::routes::event_attendances::notify_registered_participant;
use crate::routes::invites::dto::InviteDto;

pub mod dto;

/// Registers the invited user for the event as a participant and returns whether
/// they are newly registered. Someone already registered keeps their attendance,
/// role included, and still gets their reserved breakout seat resolved.
async fn register_for_invited_event(
    state: &Arc<ComhairleState>,
    event_id: Uuid,
    invite_id: Uuid,
    user: &User,
) -> Result<bool, ComhairleError> {
    let registration = event_attendance::create(
        &state.db,
        &CreateEventAttendance {
            user_id: user.id,
            event_id,
            role: "participant".to_string(),
        },
    )
    .await;

    let (newly_registered, attendance) = match registration {
        Ok(attendance) => (true, attendance),
        Err(ComhairleError::UserAlreadyRegisteredForEvent(_)) => (
            false,
            event_attendance::get_by_event_and_user(&state.db, &event_id, &user.id).await?,
        ),
        Err(error) => return Err(error),
    };

    // Best-effort: a failure here must not block registration.
    if let Err(error) = breakout_plan::ensure_user_slotted(
        &state.db,
        &event_id,
        &user.id,
        breakout_plan::is_moderator_role(&attendance.role),
        Some(invite_id),
        user.email.as_deref(),
    )
    .await
    {
        warn!("Failed to slot user into breakout plan: {error}");
    }

    Ok(newly_registered)
}

#[instrument(err(Debug), skip(state))]
async fn accept_invite(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Path((conversation_id, invite_id)): Path<(Uuid, Uuid)>,
) -> Result<(StatusCode, Json<InviteDto>), ComhairleError> {
    let invite = models::invites::get_by_id(&state.db, &invite_id).await?;
    let conversation = models::conversation::get_by_id(&state.db, &conversation_id).await?;

    // Check to see if the invite is valid
    invite.belongs_to_conversation(&conversation_id)?;
    invite.is_still_valid()?;
    invite.is_for_user(&user)?;

    if let Some(event_id) = invite.event_id {
        // A used single-use link must not register anyone else, as accepting an
        // invite is the way into an invite-mode event.
        if invite.invite_type == InviteType::SingleUse && invite.status == InviteStatus::Accepted {
            return Err(ComhairleError::InviteExpired);
        }

        let newly_registered =
            register_for_invited_event(&state, event_id, invite.id, &user).await?;
        let accepted_invite = invite.accept(&state.db, &user).await?;

        if newly_registered && let Some(email) = &user.email {
            let event =
                event::get_localized_by_id(&state.db, &event_id, &conversation.primary_locale)
                    .await?;
            notify_registered_participant(&state, &conversation, &event, &user, email).await?;
        }

        return Ok((StatusCode::OK, Json(accepted_invite.into())));
    }

    // Get the workflow to sign up to either explicitly from the invite
    // or from the default conversation workflow
    let workflow_id = match (invite.workflow_id, conversation.default_workflow_id) {
        (Some(invite_workflow), _) => Ok(invite_workflow),
        (None, Some(conversation_workflow)) => Ok(conversation_workflow),
        (None, None) => Err(ComhairleError::NoWorkflowFoundForInvite),
    }?;

    workflow::register_user(&state.db, &workflow_id, &user).await?;

    invite
        .accept(&state.db, &user)
        .await
        .map(|new_invite| (StatusCode::OK, Json(new_invite.into())))
}

#[instrument(err(Debug), skip(state))]
async fn reject_invite(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Path((_, invite_id)): Path<(Uuid, Uuid)>,
) -> Result<(StatusCode, Json<InviteDto>), ComhairleError> {
    let invite = models::invites::get_by_id(&state.db, &invite_id).await?;

    // Check to see if the invite is valid
    invite.is_still_valid()?;
    invite.is_for_user(&user)?;

    invite
        .reject(&state.db, &user)
        .await
        .map(|new_invite| (StatusCode::OK, Json(new_invite.into())))
}

#[instrument(err(Debug), skip(state))]
async fn create_conversation_invite(
    State(state): State<Arc<ComhairleState>>,
    Path(conversation_id): Path<Uuid>,
    RequiredAdminUser(admin_user): RequiredAdminUser,
    Json(create_invite): Json<CreateInviteDTO>,
) -> Result<(StatusCode, Json<InviteDto>), ComhairleError> {
    let conversation = models::conversation::get_by_id(&state.db, &conversation_id).await?;

    if conversation.owner_id != admin_user.id {
        return Err(ComhairleError::UserIsNotConversationOwner);
    }

    // TODO We might need something in here to check that the user in the user type
    // exists

    // Create the invite
    let invite = models::invites::create(
        &state.db,
        create_invite,
        &conversation_id,
        Some(admin_user.id),
    )
    .await?;

    // Send out an email notification if we can
    match &invite.invite_type {
        InviteType::Email(email) => {
            state
                .mailer
                .send_conversation_invite_email(
                    &state,
                    email,
                    conversation.id,
                    admin_user.id,
                    invite.id,
                    &conversation.primary_locale,
                )
                .await?;
        }
        InviteType::User(recipient_id) => {
            // TODO: variant doesn't appear to be in use. If required in future
            // consider how to adjust template variables and default slots for
            // injecting user data, or split into separate email templates with
            // separate schemas
            let recipient = models::users::get_user_by_id(recipient_id, &state.db).await?;
            if let Some(email) = &recipient.email {
                state
                    .mailer
                    .send_conversation_invite_email(
                        &state,
                        email,
                        conversation.id,
                        admin_user.id,
                        invite.id,
                        &conversation.primary_locale,
                    )
                    .await?;
            }
        }
        models::invites::InviteType::Open | models::invites::InviteType::SingleUse => {}
    };

    let invite = invite.into();
    Ok((StatusCode::CREATED, Json(invite)))
}

#[instrument(err(Debug), skip(state))]
async fn create_event_invite(
    State(state): State<Arc<ComhairleState>>,
    Path(conversation_id): Path<Uuid>,
    RequiredAdminUser(user): RequiredAdminUser,
    Json(create_invite): Json<CreateInviteDTO>,
) -> Result<(StatusCode, Json<InviteDto>), ComhairleError> {
    if create_invite.event_id.is_none() {
        return Err(ComhairleError::BadRequest("Missing event_id".to_string()));
    }

    let conversation = models::conversation::get_by_id(&state.db, &conversation_id).await?;

    // Create the invite
    let invite =
        models::invites::create(&state.db, create_invite, &conversation_id, Some(user.id)).await?;

    let InviteType::Email(email) = &invite.invite_type else {
        return Err(ComhairleError::InvalidInviteType);
    };

    let event_id = &invite.event_id.ok_or(ComhairleError::InvalidInviteType)?;
    let event = event::get_by_id(&state.db, event_id).await?;

    state
        .mailer
        .send_event_registration_email(
            &state,
            email,
            *event_id,
            user.id,
            invite.id,
            &conversation.primary_locale,
        )
        .await?;

    let mut transaction = state.db.begin().await?;
    scheduled_email::replace_event_invite_reminders(
        &mut transaction,
        email,
        event.id,
        event.start_time,
        invite.id,
        user.id,
        &conversation.primary_locale,
    )
    .await?;
    transaction.commit().await?;

    Ok((StatusCode::CREATED, Json(invite.into())))
}

#[instrument(err(Debug), skip(state))]
async fn get_invite(
    State(state): State<Arc<ComhairleState>>,
    Path((_, invite_id)): Path<(Uuid, Uuid)>,
    OptionalUser(user): OptionalUser,
) -> Result<(StatusCode, Json<InviteDto>), ComhairleError> {
    let invite = models::invites::get_by_id(&state.db, &invite_id).await?;
    invite.is_still_valid()?;

    // If we have a signed in user
    // check to see if this invite is for them
    if let Some(user) = user {
        invite.is_for_user(&user)?;
        Ok((StatusCode::OK, Json(invite.into())))
    } else {
        // Otherwise allow the invite to be seen if it's
        // an email or open invite
        match invite.invite_type {
            models::invites::InviteType::Email(_)
            | models::invites::InviteType::Open
            | models::invites::InviteType::SingleUse => Ok((StatusCode::OK, Json(invite.into()))),
            models::invites::InviteType::User(_) => Err(ComhairleError::UserRequired),
        }
    }
}

#[instrument(err(Debug), skip(state))]
async fn get_invite_stats(
    State(state): State<Arc<ComhairleState>>,
    Path((_, invite_id)): Path<(Uuid, Uuid)>,
    RequiredAdminUser(user): RequiredAdminUser,
) -> Result<(StatusCode, Json<Vec<DailyResponseStats>>), ComhairleError> {
    // Check that invite exists
    models::invites::get_by_id(&state.db, &invite_id).await?;

    // Generate stats``
    let stats = models::invites::get_stats_for_invite(&state.db, &invite_id).await?;
    Ok((StatusCode::OK, Json(stats)))
}

#[instrument(err(Debug), skip(state))]
async fn update_invite(
    State(state): State<Arc<ComhairleState>>,
    Path((_, invite_id)): Path<(Uuid, Uuid)>,
    RequiredAdminUser(_): RequiredAdminUser,
    Json(partial_invite): Json<PartialInvite>,
) -> Result<(StatusCode, Json<InviteDto>), ComhairleError> {
    let invite = models::invites::update(&state.db, &invite_id, partial_invite)
        .await?
        .into();

    Ok((StatusCode::OK, Json(invite)))
}

#[instrument(err(Debug), skip(state))]
async fn delete_invite(
    State(state): State<Arc<ComhairleState>>,
    Path((_, invite_id)): Path<(Uuid, Uuid)>,
    RequiredAdminUser(_): RequiredAdminUser,
) -> Result<(StatusCode, Json<InviteDto>), ComhairleError> {
    let invite = models::invites::delete(&state.db, &invite_id).await?.into();

    Ok((StatusCode::OK, Json(invite)))
}

#[instrument(err(Debug), skip(state))]
async fn list_invites_for_conversation(
    State(state): State<Arc<ComhairleState>>,
    Path(conversation_id): Path<Uuid>,
    RequiredAdminUser(_): RequiredAdminUser,
) -> Result<(StatusCode, Json<Vec<InviteDto>>), ComhairleError> {
    let invites = models::invites::list_for_conversation(&state.db, &conversation_id)
        .await?
        .into_iter()
        .map(Into::into)
        .collect();
    Ok((StatusCode::OK, Json(invites)))
}

#[instrument(err(Debug), skip(state))]
async fn list_invites_for_event(
    State(state): State<Arc<ComhairleState>>,
    Path((_conversation_id, event_id)): Path<(Uuid, Uuid)>,
    RequiredAdminUser(_): RequiredAdminUser,
) -> Result<(StatusCode, Json<Vec<InviteDto>>), ComhairleError> {
    let invites = models::invites::list_for_event(&state.db, &event_id)
        .await?
        .into_iter()
        .map(Into::into)
        .collect();
    Ok((StatusCode::OK, Json(invites)))
}

#[instrument(err(Debug), skip(state, client_ip, user_agent))]
async fn auto_register_event_attendance(
    State(state): State<Arc<ComhairleState>>,
    Extension(client_ip): Extension<ClientIp>,
    Extension(user_agent): Extension<ClientUserAgent>,
    Path((conversation_id, invite_id)): Path<(Uuid, Uuid)>,
    jar: CookieJar,
) -> Result<(CookieJar, (StatusCode, Json<InviteDto>)), ComhairleError> {
    let invite = models::invites::get_by_id(&state.db, &invite_id).await?;
    invite.belongs_to_conversation(&conversation_id)?;
    invite.is_still_valid()?;

    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;
    let event_id = invite
        .event_id
        .ok_or_else(|| ComhairleError::InvalidInviteResource("Missing event_id".to_string()))?;
    let event =
        event::get_localized_by_id(&state.db, &event_id, &conversation.primary_locale).await?;

    let email = match &invite.invite_type {
        InviteType::Email(email) => email,
        _ => return Err(ComhairleError::InvalidInviteType),
    };

    let user = get_or_create_user_by_email(&state.db, email, &client_ip.0, user_agent.0.as_deref())
        .await?;

    let newly_registered = register_for_invited_event(&state, event_id, invite.id, &user).await?;

    let invite = invite.accept(&state.db, &user).await?;

    let session_cookie = create_session_cookie(&user, &state)?;
    let refresh_cookie = issue_refresh_token(&state, &user, &client_ip, &user_agent).await;

    let mut jar = jar.add(session_cookie);
    if let Some(refresh_cookie) = refresh_cookie {
        jar = jar.add(refresh_cookie);
    }

    if newly_registered {
        notify_registered_participant(&state, &conversation, &event, &user, email).await?;
    }

    Ok((jar, (StatusCode::OK, Json(invite.into()))))
}

pub fn event_invite_url(
    domain: &str,
    conversation_id: Uuid,
    event_id: Uuid,
    invite_id: Uuid,
) -> String {
    format!(
        "{}/conversations/{}/events/{}/invite/{}",
        domain, conversation_id, event_id, invite_id
    )
}

pub fn router(rate_limiters: Option<&RateLimitLayers>) -> ApiRouter<Arc<ComhairleState>> {
    let auth_limit = option_layer(rate_limiters.map(|limiters| limiters.auth_rate_limiter()));

    ApiRouter::new()
        .api_route(
            "/",
            post_with(create_conversation_invite, |op| {
                op.id("CreateInvite")
                    .summary("Create an invite")
                    .tag("Invites")
                    .security_requirement("JWT")
                    .response::<201, Json<InviteDto>>()
            }),
        )
        .api_route(
            "/{invite_id}",
            get_with(get_invite, |op| {
                op.id("GetInvite")
                    .summary("Get a specific invite")
                    .response::<200, Json<InviteDto>>()
            }),
        )
        .api_route(
            "/{invite_id}/stats",
            get_with(get_invite_stats, |op| {
                op.id("GetInviteStats")
                    .summary("Get the daily stats for a specific invite")
                    .tag("Invites")
                    .security_requirement("JWT")
                    .response::<200, Json<Vec<DailyResponseStats>>>()
            }),
        )
        .api_route(
            "/{invite_id}/accept",
            post_with(accept_invite, |op| {
                op.id("AcceptInvite")
                    .summary("Accept the invite if you are able")
                    .tag("Invites")
                    .security_requirement("JWT")
                    .response::<200, Json<InviteDto>>()
            }),
        )
        .api_route(
            "/{invite_id}/reject",
            post_with(reject_invite, |op| {
                op.id("RejectInvite")
                    .summary("Reject the invite if you are able")
                    .tag("Invites")
                    .security_requirement("JWT")
                    .response::<200, Json<InviteDto>>()
            }),
        )
        .api_route(
            "/{invite_id}",
            patch_with(update_invite, |op| {
                op.id("UpdateInvite")
                    .summary("Update an invite")
                    .tag("Invites")
                    .security_requirement("JWT")
                    .response::<200, Json<InviteDto>>()
            })
            .delete_with(delete_invite, |op| {
                op.id("DeleteInvite")
                    .summary("Destroy and invite")
                    .tag("Invites")
                    .security_requirement("JWT")
                    .response::<201, Json<InviteDto>>()
            }),
        )
        .api_route(
            "/",
            get_with(list_invites_for_conversation, |op| {
                op.id("ListInvitesForConversation")
                    .summary("Return a list of invites statements for a conversation")
                    .tag("Invites")
                    .security_requirement("JWT")
                    .response::<200, Json<Vec<InviteDto>>>()
            }),
        )
        .api_route(
            "/events",
            post_with(create_event_invite, |op| {
                op.id("CreateEventInvite")
                    .summary("Create an event invite")
                    .description("Create an invite for a given event")
                    .tag("Invites")
                    .security_requirement("JWT")
                    .response::<201, Json<InviteDto>>()
            }),
        )
        .api_route(
            "/events/{event_id}",
            get_with(list_invites_for_event, |op| {
                op.id("ListInvitesForEvent")
                    .summary("Return a list of invite for an event")
                    .tag("Invites")
                    .security_requirement("JWT")
                    .response::<200, Json<Vec<InviteDto>>>()
            }),
        )
        .api_route(
            "/{invite_id}/events",
            post_with(auto_register_event_attendance, |op| {
                op.id("AutoRegisterEventAttendance")
                    .summary("Auto register event attendance")
                    .tag("Invites")
                    .response::<200, Json<InviteDto>>()
            })
            .layer(auth_limit),
        )
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use axum::body::Body;
    use serde_json::json;
    use sqlx::PgPool;
    use tracing_test::traced_test;

    use super::*;
    use crate::mailer::MockComhairleMailer;
    use crate::models::event::{BreakoutPlan, BreakoutPlanRoom, BreakoutSeat};
    use crate::models::invites::LoginBehaviour;
    use crate::models::model_test_helpers::get_random_conversation_id;
    use crate::models::users;
    use crate::models::users::UserAuthType;
    use crate::routes::events::dto::EventDto;
    use crate::routes::user::dto::UserDto;
    use crate::setup_server;
    use crate::test_helpers::{UserSession, extract, test_state};

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn admin_should_be_able_to_create_invitation(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let mut mailer = MockComhairleMailer::new();

        // Setup mailer expectations
        mailer
            .expect_send_conversation_invite_email()
            .once()
            .returning(|_, _, _, _, _, _| Box::pin(async move { Ok(()) }));

        mailer
            .expect_send_welcome_email()
            .once()
            .returning(|_, _| Ok(()));

        let state = test_state().db(pool).mailer(Arc::new(mailer)).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;

        let conversation_id: String = extract("id", &conversation);
        let (status, _invite, _) = session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/invite"),
                json!({"invite_type":{
                    "email":"stuart.lynn@gmail.com"
                }})
                .to_string()
                .into(),
            )
            .await?;

        assert_eq!(status, StatusCode::CREATED, "should be created ok");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn non_admin_should_not_be_able_to_create_invitation(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;

        let conversation_id: String = extract("id", &conversation);
        let mut regular_user_session = UserSession::new("bob", "bob", "bob@gmail.com");

        regular_user_session.signup(&app).await?;

        let (status, _invite, _) = regular_user_session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/invite"),
                json!({"invite_type":{
                    "email":"stuart.lynn@gmail.com"
                }})
                .to_string()
                .into(),
            )
            .await?;

        assert_eq!(status, StatusCode::UNAUTHORIZED, "should be blocked");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    #[traced_test]
    fn only_correct_user_should_be_able_to_accept_email_invitation(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;
        let convo_id: String = extract("id", &conversation);
        session.create_random_workflow(&app, &convo_id).await?;

        let conversation_id: String = extract("id", &conversation);

        let mut regular_user_session = UserSession::new(
            "bob",
            crate::test_helpers::TEST_PASSWORD,
            "bob@some_email.com",
        );
        regular_user_session.signup(&app).await?;

        let mut wrong_regular_user_session = UserSession::new(
            "notbob",
            crate::test_helpers::TEST_PASSWORD,
            "not_bob@some_email.com",
        );
        wrong_regular_user_session.signup(&app).await?;

        let (_, invite, _) = session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/invite"),
                json!({"invite_type":{
                    "email":"bob@some_email.com"
                }})
                .to_string()
                .into(),
            )
            .await?;

        let invite_id: String = extract("id", &invite);

        let (status, _, _) = wrong_regular_user_session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/invite/{invite_id}/accept"),
                Body::empty(),
            )
            .await?;

        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "Should not be able to accept invite"
        );

        let (status, _accept_response, _) = regular_user_session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/invite/{invite_id}/accept"),
                Body::empty(),
            )
            .await?;

        assert_eq!(status, StatusCode::OK, "Should be ok");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_create_attendance_for_existing_user_and_sign_in(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let email = "test_email@test.com";
        let username = "test_name";
        let password = "test_PW_123_(*&)";

        let state = test_state().db(pool.clone()).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, value, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(value)?;

        let create_invite = CreateInviteDTO {
            invite_type: InviteType::Email(email.to_string()),
            login_behaviour: LoginBehaviour::Manual,
            expires_at: None,
            label: None,
            event_id: Some(event.id),
        };
        let bytes = serde_json::to_vec(&create_invite)?;

        let (_, value, _) = session
            .post(
                &app,
                &format!("/conversation/{}/invite", conversation_id),
                bytes.into(),
            )
            .await?;
        let invite: InviteDto = serde_json::from_value(value)?;

        let (_, value, _) = session
            .post(
                &app,
                "/auth/signup",
                json!({ "email": email, "password": password, "username": username })
                    .to_string()
                    .into(),
            )
            .await?;
        let user: UserDto = serde_json::from_value(value)?;

        let (_, value, cookies) = session
            .post(
                &app,
                &format!(
                    "/conversation/{}/invite/{}/events",
                    conversation_id, invite.id
                ),
                Body::empty(),
            )
            .await?;
        let invite: InviteDto = serde_json::from_value(value)?;

        let attendance =
            event_attendance::get_by_event_and_user(&pool, &event.id, &user.id).await?;

        assert_eq!(
            invite.status,
            InviteStatus::Accepted,
            "incorrect invite status"
        );
        assert_eq!(
            attendance.user_id, user.id,
            "incorrect user_id on event attendance"
        );
        assert!(
            cookies
                .iter()
                .any(|cookie| cookie.to_str().unwrap().contains("auth-token")),
            "missing auth-token cookie"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_continue_with_invite_update_if_user_already_registered(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let email = "test_email@test.com";
        let username = "test_name";
        let password = "test_PW_123_(*&)";

        let state = test_state().db(pool.clone()).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, value, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(value)?;

        let create_invite = CreateInviteDTO {
            invite_type: InviteType::Email(email.to_string()),
            login_behaviour: LoginBehaviour::Manual,
            expires_at: None,
            label: None,
            event_id: Some(event.id),
        };
        let bytes = serde_json::to_vec(&create_invite)?;

        let (_, value, _) = session
            .post(
                &app,
                &format!("/conversation/{}/invite", conversation_id),
                bytes.into(),
            )
            .await?;
        let invite: InviteDto = serde_json::from_value(value)?;

        let (_, value, _) = session
            .post(
                &app,
                "/auth/signup",
                json!({ "email": email, "password": password, "username": username })
                    .to_string()
                    .into(),
            )
            .await?;
        let user: UserDto = serde_json::from_value(value)?;

        event_attendance::create(
            &pool,
            &CreateEventAttendance {
                user_id: user.id,
                event_id: event.id,
                role: "participant".to_string(),
            },
        )
        .await?;

        let (_, value, cookies) = session
            .post(
                &app,
                &format!(
                    "/conversation/{}/invite/{}/events",
                    conversation_id, invite.id
                ),
                Body::empty(),
            )
            .await?;
        let invite: InviteDto = serde_json::from_value(value)?;

        let attendance =
            event_attendance::get_by_event_and_user(&pool, &event.id, &user.id).await?;

        assert_eq!(
            invite.status,
            InviteStatus::Accepted,
            "incorrect invite status"
        );
        assert_eq!(
            attendance.user_id, user.id,
            "incorrect user_id on event attendance"
        );
        assert!(
            cookies
                .iter()
                .any(|cookie| cookie.to_str().unwrap().contains("auth-token")),
            "missing auth-token cookie"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_create_new_otp_user_with_attendance_and_signin(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let email = "test_email@test.com";

        let state = test_state().db(pool.clone()).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, value, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(value)?;

        let create_invite = CreateInviteDTO {
            invite_type: InviteType::Email(email.to_string()),
            login_behaviour: LoginBehaviour::Manual,
            expires_at: None,
            label: None,
            event_id: Some(event.id),
        };
        let bytes = serde_json::to_vec(&create_invite)?;

        let (_, value, _) = session
            .post(
                &app,
                &format!("/conversation/{}/invite", conversation_id),
                bytes.into(),
            )
            .await?;
        let invite: InviteDto = serde_json::from_value(value)?;

        let (_, value, cookies) = session
            .post(
                &app,
                &format!(
                    "/conversation/{}/invite/{}/events",
                    conversation_id, invite.id
                ),
                Body::empty(),
            )
            .await?;
        let invite: InviteDto = serde_json::from_value(value)?;

        session.logout(&app).await?;

        let user = users::get_user_by_email(email, &pool).await?;
        let attendance =
            event_attendance::get_by_event_and_user(&pool, &event.id, &user.id).await?;

        assert_eq!(
            invite.status,
            InviteStatus::Accepted,
            "incorrect invite status"
        );
        assert_eq!(
            user.auth_type,
            UserAuthType::Otp,
            "incorrect user auth_type"
        );
        assert_eq!(
            attendance.user_id, user.id,
            "incorrect user_id on event attendance"
        );
        assert!(
            cookies
                .iter()
                .any(|cookie| cookie.to_str().unwrap().contains("auth-token")),
            "missing auth-token cookie"
        );

        Ok(())
    }

    async fn create_event_invite_for(
        app: &crate::App,
        session: &mut UserSession,
        conversation_id: &Uuid,
        event_id: Uuid,
        invite_type: InviteType,
    ) -> Result<InviteDto, Box<dyn Error>> {
        let create_invite = CreateInviteDTO {
            invite_type,
            login_behaviour: LoginBehaviour::Manual,
            expires_at: None,
            label: None,
            event_id: Some(event_id),
        };
        let (_, value, _) = session
            .post(
                app,
                &format!("/conversation/{conversation_id}/invite"),
                serde_json::to_vec(&create_invite)?.into(),
            )
            .await?;

        Ok(serde_json::from_value(value)?)
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn accepting_event_invite_registers_and_notifies_user(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let email = "invited@test.com";
        let mut mailer = MockComhairleMailer::new();
        mailer.expect_send_welcome_email().returning(|_, _| Ok(()));
        mailer
            .expect_send_conversation_invite_email()
            .returning(|_, _, _, _, _, _| Box::pin(async move { Ok(()) }));
        mailer
            .expect_send_event_confirmation_email()
            .once()
            .returning(|_, _, _, _, _| Box::pin(async move { Ok(()) }));
        let state = test_state()
            .db(pool.clone())
            .mailer(Arc::new(mailer))
            .call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, value, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(value)?;
        let invite = create_event_invite_for(
            &app,
            &mut session,
            &conversation_id,
            event.id,
            InviteType::Email(email.to_string()),
        )
        .await?;

        let mut invited = UserSession::new("invited", crate::test_helpers::TEST_PASSWORD, email);
        invited.signup(&app).await?;
        let accept_path = format!(
            "/conversation/{conversation_id}/invite/{}/accept",
            invite.id
        );

        let (status, _, _) = invited.post(&app, &accept_path, Body::empty()).await?;

        assert_eq!(status, StatusCode::OK, "incorrect status");
        let attendance =
            event_attendance::get_by_event_and_user(&pool, &event.id, &invited.id.unwrap()).await?;
        assert_eq!(attendance.role, "participant", "incorrect role");

        // The mock allows one confirmation email, so this also checks nothing is resent.
        let (status, _, _) = invited.post(&app, &accept_path, Body::empty()).await?;
        assert_eq!(status, StatusCode::CONFLICT, "incorrect repeat status");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn event_invite_for_someone_else_does_not_register_user(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool.clone()).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, value, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(value)?;
        let invite = create_event_invite_for(
            &app,
            &mut session,
            &conversation_id,
            event.id,
            InviteType::Email("invited@test.com".to_string()),
        )
        .await?;

        let mut guest = UserSession::new("", "", "");
        guest.signup_guest(&app).await?;

        let (status, _, _) = guest
            .post(
                &app,
                &format!(
                    "/conversation/{conversation_id}/invite/{}/accept",
                    invite.id
                ),
                Body::empty(),
            )
            .await?;

        assert_eq!(status, StatusCode::UNAUTHORIZED, "incorrect status");
        let attendance =
            event_attendance::get_by_event_and_user(&pool, &event.id, &guest.id.unwrap()).await;
        assert!(attendance.is_err(), "guest should not be registered");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn accepting_an_invite_through_another_conversation_registers_nobody(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool.clone()).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let other_conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, value, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(value)?;
        let invite = create_event_invite_for(
            &app,
            &mut session,
            &conversation_id,
            event.id,
            InviteType::Open,
        )
        .await?;

        let mut guest = UserSession::new("", "", "");
        guest.signup_guest(&app).await?;
        let (status, _, _) = guest
            .post(
                &app,
                &format!(
                    "/conversation/{other_conversation_id}/invite/{}/accept",
                    invite.id
                ),
                Body::empty(),
            )
            .await?;

        assert_eq!(status, StatusCode::NOT_FOUND, "incorrect status");
        let attendance =
            event_attendance::get_by_event_and_user(&pool, &event.id, &guest.id.unwrap()).await;
        assert!(attendance.is_err(), "guest should not be registered");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn used_single_use_event_invite_does_not_register_another_user(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool.clone()).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, value, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(value)?;
        let invite = create_event_invite_for(
            &app,
            &mut session,
            &conversation_id,
            event.id,
            InviteType::SingleUse,
        )
        .await?;
        let accept_path = format!(
            "/conversation/{conversation_id}/invite/{}/accept",
            invite.id
        );

        let mut first_guest = UserSession::new("", "", "");
        first_guest.signup_guest(&app).await?;
        let (status, _, _) = first_guest.post(&app, &accept_path, Body::empty()).await?;
        assert_eq!(status, StatusCode::OK, "first use should succeed");

        let mut second_guest = UserSession::new("", "", "");
        second_guest.signup_guest(&app).await?;
        let (status, _, _) = second_guest.post(&app, &accept_path, Body::empty()).await?;

        assert_eq!(status, StatusCode::GONE, "second use should fail");
        let attendance =
            event_attendance::get_by_event_and_user(&pool, &event.id, &second_guest.id.unwrap())
                .await;
        assert!(attendance.is_err(), "second guest should not be registered");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn facilitator_accepting_event_invite_takes_reserved_seat_as_moderator(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool.clone()).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, value, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(value)?;
        let invite = create_event_invite_for(
            &app,
            &mut session,
            &conversation_id,
            event.id,
            InviteType::Open,
        )
        .await?;
        let reserved_seat = BreakoutSeat {
            user_id: None,
            invite_id: Some(invite.id),
            is_moderator: false,
        };
        breakout_plan::save(
            &pool,
            &event.id,
            &BreakoutPlan(vec![BreakoutPlanRoom {
                seats: vec![reserved_seat],
            }]),
        )
        .await?;

        let mut facilitator = UserSession::new("", "", "");
        facilitator.signup_guest(&app).await?;
        let facilitator_id = facilitator.id.unwrap();
        event_attendance::create(
            &pool,
            &CreateEventAttendance {
                user_id: facilitator_id,
                event_id: event.id,
                role: "facilitator".to_string(),
            },
        )
        .await?;

        let (status, _, _) = facilitator
            .post(
                &app,
                &format!(
                    "/conversation/{conversation_id}/invite/{}/accept",
                    invite.id
                ),
                Body::empty(),
            )
            .await?;

        assert_eq!(status, StatusCode::OK, "incorrect status");
        let attendance =
            event_attendance::get_by_event_and_user(&pool, &event.id, &facilitator_id).await?;
        assert_eq!(attendance.role, "facilitator", "role should be kept");
        let plan = breakout_plan::get(&pool, &event.id).await?;
        let seat = plan
            .0
            .iter()
            .flat_map(|room| &room.seats)
            .find(|seat| seat.user_id == Some(facilitator_id))
            .ok_or("facilitator should have a seat")?;
        assert!(seat.is_moderator, "seat should be a moderator seat");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_fail_if_invite_type_incorrect(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool.clone()).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, value, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(value)?;

        let create_invite = CreateInviteDTO {
            invite_type: InviteType::Open,
            login_behaviour: LoginBehaviour::Manual,
            expires_at: None,
            label: None,
            event_id: Some(event.id),
        };
        let bytes = serde_json::to_vec(&create_invite)?;

        let (_, value, _) = session
            .post(
                &app,
                &format!("/conversation/{}/invite", conversation_id),
                bytes.into(),
            )
            .await?;
        let invite: InviteDto = serde_json::from_value(value)?;

        let (_, value, _) = session
            .post(
                &app,
                &format!(
                    "/conversation/{}/invite/{}/events",
                    conversation_id, invite.id
                ),
                Body::empty(),
            )
            .await?;

        assert_eq!(
            value.get("err").unwrap(),
            "This invite is has an invalid type",
            "incorrect error message"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_fail_if_invite_missing_event_id(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool.clone()).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let conversation_id = get_random_conversation_id(&app, &mut session).await?;

        let create_invite = CreateInviteDTO {
            invite_type: InviteType::Email("test@test.com".to_string()),
            login_behaviour: LoginBehaviour::Manual,
            expires_at: None,
            label: None,
            event_id: None,
        };
        let bytes = serde_json::to_vec(&create_invite)?;

        let (_, value, _) = session
            .post(
                &app,
                &format!("/conversation/{}/invite", conversation_id),
                bytes.into(),
            )
            .await?;
        let invite: InviteDto = serde_json::from_value(value)?;

        let (_, value, _) = session
            .post(
                &app,
                &format!(
                    "/conversation/{}/invite/{}/events",
                    conversation_id, invite.id
                ),
                Body::empty(),
            )
            .await?;

        assert_eq!(
            value.get("err").unwrap(),
            "This invite has an invalid resource: Missing event_id",
            "incorrect error message"
        );

        Ok(())
    }
}
