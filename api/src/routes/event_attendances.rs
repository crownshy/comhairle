use std::sync::Arc;

use aide::axum::ApiRouter;
use aide::axum::routing::{delete_with, get_with, post_with, put_with};
use axum::Extension;
use axum::extract::{Json, Path, Query, State};
use axum::http::StatusCode;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use tower::util::option_layer;
use tracing::instrument;
use uuid::Uuid;

use crate::middleware::rate_limit::RateLimitLayers;
use crate::middleware::request_logging::{ClientIp, ClientUserAgent};
use crate::models::conversation::Conversation;
use crate::models::event::{self, LocalizedEvent, SignupMode};
use crate::models::event_attendance::{
    self, CreateEventAttendance, EventAttendanceEtx, EventAttendanceFilterOptions,
    EventAttendanceOrderOptions, UpdateEventAttendance,
};
use crate::models::pagination::{PageOptions, PaginatedResults};
use crate::models::permissions::{can_perform_action, conversation as conversation_permissions};
use crate::models::users::{self, User, get_or_create_user_by_email};
use crate::models::{breakout_plan, conversation};
use crate::routes::auth::{OptionalUser, RequiredAdminUser, RequiredUser};
use crate::routes::event_attendances::dto::EventAttendanceDto;
use crate::{ComhairleError, ComhairleState};

pub mod dto;

#[instrument(err(Debug), skip(state))]
pub async fn list(
    State(state): State<Arc<ComhairleState>>,
    Query(order_options): Query<EventAttendanceOrderOptions>,
    Query(filter_options): Query<EventAttendanceFilterOptions>,
    Query(page_options): Query<PageOptions>,
    RequiredUser(_user): RequiredUser,
    Path((conversation_id, event_id)): Path<(Uuid, Uuid)>,
) -> Result<(StatusCode, Json<PaginatedResults<EventAttendanceEtx>>), ComhairleError> {
    let event_attendances = event_attendance::list(
        &state.db,
        event_id,
        page_options,
        filter_options,
        order_options,
    )
    .await?;

    Ok((StatusCode::OK, Json(event_attendances)))
}

#[instrument(err(Debug), skip(state))]
pub async fn get(
    State(state): State<Arc<ComhairleState>>,
    Path((conversation_id, event_id, event_attendance_id)): Path<(Uuid, Uuid, Uuid)>,
    RequiredUser(_user): RequiredUser,
) -> Result<(StatusCode, Json<EventAttendanceDto>), ComhairleError> {
    let event_attendance = event_attendance::get_by_id(&state.db, &event_attendance_id)
        .await?
        .into();

    Ok((StatusCode::OK, Json(event_attendance)))
}

/// Sends what a newly registered participant receives: the event reminders and
/// the confirmation email.
pub(crate) async fn notify_registered_participant(
    state: &Arc<ComhairleState>,
    conversation: &Conversation,
    event: &LocalizedEvent,
    user: &User,
    email: &str,
) -> Result<(), ComhairleError> {
    event
        .schedule_event_reminders(
            &state.db,
            user,
            conversation.owner_id,
            &conversation.primary_locale,
        )
        .await?;

    state
        .mailer
        .send_event_confirmation_email(
            state,
            email,
            event.id,
            conversation.owner_id,
            &conversation.primary_locale,
        )
        .await
}

/// Resolves the `User` to record as the attendee.
///
/// - Logged out: needs `can_register_without_invite` and a `request_email`; the
///   user is found or created from that email.
/// - Logged in, no `request_email`: registers the caller, and also needs
///   `can_register_without_invite`.
/// - Logged in with `request_email`: only the conversation owner can register
///   someone else this way.
///
/// `can_register_without_invite` is true for open events, and for anyone who can
/// edit the conversation on any event.
async fn resolve_event_attendee(
    db: &PgPool,
    owner_id: Uuid,
    can_register_without_invite: bool,
    opt_user: Option<User>,
    request_email: Option<String>,
    client_ip: &str,
    user_agent: Option<&str>,
) -> Result<User, ComhairleError> {
    let Some(user) = opt_user else {
        // Logged out: only allowed on open events
        if !can_register_without_invite {
            return Err(ComhairleError::EventInvalidSignupMode);
        }

        let email =
            request_email.ok_or_else(|| ComhairleError::BadRequest("Missing email".to_string()))?;

        return get_or_create_user_by_email(db, &email, client_ip, user_agent).await;
    };

    // Logged in with no target email: register the caller, unless the event is
    // invite only and they don't manage it
    let Some(email) = request_email else {
        if !can_register_without_invite {
            return Err(ComhairleError::EventInvalidSignupMode);
        }

        return Ok(user);
    };

    if owner_id != user.id {
        return Err(ComhairleError::UserIsNotConversationOwner);
    }

    users::get_user_by_email(&email, db).await
}

/// Events have no permissions of their own yet, so managing one means being
/// able to edit its conversation: the owner, or anyone granted edit rights on it.
async fn can_manage_event(
    state: &Arc<ComhairleState>,
    conversation: &Conversation,
    caller: &User,
) -> Result<bool, ComhairleError> {
    can_perform_action(
        state,
        &conversation.id,
        conversation_permissions::Action::Update,
        &caller.id,
        Some(&conversation.owner_id),
    )
    .await
}

#[derive(Serialize, Deserialize, JsonSchema, Debug, Default)]
pub struct CreateEventAttendanceRequest {
    role: String,
    user_email: Option<String>,
}

#[instrument(err(Debug), skip(state))]
pub async fn create(
    State(state): State<Arc<ComhairleState>>,
    Path((conversation_id, event_id)): Path<(Uuid, Uuid)>,
    Extension(client_ip): Extension<ClientIp>,
    Extension(user_agent): Extension<ClientUserAgent>,
    OptionalUser(opt_user): OptionalUser,
    Json(payload): Json<CreateEventAttendanceRequest>,
) -> Result<(StatusCode, Json<EventAttendanceDto>), ComhairleError> {
    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;
    let event =
        event::get_localized_by_id(&state.db, &event_id, &conversation.primary_locale).await?;

    // Managing a conversation only counts for that conversation's own events.
    if event.conversation_id != conversation_id {
        return Err(ComhairleError::ResourceNotFound("Event".to_string()));
    }

    let caller_manages_event = match &opt_user {
        Some(caller) => can_manage_event(&state, &conversation, caller).await?,
        None => false,
    };
    let role = if caller_manages_event {
        payload.role
    } else {
        "participant".to_string()
    };

    let user = resolve_event_attendee(
        &state.db,
        conversation.owner_id,
        event.signup_mode == SignupMode::Open || caller_manages_event,
        opt_user,
        payload.user_email,
        &client_ip.0,
        user_agent.0.as_deref(),
    )
    .await?;

    let create_event_attendance = CreateEventAttendance {
        user_id: user.id,
        event_id,
        role,
    };

    let event_attendance = event_attendance::create(&state.db, &create_event_attendance).await?;

    // Slot the new attendee into the pre-assigned breakout plan if one exists.
    // Best-effort: a failure here must not block registration.
    if let Err(error) = breakout_plan::ensure_user_slotted(
        &state.db,
        &event_id,
        &user.id,
        breakout_plan::is_moderator_role(&event_attendance.role),
        None,
        user.email.as_deref(),
    )
    .await
    {
        tracing::warn!("Failed to slot user into breakout plan: {error}");
    }

    if let Some(ref email) = user.email
        && &event_attendance.role == "participant"
    {
        notify_registered_participant(&state, &conversation, &event, &user, email).await?;
    }

    Ok((StatusCode::CREATED, Json(event_attendance.into())))
}

#[derive(Deserialize, JsonSchema, Debug)]
struct CreateFacilitatorRequest {
    email: String,
}

#[instrument(err(Debug), skip(state))]
async fn create_facilitator(
    State(state): State<Arc<ComhairleState>>,
    Path((conversation_id, event_id)): Path<(Uuid, Uuid)>,
    RequiredAdminUser(_user): RequiredAdminUser,
    Json(payload): Json<CreateFacilitatorRequest>,
) -> Result<(StatusCode, Json<EventAttendanceDto>), ComhairleError> {
    let user = users::get_user_by_email(&payload.email, &state.db).await?;

    let create_event_attendance = CreateEventAttendance {
        user_id: user.id,
        event_id,
        role: "facilitator".to_string(),
    };

    let event_attendance = event_attendance::create(&state.db, &create_event_attendance)
        .await?
        .into();

    Ok((StatusCode::CREATED, Json(event_attendance)))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct UpdateEventAttendanceRequest {
    role: Option<String>,
}

#[instrument(err(Debug), skip(state))]
pub async fn update(
    State(state): State<Arc<ComhairleState>>,
    Path((conversation_id, event_id, event_attendance_id)): Path<(Uuid, Uuid, Uuid)>,
    RequiredAdminUser(user): RequiredAdminUser,
    Json(payload): Json<UpdateEventAttendanceRequest>,
) -> Result<(StatusCode, Json<EventAttendanceDto>), ComhairleError> {
    let update_event_attendance = UpdateEventAttendance { role: payload.role };

    let event_attendance =
        event_attendance::update(&state.db, &event_attendance_id, &update_event_attendance)
            .await?
            .into();

    Ok((StatusCode::OK, Json(event_attendance)))
}

#[instrument(err(Debug), skip(state))]
pub async fn delete(
    State(state): State<Arc<ComhairleState>>,
    Path((conversation_id, event_id, event_attendance_id)): Path<(Uuid, Uuid, Uuid)>,
    RequiredAdminUser(user): RequiredAdminUser,
) -> Result<(StatusCode, Json<EventAttendanceDto>), ComhairleError> {
    let event_attendance = event_attendance::delete(&state.db, &event_attendance_id)
        .await?
        .into();

    Ok((StatusCode::OK, Json(event_attendance)))
}

pub fn router(rate_limiters: Option<&RateLimitLayers>) -> ApiRouter<Arc<ComhairleState>> {
    let auth_limit = option_layer(rate_limiters.map(|limiters| limiters.auth_rate_limiter()));

    ApiRouter::new()
        .api_route(
            "/",
            get_with(list, |op| {
                op.id("ListEventAttendances")
                    .summary("List attendances for an event")
                    .tag("Event Attendances")
                    .security_requirement("JWT")
                    .description(
                        "List attendances for a conversation event with optional filtering
                        and ordering",
                    )
                    .response::<200, Json<PaginatedResults<EventAttendanceEtx>>>()
            }),
        )
        .api_route(
            "/{attendance_id}",
            get_with(get, |op| {
                op.id("GetEventAttendance")
                    .summary("Get an event attendance by id")
                    .tag("Event Attendances")
                    .security_requirement("JWT")
                    .description("Get and event attendance by id")
                    .response::<200, Json<EventAttendanceDto>>()
            }),
        )
        .api_route(
            "/",
            post_with(create, |op| {
                op.id("CreateEventAttendance")
                    .summary("Create a new event attendance")
                    .tag("Event Attendances")
                    .security_requirement("JWT")
                    .description("Create a new attendance for a conversation event")
                    .response::<201, Json<EventAttendanceDto>>()
            })
            .layer(auth_limit),
        )
        .api_route(
            "/facilitator",
            post_with(create_facilitator, |op| {
                op.id("CreateFacilitatorEventAttendance")
                    .summary("Create a new event attendance with facilitator role")
                    .tag("Event Attendances")
                    .security_requirement("JWT")
                    .description(
                        "Create a new attendance for a conversation event with facilitator role",
                    )
                    .response::<201, Json<EventAttendanceDto>>()
            }),
        )
        .api_route(
            "/{attendance_id}",
            put_with(update, |op| {
                op.id("UpdateEventAttendance")
                    .summary("Update an event attendance")
                    .tag("Event Attendances")
                    .security_requirement("JWT")
                    .description("Update an event attendance by id")
                    .response::<201, Json<EventAttendanceDto>>()
            }),
        )
        .api_route(
            "/{attendance_id}",
            delete_with(delete, |op| {
                op.id("DeleteEventAttendance")
                    .summary("Delete an event attendance")
                    .tag("Event Attendances")
                    .security_requirement("JWT")
                    .description("Delete an event attendance by id")
                    .response::<201, Json<EventAttendanceDto>>()
            }),
        )
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use chrono::{DateTime, Utc};
    use serde_json::json;
    use sqlx::PgPool;

    use super::*;
    use crate::mailer::MockComhairleMailer;
    use crate::models::model_test_helpers::{
        get_random_conversation_id, setup_default_app_and_session,
    };
    use crate::models::permissions::{ActorId, GrantRoleRequest, PermissionRole, grant_role};
    use crate::models::scheduled_email::{
        self, ScheduledEmailFilterOptions, ScheduledEmailOrderOptions,
    };
    use crate::routes::auth::SignupRequest;
    use crate::routes::events::dto::EventDto;
    use crate::setup_server;
    use crate::test_helpers::{UserSession, test_state};

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_an_event_attendance(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let mut mailer = MockComhairleMailer::new();
        mailer
            .expect_send_welcome_email()
            .once()
            .returning(|_, _| Ok(()));
        mailer
            .expect_send_event_confirmation_email()
            .once()
            .returning(|_, _, _, _, _| Box::pin(async move { Ok(()) }));
        let state = test_state().db(pool).mailer(Arc::new(mailer)).call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, response, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(response)?;

        let new_attendance = CreateEventAttendanceRequest {
            role: "participant".to_string(),
            ..Default::default()
        };

        let body = serde_json::to_vec(&new_attendance)?;
        let (status, response, _) = session
            .post(
                &app,
                &format!(
                    "/conversation/{conversation_id}/events/{}/attendances",
                    event.id
                ),
                body.into(),
            )
            .await?;
        let event_attendance: EventAttendanceDto = serde_json::from_value(response)?;

        assert!(status.is_success(), "error response status");
        assert_eq!(
            event_attendance.role,
            "participant".to_string(),
            "incorrect role"
        );
        assert_eq!(event_attendance.event_id, event.id, "incorrect event_id");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_an_event_attendance_from_email_address(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, response, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(response)?;
        let (_, logged_in_user, _) = session.current_user(&app).await?;

        let user = users::create_user(
            &SignupRequest {
                email: "test-user-abc@foo.com".to_string(),
                username: "test_user".to_string(),
                password: "asdQWE)(*UIOOPOI".to_string(),
                avatar_url: None,
            },
            &pool,
        )
        .await?;

        let new_attendance = CreateEventAttendanceRequest {
            role: "participant".to_string(),
            user_email: user.email,
        };

        let body = serde_json::to_vec(&new_attendance)?;
        let (_, response, _) = session
            .post(
                &app,
                &format!(
                    "/conversation/{conversation_id}/events/{}/attendances",
                    event.id
                ),
                body.into(),
            )
            .await?;
        let event_attendance: EventAttendanceDto = serde_json::from_value(response)?;

        assert_eq!(
            event_attendance.user_id, user.id,
            "user_id does not match email user"
        );
        assert_ne!(
            event_attendance.user_id, logged_in_user.id,
            "user_id matches logged in user"
        );

        Ok(())
    }

    async fn create_random_open_event(
        app: &crate::App,
        session: &mut UserSession,
        conversation_id: &str,
    ) -> Result<serde_json::Value, Box<dyn Error>> {
        let (_, response, _) = session
            .post(
                app,
                &format!("/conversation/{conversation_id}/events"),
                json!({
                    "name": "test_event",
                    "description": "test_event_description",
                    "capacity": 10,
                    "start_time": Utc::now(),
                    "end_time": Utc::now(),
                    "signup_mode": "open"
                })
                .to_string()
                .into(),
            )
            .await?;

        Ok(response)
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn owning_another_conversation_does_not_grant_access_to_its_event(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let other_conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, response, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(response)?;

        let new_attendance = CreateEventAttendanceRequest {
            role: "facilitator".to_string(),
            user_email: None,
        };
        let (status, _, _) = session
            .post(
                &app,
                &format!(
                    "/conversation/{other_conversation_id}/events/{}/attendances",
                    event.id
                ),
                serde_json::to_vec(&new_attendance)?.into(),
            )
            .await?;

        assert_eq!(status, StatusCode::NOT_FOUND, "incorrect status");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_return_error_for_no_logged_in_for_non_open_event(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, response, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(response)?;

        // Logout existing session user
        session.logout(&app).await?;

        let new_attendance = CreateEventAttendanceRequest {
            role: "participant".to_string(),
            user_email: Some("test_user@test.com".to_string()),
        };

        let body = serde_json::to_vec(&new_attendance)?;
        let (status, response, _) = session
            .post(
                &app,
                &format!(
                    "/conversation/{conversation_id}/events/{}/attendances",
                    event.id
                ),
                body.into(),
            )
            .await?;

        assert_eq!(status, StatusCode::FORBIDDEN, "incorrect status");
        assert_eq!(
            response.get("err").unwrap(),
            "Event has incorrect signup mode for this action",
            "incorrect error message"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_return_error_no_user_and_no_target_email(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let response =
            create_random_open_event(&app, &mut session, &conversation_id.to_string()).await?;
        let event: EventDto = serde_json::from_value(response)?;

        // Logout existing session user
        session.logout(&app).await?;

        let new_attendance = CreateEventAttendanceRequest {
            role: "participant".to_string(),
            user_email: None,
        };

        let body = serde_json::to_vec(&new_attendance)?;
        let (_, response, _) = session
            .post(
                &app,
                &format!(
                    "/conversation/{conversation_id}/events/{}/attendances",
                    event.id
                ),
                body.into(),
            )
            .await?;

        assert_eq!(
            response.get("err").unwrap(),
            "Bad request: Missing email",
            "incorrect error message"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_new_user_and_register_attendance(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let response =
            create_random_open_event(&app, &mut session, &conversation_id.to_string()).await?;
        let event: EventDto = serde_json::from_value(response)?;

        let mut attendee_session = UserSession::new(
            "attendee",
            "Password_!123456",
            "test-existing-user@test.com",
        );
        attendee_session.signup(&app).await?;

        let attendee_id = attendee_session.id.unwrap();

        // Logout existing session user
        session.logout(&app).await?;
        attendee_session.logout(&app).await?;

        let new_attendance = CreateEventAttendanceRequest {
            role: "participant".to_string(),
            user_email: Some("test-existing-user@test.com".to_string()),
        };

        let body = serde_json::to_vec(&new_attendance)?;
        let (_, response, _) = session
            .post(
                &app,
                &format!(
                    "/conversation/{conversation_id}/events/{}/attendances",
                    event.id
                ),
                body.into(),
            )
            .await?;
        let attendance: EventAttendanceDto = serde_json::from_value(response)?;

        assert_eq!(attendance.user_id, attendee_id, "user_ids don't match");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_fail_if_non_convo_owner_attempt_registration_for_other_user(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let response =
            create_random_open_event(&app, &mut session, &conversation_id.to_string()).await?;
        let event: EventDto = serde_json::from_value(response)?;

        let mut attendee_session = UserSession::new(
            "attendee",
            "Password_!123456",
            "test-existing-user@test.com",
        );
        attendee_session.signup(&app).await?;

        // Logout existing session user
        session.logout(&app).await?;

        let new_attendance = CreateEventAttendanceRequest {
            role: "participant".to_string(),
            user_email: Some("some-other-user@test.com".to_string()),
        };

        let body = serde_json::to_vec(&new_attendance)?;
        let (_, response, _) = attendee_session
            .post(
                &app,
                &format!(
                    "/conversation/{conversation_id}/events/{}/attendances",
                    event.id
                ),
                body.into(),
            )
            .await?;

        assert_eq!(
            response.get("err").unwrap(),
            "Only the owner of the conversation can perform this action",
            "incorrect error message"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_reject_guest_self_registration_on_invite_event(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, response, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(response)?;

        let mut guest = UserSession::new("", "", "");
        guest.signup_guest(&app).await?;

        let (status, response, _) = guest
            .create_random_event_attendance(
                &app,
                &conversation_id.to_string(),
                &event.id.to_string(),
            )
            .await?;

        assert_eq!(status, StatusCode::FORBIDDEN, "incorrect status");
        assert_eq!(
            response.get("err").unwrap(),
            "Event has incorrect signup mode for this action",
            "incorrect error message"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_let_guest_self_register_on_open_event(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let response =
            create_random_open_event(&app, &mut session, &conversation_id.to_string()).await?;
        let event: EventDto = serde_json::from_value(response)?;

        let mut guest = UserSession::new("", "", "");
        guest.signup_guest(&app).await?;

        let (status, response, _) = guest
            .create_random_event_attendance(
                &app,
                &conversation_id.to_string(),
                &event.id.to_string(),
            )
            .await?;
        let attendance: EventAttendanceDto = serde_json::from_value(response)?;

        assert_eq!(status, StatusCode::CREATED, "incorrect status");
        assert_eq!(attendance.user_id, guest.id.unwrap(), "incorrect user_id");
        assert_eq!(attendance.role, "participant", "incorrect role");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_ignore_requested_role_for_non_owner(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let response =
            create_random_open_event(&app, &mut session, &conversation_id.to_string()).await?;
        let event: EventDto = serde_json::from_value(response)?;

        let mut guest = UserSession::new("", "", "");
        guest.signup_guest(&app).await?;

        let (_, response, _) = guest
            .post(
                &app,
                &format!(
                    "/conversation/{conversation_id}/events/{}/attendances",
                    event.id
                ),
                json!({ "role": "moderator" }).to_string().into(),
            )
            .await?;
        let attendance: EventAttendanceDto = serde_json::from_value(response)?;

        assert_eq!(attendance.role, "participant", "incorrect role");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_keep_requested_role_for_owner(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, response, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(response)?;

        let (_, response, _) = session
            .post(
                &app,
                &format!(
                    "/conversation/{conversation_id}/events/{}/attendances",
                    event.id
                ),
                json!({ "role": "moderator" }).to_string().into(),
            )
            .await?;
        let attendance: EventAttendanceDto = serde_json::from_value(response)?;

        assert_eq!(attendance.role, "moderator", "incorrect role");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn platform_admin_without_a_conversation_role_cannot_join_invite_event(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, response, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(response)?;

        // test@crown-shy.com is in the test config's admin_users list.
        let mut other_admin = UserSession::new(
            "other_admin",
            crate::test_helpers::TEST_PASSWORD,
            "test@crown-shy.com",
        );
        other_admin.signup(&app).await?;

        let (status, _, _) = other_admin
            .post(
                &app,
                &format!(
                    "/conversation/{conversation_id}/events/{}/attendances",
                    event.id
                ),
                json!({ "role": "moderator" }).to_string().into(),
            )
            .await?;

        assert_eq!(status, StatusCode::FORBIDDEN, "incorrect status");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn conversation_editor_keeps_requested_role_on_invite_event(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = Arc::new(test_state().db(pool.clone()).call()?);
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, response, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(response)?;

        let mut editor = UserSession::new("", "", "");
        editor.signup_guest(&app).await?;
        grant_role(
            &state,
            GrantRoleRequest {
                actor_id: ActorId::User(editor.id.unwrap()),
                permission_triplet: conversation_permissions::Role::ContentEditor
                    .triplet(&conversation_id)?,
                granted_by: &session.id.unwrap(),
                grant_reason: "Testing",
            },
        )
        .await?;

        let (_, response, _) = editor
            .post(
                &app,
                &format!(
                    "/conversation/{conversation_id}/events/{}/attendances",
                    event.id
                ),
                json!({ "role": "moderator" }).to_string().into(),
            )
            .await?;
        let attendance: EventAttendanceDto = serde_json::from_value(response)?;

        assert_eq!(attendance.role, "moderator", "incorrect role");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_get_an_event_attendance_by_id(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, event_response, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(event_response)?;

        let (_, attendance_response, _) = session
            .create_random_event_attendance(
                &app,
                &conversation_id.to_string(),
                &event.id.to_string(),
            )
            .await?;
        let attendance: EventAttendanceDto = serde_json::from_value(attendance_response)?;

        let (status, response, _) = session
            .get(
                &app,
                &format!(
                    "/conversation/{}/events/{}/attendances/{}",
                    conversation_id, event.id, attendance.id
                ),
            )
            .await?;
        let event_attendance: EventAttendanceDto = serde_json::from_value(response)?;

        assert!(status.is_success(), "error response status");
        assert_eq!(event_attendance.event_id, event.id, "incorrect event_id");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_event_attendances(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, event_response, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(event_response)?;

        let _ = session
            .create_random_event_attendance(
                &app,
                &conversation_id.to_string(),
                &event.id.to_string(),
            )
            .await?;

        let (status, response, _) = session
            .get(
                &app,
                &format!(
                    "/conversation/{}/events/{}/attendances",
                    conversation_id, event.id
                ),
            )
            .await?;
        let results: PaginatedResults<EventAttendanceDto> = serde_json::from_value(response)?;

        assert!(status.is_success(), "error response status");
        assert_eq!(results.total, 1, "incorrect total");
        assert_eq!(
            results.records[0].role,
            "participant".to_string(),
            "incorrect role"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_update_an_event_attendance_by_id(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, event_response, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(event_response)?;

        let (_, attendance_response, _) = session
            .create_random_event_attendance(
                &app,
                &conversation_id.to_string(),
                &event.id.to_string(),
            )
            .await?;
        let attendance: EventAttendanceDto = serde_json::from_value(attendance_response)?;

        let update = UpdateEventAttendanceRequest {
            role: Some("test_facilitator".to_string()),
        };
        let body = serde_json::to_vec(&update)?;
        let (status, response, _) = session
            .put(
                &app,
                &format!(
                    "/conversation/{}/events/{}/attendances/{}",
                    conversation_id, event.id, attendance.id
                ),
                body.into(),
            )
            .await?;
        let event_attendance: EventAttendanceDto = serde_json::from_value(response)?;

        assert!(status.is_success(), "error response status");
        assert_eq!(
            event_attendance.role,
            "test_facilitator".to_string(),
            "incorrect event_id"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_delete_an_event_attendance_by_id(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, event_response, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(event_response)?;

        let (_, attendance_response, _) = session
            .create_random_event_attendance(
                &app,
                &conversation_id.to_string(),
                &event.id.to_string(),
            )
            .await?;
        let attendance: EventAttendanceDto = serde_json::from_value(attendance_response)?;

        let _ = session
            .delete(
                &app,
                &format!(
                    "/conversation/{}/events/{}/attendances/{}",
                    conversation_id, event.id, attendance.id
                ),
            )
            .await?;

        let (_, response, _) = session
            .get(
                &app,
                &format!(
                    "/conversation/{}/events/{}/attendances/{}",
                    conversation_id, event.id, attendance.id
                ),
            )
            .await?;

        assert_eq!(
            response.get("err").and_then(|v| v.as_str()).unwrap(),
            "Event Attendance not found",
            "incorrect event_id"
        );

        Ok(())
    }

    fn within_seconds(actual: DateTime<Utc>, expected: DateTime<Utc>, seconds: i64) -> bool {
        let delta = (actual - expected).num_seconds().abs();
        delta <= seconds
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_schedule_reminders_on_creation(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;

        let now = Utc::now();
        let start_time = now + chrono::Duration::days(2);

        let (_, response, _) = session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/events"),
                json!({
                    "name": "test_event",
                    "description": "test_event_description",
                    "capacity": 10,
                    "start_time": start_time,
                    "end_time": start_time + chrono::Duration::hours(1),
                    "signup_mode": "open"
                })
                .to_string()
                .into(),
            )
            .await?;
        let event: EventDto = serde_json::from_value(response)?;

        let mut session = UserSession::new("new_user", "passWORD123$%^qwedsa", "new_user@test.com");
        session.signup(&app).await?;

        session
            .create_random_event_attendance(
                &app,
                &conversation_id.to_string(),
                &event.id.to_string(),
            )
            .await?;

        let page_options = PageOptions {
            offset: None,
            limit: None,
        };
        let filter_options = ScheduledEmailFilterOptions {
            user_email: Some("new_user@test.com".to_string()),
        };
        let order_options = ScheduledEmailOrderOptions {
            ..Default::default()
        };
        let scheduled_emails =
            scheduled_email::list(&pool, page_options, filter_options, order_options).await?;

        let expected_24h_reminder = start_time - chrono::Duration::hours(24);
        let expected_2h_reminder = start_time - chrono::Duration::hours(2);

        assert_eq!(scheduled_emails.total, 2, "incorrect total");
        assert!(
            scheduled_emails.records.iter().any(|e| within_seconds(
                e.send_at,
                expected_24h_reminder,
                5
            )),
            "missing 24 hour reminder",
        );
        assert!(
            scheduled_emails.records.iter().any(|e| within_seconds(
                e.send_at,
                expected_2h_reminder,
                5
            )),
            "missing 2 hour reminder",
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_remove_reminders_when_attendance_deleted(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut admin) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut admin).await?;
        let start_time = Utc::now() + chrono::Duration::days(2);

        let (_, response, _) = admin
            .post(
                &app,
                &format!("/conversation/{conversation_id}/events"),
                json!({
                    "name": "test_event",
                    "description": "test_event_description",
                    "capacity": 10,
                    "start_time": start_time,
                    "end_time": start_time + chrono::Duration::hours(1),
                    "signup_mode": "open"
                })
                .to_string()
                .into(),
            )
            .await?;
        let event: EventDto = serde_json::from_value(response)?;

        let participant_email = "new_user@test.com";
        let mut participant =
            UserSession::new("new_user", "passWORD123$%^qwedsa", participant_email);
        participant.signup(&app).await?;
        let (_, response, _) = participant
            .create_random_event_attendance(
                &app,
                &conversation_id.to_string(),
                &event.id.to_string(),
            )
            .await?;
        let attendance: EventAttendanceDto = serde_json::from_value(response)?;

        let scheduled_emails_count = scheduled_email::list(
            &pool,
            PageOptions {
                offset: None,
                limit: None,
            },
            ScheduledEmailFilterOptions {
                user_email: Some(participant_email.to_string()),
            },
            ScheduledEmailOrderOptions::default(),
        )
        .await?
        .total;

        assert_eq!(
            scheduled_emails_count, 2,
            "reminders not scheduled on registration"
        );

        let (status, _, _) = admin
            .delete(
                &app,
                &format!(
                    "/conversation/{conversation_id}/events/{}/attendances/{}",
                    event.id, attendance.id
                ),
            )
            .await?;

        let scheduled_emails_count = scheduled_email::list(
            &pool,
            PageOptions {
                offset: None,
                limit: None,
            },
            ScheduledEmailFilterOptions {
                user_email: Some(participant_email.to_string()),
            },
            ScheduledEmailOrderOptions::default(),
        )
        .await?
        .total;
        assert!(status.is_success(), "attendance delete failed");
        assert_eq!(
            scheduled_emails_count, 0,
            "reminders not deleted with attendance"
        );

        Ok(())
    }
}
