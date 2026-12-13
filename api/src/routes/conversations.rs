use std::str::FromStr;
use std::sync::Arc;

use aide::axum::ApiRouter;
use aide::axum::routing::{delete_with, get_with, patch_with, post_with, put_with};
use axum::extract::{Json, Path, Query, State};
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum_extra::extract::cookie::CookieJar;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tracing::{info, instrument};
use uuid::Uuid;

use super::auth::{
    OptionalUser, RequiredAdminUser, RequiredUser, is_user_admin, is_user_super_admin,
};
use crate::ComhairleState;
use crate::error::ComhairleError;
use crate::middleware::permissions::{PermissionRequirement, authorize as permission_middleware};
use crate::models::conversation::{
    self, Conversation, ConversationFilterOptions, ConversationOrderOptions,
    ConversationWithTranslations, CreateConversation, IdOrSlug, LocalizedConversation,
    PartialConversation,
};
use crate::models::conversation_email_notification_recipients::{
    self as email_recipients_model, CreateConversationEmailNotificationRecipients,
};
use crate::models::media::{FromWithMedia, MediaResolver};
use crate::models::notification::{
    self as notification_model, CreateNotification, NotificationContextType,
};
use crate::models::notification_delivery::{
    self as notification_delivery_model, CreateNotificationDelivery, DeliveryMethod,
};
use crate::models::pagination::{OrderParams, PageOptions, PaginatedResults};
use crate::models::permissions::conversation::{Action, Role};
use crate::models::permissions::{
    self, ActorId, ConversationResource, GrantRoleRequest, OrganizationWithPermissionDto,
    PermissionRole, RevokeRoleRequest, SystemResource, can_perform_action,
    get_actor_roles_for_resource, grant_role, organization as organization_permissions,
};
use crate::models::user_participation::{self};
use crate::models::users::{self, User};
use crate::models::{demographics, organization, user_conversation_preferences, user_progress};
use crate::routes::conversations::dto::{ConversationDto, LocalizedConversationDto};
use crate::routes::preview_access::{has_preview_grant, preview_denied_error};
use crate::routes::translations::LocaleExtractor;

mod areas;
pub mod dto;

/// Create conversation handler
#[instrument(err(Debug), skip(state))]
async fn create_conversation(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Json(new_conversation): Json<CreateConversation>,
) -> Result<(StatusCode, Json<ConversationDto>), ComhairleError> {
    let conversation = conversation::create(
        &state.db,
        &state.bot_service,
        &state.config,
        &new_conversation,
        user.id,
        user.organization_id,
    )
    .await?;

    let conversation: ConversationDto = conversation.into();
    Ok((StatusCode::CREATED, Json(conversation)))
}

/// Checks that `user` may host conversations under `organization_id` (they administer it) and
/// that the conversation's demographic steps still resolve against that organization.
async fn ensure_can_change_hosting_organization(
    state: &Arc<ComhairleState>,
    user: &User,
    conversation: &conversation::Conversation,
    organization_id: Option<Uuid>,
) -> Result<(), ComhairleError> {
    if conversation.organization_id == organization_id {
        return Ok(());
    }

    if let Some(organization_id) = organization_id {
        organization::get_by_id(&state.db, &organization_id).await?;
        let is_organization_admin = can_perform_action(
            state,
            &organization_id,
            organization_permissions::Action::Update,
            &user.id,
            None,
        )
        .await?;
        if !is_organization_admin {
            return Err(ComhairleError::UserNotAuthorized);
        }
    }

    demographics::steps::ensure_steps_usable_by(&state.db, conversation.id, organization_id).await
}

/// Featuring puts a conversation on everyone's home page, so it needs a system permission
/// rather than any role on the conversation itself.
async fn ensure_can_feature(
    state: &Arc<ComhairleState>,
    user: &User,
) -> Result<(), ComhairleError> {
    let can_feature = can_perform_action(
        state,
        &permissions::SYSTEM_RESOURCE_ID,
        permissions::system::Action::ConversationFeature,
        &user.id,
        None,
    )
    .await?;
    if can_feature {
        Ok(())
    } else {
        Err(ComhairleError::UserNotAuthorized)
    }
}

/// Update conversation handler
#[instrument(err(Debug), skip(state))]
async fn update_conversation(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Path(conversation_id): Path<Uuid>,
    Json(conversation): Json<PartialConversation>,
) -> Result<(StatusCode, Json<ConversationDto>), ComhairleError> {
    if let Some(organization_id) = conversation.organization_id {
        let current = conversation::get_by_id(&state.db, &conversation_id).await?;
        ensure_can_change_hosting_organization(&state, &user, &current, organization_id).await?;
    }
    if conversation.is_featured.is_some() {
        ensure_can_feature(&state, &user).await?;
    }
    let conversation = conversation::update(&state.db, &conversation_id, &conversation).await?;
    let conversation: ConversationDto = conversation.into();
    Ok((StatusCode::OK, Json(conversation)))
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct HostingOrganizationRequest {
    /// The hosting organization, or null for a conversation with no organization.
    pub organization_id: Option<Uuid>,
}

/// Set or clear the organization hosting a conversation. Setting requires administering that
/// organization. Demographic questions and forms are picked from the hosting organization's
/// banks, so the change is refused while a step uses an item the new organization cannot see.
#[instrument(err(Debug), skip(state))]
async fn set_conversation_hosting_organization(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Path(conversation_id): Path<Uuid>,
    Json(request): Json<HostingOrganizationRequest>,
) -> Result<(StatusCode, Json<ConversationDto>), ComhairleError> {
    let current = conversation::get_by_id(&state.db, &conversation_id).await?;
    ensure_can_change_hosting_organization(&state, &user, &current, request.organization_id)
        .await?;
    let conversation = conversation::set_hosting_organization(
        &state.db,
        &conversation_id,
        request.organization_id,
    )
    .await?;
    Ok((StatusCode::OK, Json(conversation.into())))
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct TransferOwnershipRequest {
    /// Exactly one of `new_owner_id` or `new_owner_email` identifies the new owning user.
    pub new_owner_id: Option<Uuid>,
    pub new_owner_email: Option<String>,
}

/// Transfer a conversation to another user. Only the current owner or a super administrator may
/// do this. The previous owner keeps the conversation Admin role so they are not locked out.
#[instrument(err(Debug), skip(state))]
async fn transfer_conversation_ownership(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Path(conversation_id): Path<Uuid>,
    Json(request): Json<TransferOwnershipRequest>,
) -> Result<(StatusCode, Json<ConversationDto>), ComhairleError> {
    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;
    if conversation.owner_id != user.id && !is_user_super_admin(&state, &user).await {
        return Err(ComhairleError::UserNotAuthorized);
    }

    let new_owner = match (request.new_owner_id, request.new_owner_email) {
        (Some(id), None) => users::get_user_by_id(&id, &state.db).await?,
        (None, Some(email)) => users::get_user_by_email(email.trim(), &state.db).await?,
        _ => {
            return Err(ComhairleError::BadRequest(
                "Exactly one of new_owner_id or new_owner_email must be provided".into(),
            ));
        }
    };

    if new_owner.id == conversation.owner_id {
        return Err(ComhairleError::BadRequest(
            "That user already owns this conversation".into(),
        ));
    }
    if !is_user_admin(&state, &new_owner).await {
        return Err(ComhairleError::BadRequest(
            "Conversations can only be transferred to an admin user".into(),
        ));
    }

    let updated = conversation::set_owner(&state.db, &conversation_id, new_owner.id).await?;

    let previous_owner_access = grant_role(
        &state,
        GrantRoleRequest {
            actor_id: ActorId::User(conversation.owner_id),
            permission_triplet: Role::Admin.triplet(&conversation_id)?,
            granted_by: &user.id,
            grant_reason: "Previous owner after ownership transfer",
        },
    )
    .await;
    match previous_owner_access {
        Ok(_) | Err(ComhairleError::RoleAlreadyGranted(_)) => {}
        Err(error) => return Err(error),
    }

    Ok((StatusCode::OK, Json(updated.into())))
}

/// Shallow-merge the request body into the conversation's `metadata` jsonb
/// column. Keys present in the body are written; keys not present are left
/// untouched. The body must be a JSON object.
#[instrument(err(Debug), skip(state))]
async fn patch_conversation_metadata(
    State(state): State<Arc<ComhairleState>>,
    Path(id): Path<Uuid>,
    Json(patch): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<ConversationDto>), ComhairleError> {
    let conversation = conversation::patch_metadata(&state.db, &id, &patch).await?;
    let conversation: ConversationDto = conversation.into();
    Ok((StatusCode::OK, Json(conversation)))
}

/// List conversations handler
#[instrument(err(Debug), skip(state))]
async fn list_conversations(
    State(state): State<Arc<ComhairleState>>,
    OrderParams(order_options): OrderParams<ConversationOrderOptions>,
    Query(mut filter_options): Query<ConversationFilterOptions>,
    Query(page_options): Query<PageOptions>,
    LocaleExtractor(locale): LocaleExtractor,
) -> Result<(StatusCode, Json<PaginatedResults<LocalizedConversationDto>>), ComhairleError> {
    filter_options.enforce_live();

    let results = conversation::list(
        &state.db,
        page_options,
        order_options,
        filter_options,
        Some(locale),
    )
    .await?;

    Ok((StatusCode::OK, Json(with_media(&state, results).await?)))
}

/// Resolve conversation images, falling back to the configured default image.
async fn with_media(
    state: &ComhairleState,
    results: PaginatedResults<LocalizedConversation>,
) -> Result<PaginatedResults<LocalizedConversationDto>, ComhairleError> {
    let media = MediaResolver::load(
        &state.db,
        &results
            .records
            .iter()
            .filter_map(|c| c.image)
            .collect::<Vec<_>>(),
    )
    .await?;

    Ok(FromWithMedia::from_with_media(
        results,
        &media,
        &state.config.default_conversation_image_url,
    ))
}

#[instrument(err(Debug), skip(state))]
async fn launch_conversation(
    State(state): State<Arc<ComhairleState>>,
    Path(conversation_id): Path<Uuid>,
) -> Result<(StatusCode, Json<ConversationDto>), ComhairleError> {
    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;
    if conversation.is_live {
        return Err(ComhairleError::ConversationAlreadyLive);
    }

    let conversation: ConversationDto = conversation::launch(&state.db, conversation_id, &state)
        .await?
        .into();
    Ok((StatusCode::OK, Json(conversation)))
}

#[derive(Deserialize, JsonSchema, Debug)]
pub struct GetConversationQuery {
    #[serde(rename = "withTranslations", default)]
    pub with_translations: bool,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
#[serde(untagged)]
#[allow(
    clippy::large_enum_variant,
    reason = "built once per request and serialized immediately"
)]
pub enum ConversationResponse {
    WithTranslations(ConversationWithTranslations),
    Localized(LocalizedConversationDto),
}

/// Get a specific conversation
#[instrument(err(Debug), skip(state, jar))]
async fn get_conversation(
    State(state): State<Arc<ComhairleState>>,
    Path(conversation_ident): Path<IdOrSlug>,
    Query(query): Query<GetConversationQuery>,
    OptionalUser(user): OptionalUser,
    LocaleExtractor(locale): LocaleExtractor,
    jar: CookieJar,
) -> Result<(StatusCode, Json<ConversationResponse>), ComhairleError> {
    info!("Attempting to get conversation {conversation_ident:#?}");

    // Get the original conversation first
    let original_conversation =
        conversation::get_by_id_or_slug(&state.db, &conversation_ident).await?;

    ensure_can_read(&state, &original_conversation, user.as_ref(), &jar).await?;

    // Translation ids are what editors write to, so anyone who can update the conversation gets them.
    let should_return_with_translations = if query.with_translations
        && let Some(user) = &user
    {
        is_user_admin(&state, user).await
            || get_actor_roles_for_resource(
                &state,
                "conversation",
                &original_conversation.id,
                ActorId::User(user.id),
            )
            .await?
            .iter()
            .map(|role| Role::from_str(role))
            .any(|role| match role {
                Ok(role) => role.allows(Action::Update) || role.allows(Action::Translate),
                Err(_) => false,
            })
    } else {
        false
    };

    if should_return_with_translations {
        // Convert to ConversationWithTranslations
        let conversation_with_translations =
            ConversationWithTranslations::from_original(&state.db, original_conversation, &locale)
                .await?;

        Ok((
            StatusCode::OK,
            Json(ConversationResponse::WithTranslations(
                conversation_with_translations,
            )),
        ))
    } else {
        // Return localized conversation as before
        info!("Trying to get localized translations for {locale}");
        let conversation =
            conversation::get_localised_by_id_or_slug(&state.db, &conversation_ident, &locale)
                .await?;

        let media = MediaResolver::load(
            &state.db,
            &conversation.image.map(|image| [image]).unwrap_or_default(),
        )
        .await?;

        let conversation = FromWithMedia::from_with_media(
            conversation,
            &media,
            &state.config.default_conversation_image_url,
        );

        Ok((
            StatusCode::OK,
            Json(ConversationResponse::Localized(conversation)),
        ))
    }
}

/// A draft conversation is readable by its team, or by anyone who unlocked its preview with
/// the preview password. Being logged in is not enough on its own: preview visitors get an
/// anonymous account, so every one of them is logged in.
async fn ensure_can_read(
    state: &Arc<ComhairleState>,
    conversation: &Conversation,
    user: Option<&User>,
    jar: &CookieJar,
) -> Result<(), ComhairleError> {
    if conversation.is_live {
        return Ok(());
    }

    if let Some(user) = user
        && can_perform_action(
            state,
            &conversation.id,
            Action::Read,
            &user.id,
            Some(&conversation.owner_id),
        )
        .await?
    {
        return Ok(());
    }

    if has_preview_grant(state, jar, conversation.id).await? {
        return Ok(());
    }

    let fallback = if user.is_some() {
        ComhairleError::UserNotAuthorized
    } else {
        ComhairleError::NoLoggedInUser
    };
    Err(preview_denied_error(state, conversation.id, fallback).await?)
}

/// List organizations that are co-hosts of a conversation, inferred from permissions.
#[instrument(err(Debug), skip(state))]
async fn list_conversation_cohosts(
    State(state): State<Arc<ComhairleState>>,
    Path(conversation_id): Path<Uuid>,
) -> Result<(StatusCode, Json<Vec<OrganizationWithPermissionDto>>), ComhairleError> {
    let owning_organization_id = conversation::get_by_id(&state.db, &conversation_id)
        .await?
        .organization_id;
    let organizations = permissions::list_organizations_with_permission(
        &state.db,
        "conversation",
        conversation_id,
        Some(Role::Observer.as_ref()),
    )
    .await?
    .into_iter()
    .filter(|organization| Some(organization.id) != owning_organization_id)
    .collect();

    Ok((StatusCode::OK, Json(organizations)))
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct CohostInfo {
    pub organization_id: Uuid,
}

/// Add an organization as a co-host of a conversation.
#[instrument(err(Debug), skip(state))]
async fn add_conversation_cohost(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Path(conversation_id): Path<Uuid>,
    Json(cohost_info): Json<CohostInfo>,
) -> Result<(StatusCode, Json<OrganizationWithPermissionDto>), ComhairleError> {
    let organization = organization::get_by_id(&state.db, &cohost_info.organization_id).await?;

    let _ = grant_role(
        &state,
        GrantRoleRequest {
            actor_id: ActorId::Group(organization.user_group_id),
            permission_triplet: Role::Observer.triplet(&conversation_id)?,
            granted_by: &user.id,
            grant_reason: "Added as co-host",
        },
    )
    .await?;

    let result = OrganizationWithPermissionDto {
        id: cohost_info.organization_id,
        name: organization.name,
        role_name: Role::Observer.as_ref().into(),
    };

    Ok((StatusCode::CREATED, Json(result)))
}

/// Remove an organization as a co-host of a conversation.
#[instrument(err(Debug), skip(state))]
async fn remove_conversation_cohost(
    State(state): State<Arc<ComhairleState>>,
    Path((conversation_id, cohost_id)): Path<(Uuid, Uuid)>,
) -> Result<(StatusCode, Json<OrganizationWithPermissionDto>), ComhairleError> {
    let organization = organization::get_by_id(&state.db, &cohost_id).await?;

    permissions::revoke_role(
        &state,
        RevokeRoleRequest {
            actor_id: ActorId::Group(
                crate::models::user_group::organization_group(&state.db, cohost_id).await?,
            ),
            permission_triplet: Role::Observer.triplet(&conversation_id)?,
        },
    )
    .await?;

    let result = OrganizationWithPermissionDto {
        id: cohost_id,
        name: organization.name,
        role_name: Role::Observer.as_ref().into(),
    };

    Ok((StatusCode::OK, Json(result)))
}

/// Delete a specific conversation
#[instrument(err(Debug), skip(state))]
async fn delete_conversation(
    State(state): State<Arc<ComhairleState>>,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<ConversationDto>), ComhairleError> {
    let conversation = conversation::delete(&state, &state.bot_service, &id).await?;
    let conversation: ConversationDto = conversation.into();

    Ok((StatusCode::OK, Json(conversation)))
}

#[derive(Deserialize, JsonSchema, Debug)]
pub struct SendNotificationRequest {
    pub title: String,
    pub content: String,
    pub notification_type: Option<crate::models::notification::NotificationType>,
    pub delivery_method: Option<DeliveryMethod>,
    /// Required when delivery_method is "email". HTML body produced by the
    /// rich text editor; rendered into a branded email template.
    pub html_content: Option<String>,
    /// When set, the email is delivered only to this address as a preview and
    /// no audit notification row or per-user delivery is created. Requires
    /// delivery_method = email.
    pub test_email_recipient: Option<String>,
}

#[derive(Deserialize, JsonSchema, Debug)]
pub struct RegisterEmailRequest {
    pub email: String,
    pub receive_updates_by_email: bool,
    pub receive_similar_conversation_updates_by_email: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegisterEmailResponse {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub email: String,
    pub message: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SendEmailNotificationResponse {
    pub notification_id: Uuid,
    participants_notified: i32,
    message: String,
    /// Emails that the SMTP server rejected. Only populated for the email
    /// delivery path; always empty for in-app notifications.
    #[serde(default)]
    failed_recipients: Vec<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NotificationRecipientsResponse {
    /// Number of distinct workflow participants (in-app delivery target count).
    pub participant_count: i32,
    /// Email addresses opted in to broadcast emails for this conversation.
    pub email_recipients: Vec<String>,
    /// Convenience count of `email_recipients`.
    pub email_recipient_count: i32,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParticipationCountResponse {
    pub participant_count: u64,
}

/// Open to participants so the thank-you page can show it, with the same draft gate as
/// `get_conversation`.
#[instrument(err(Debug), skip(state, jar))]
async fn get_participation_count(
    State(state): State<Arc<ComhairleState>>,
    Path(conversation_id): Path<Uuid>,
    OptionalUser(user): OptionalUser,
    jar: CookieJar,
) -> Result<(StatusCode, Json<ParticipationCountResponse>), ComhairleError> {
    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;
    ensure_can_read(&state, &conversation, user.as_ref(), &jar).await?;
    let participant_count =
        user_progress::count_people_who_have_taken_part(&state.db, &conversation_id).await?;

    Ok((
        StatusCode::OK,
        Json(ParticipationCountResponse { participant_count }),
    ))
}

/// Preview the recipient lists for the notify page (count + email list).
#[instrument(err(Debug), skip(state))]
async fn get_notification_recipients(
    State(state): State<Arc<ComhairleState>>,
    RequiredAdminUser(user): RequiredAdminUser,
    Path(conversation_id): Path<Uuid>,
) -> Result<(StatusCode, Json<NotificationRecipientsResponse>), ComhairleError> {
    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;
    if conversation.owner_id != user.id {
        return Err(ComhairleError::UserNotAuthorized);
    }

    let participant_ids =
        user_participation::get_participant_user_ids_for_conversation(&state.db, &conversation_id)
            .await?;
    let email_recipients =
        user_conversation_preferences::get_opted_in_broadcast_emails(&state.db, &conversation_id)
            .await?;

    Ok((
        StatusCode::OK,
        Json(NotificationRecipientsResponse {
            participant_count: participant_ids.len() as i32,
            email_recipient_count: email_recipients.len() as i32,
            email_recipients,
        }),
    ))
}

/// Send notification to all conversation participants
#[instrument(err(Debug), skip(state))]
async fn send_notification_to_participants(
    State(state): State<Arc<ComhairleState>>,
    RequiredAdminUser(user): RequiredAdminUser,
    Path(conversation_id): Path<Uuid>,
    Json(request): Json<SendNotificationRequest>,
) -> Result<(StatusCode, Json<SendEmailNotificationResponse>), ComhairleError> {
    // Verify conversation exists and user has permission
    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;

    if conversation.owner_id != user.id {
        return Err(ComhairleError::UserNotAuthorized);
    }

    let delivery_method = request
        .delivery_method
        .clone()
        .unwrap_or(DeliveryMethod::InApp);

    if let Some(test_recipient) = request.test_email_recipient.clone() {
        if !matches!(delivery_method, DeliveryMethod::Email) {
            return Err(ComhairleError::BadRequest(
                "test_email_recipient is only valid when delivery_method is email".into(),
            ));
        }
        return send_test_broadcast_email(&state, request, test_recipient).await;
    }

    match delivery_method {
        DeliveryMethod::Email => {
            send_broadcast_email_to_opted_in(&state, &conversation_id, request).await
        }
        DeliveryMethod::InApp => {
            send_in_app_notification_to_participants(&state, &conversation_id, request).await
        }
    }
}

async fn send_test_broadcast_email(
    state: &Arc<ComhairleState>,
    request: SendNotificationRequest,
    recipient: String,
) -> Result<(StatusCode, Json<SendEmailNotificationResponse>), ComhairleError> {
    let html_content = request.html_content.ok_or_else(|| {
        ComhairleError::BadRequest("html_content is required when delivery_method is email".into())
    })?;

    state
        .mailer
        .send_conversation_broadcast_email(&recipient, &request.title, &html_content)
        .map_err(|e| {
            tracing::warn!(
                "Failed to send test broadcast email to {}: {:?}",
                recipient,
                e
            );
            ComhairleError::BadRequest(format!("Failed to send test email: {}", e))
        })?;

    Ok((
        StatusCode::OK,
        Json(SendEmailNotificationResponse {
            notification_id: Uuid::nil(),
            participants_notified: 1,
            message: format!("Test email sent to {}", recipient),
            failed_recipients: vec![],
        }),
    ))
}

async fn send_in_app_notification_to_participants(
    state: &Arc<ComhairleState>,
    conversation_id: &Uuid,
    request: SendNotificationRequest,
) -> Result<(StatusCode, Json<SendEmailNotificationResponse>), ComhairleError> {
    let create_notification = CreateNotification {
        title: request.title,
        content: request.content,
        notification_type: request.notification_type,
        context_type: Some(NotificationContextType::Conversation),
        context_id: Some(*conversation_id),
    };

    let notification = notification_model::create(&state.db, &create_notification).await?;

    let participant_user_ids =
        user_participation::get_participant_user_ids_for_conversation(&state.db, conversation_id)
            .await?;

    if participant_user_ids.is_empty() {
        return Ok((
            StatusCode::OK,
            Json(SendEmailNotificationResponse {
                notification_id: notification.id,
                participants_notified: 0,
                message: "No participants found for this conversation".to_string(),
                failed_recipients: vec![],
            }),
        ));
    }

    let deliveries: Vec<CreateNotificationDelivery> = participant_user_ids
        .into_iter()
        .map(|user_id| CreateNotificationDelivery {
            notification_id: notification.id,
            user_id,
            delivery_method: Some(DeliveryMethod::InApp),
        })
        .collect();

    let created_deliveries =
        notification_delivery_model::create_bulk(&state.db, &deliveries).await?;

    let notification_level = notification.notification_type.to_string();

    for delivery in &created_deliveries {
        let _ = crate::websockets::handlers::notifications::NotificationMessageHandler::send_notification_to_user(
            state,
            &delivery.user_id,
            &notification.id,
            &notification.title,
            &notification.content,
            &notification_level,
        )
        .await;
    }

    Ok((
        StatusCode::CREATED,
        Json(SendEmailNotificationResponse {
            notification_id: notification.id,
            participants_notified: created_deliveries.len() as i32,
            message: format!(
                "Notification sent to {} participants",
                created_deliveries.len()
            ),
            failed_recipients: vec![],
        }),
    ))
}

async fn send_broadcast_email_to_opted_in(
    state: &Arc<ComhairleState>,
    conversation_id: &Uuid,
    request: SendNotificationRequest,
) -> Result<(StatusCode, Json<SendEmailNotificationResponse>), ComhairleError> {
    let html_content = request.html_content.ok_or_else(|| {
        ComhairleError::BadRequest("html_content is required when delivery_method is email".into())
    })?;

    // Create a notification row for the audit trail. The HTML body lives in
    // `content` so the record reflects what was actually sent; no per-user
    // NotificationDelivery rows are created because anonymous opt-ins have
    // no associated user.
    let create_notification = CreateNotification {
        title: request.title.clone(),
        content: html_content.clone(),
        notification_type: request.notification_type,
        context_type: Some(NotificationContextType::Conversation),
        context_id: Some(*conversation_id),
    };

    let notification = notification_model::create(&state.db, &create_notification).await?;

    let recipient_emails =
        user_conversation_preferences::get_opted_in_broadcast_emails(&state.db, conversation_id)
            .await?;

    if recipient_emails.is_empty() {
        return Ok((
            StatusCode::OK,
            Json(SendEmailNotificationResponse {
                notification_id: notification.id,
                participants_notified: 0,
                message: "No participants have opted in to email updates for this conversation"
                    .to_string(),
                failed_recipients: vec![],
            }),
        ));
    }

    let mut sent = 0i32;
    let mut failed_recipients: Vec<String> = Vec::new();
    let mut last_error: Option<String> = None;
    for email in &recipient_emails {
        match state
            .mailer
            .send_conversation_broadcast_email(email, &request.title, &html_content)
        {
            Ok(()) => sent += 1,
            Err(e) => {
                tracing::warn!("Failed to send broadcast email to {}: {:?}", email, e);
                failed_recipients.push(email.clone());
                last_error = Some(e.to_string());
            }
        }
    }

    let message = match (sent, failed_recipients.len()) {
        (0, n) => format!(
            "Failed to send to all {} recipients: {}",
            n,
            last_error.unwrap_or_else(|| "unknown error".into())
        ),
        (s, 0) => format!("Email sent to {} recipients", s),
        (s, n) => format!(
            "Email sent to {} of {} recipients ({} failed)",
            s,
            s + n as i32,
            n
        ),
    };

    Ok((
        StatusCode::CREATED,
        Json(SendEmailNotificationResponse {
            notification_id: notification.id,
            participants_notified: sent,
            message,
            failed_recipients,
        }),
    ))
}

/// Register email for conversation updates
#[instrument(err(Debug), skip(state))]
async fn register_email_for_updates(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Path(conversation_id): Path<Uuid>,
    Json(request): Json<RegisterEmailRequest>,
) -> Result<(StatusCode, Json<RegisterEmailResponse>), ComhairleError> {
    let _conversation = conversation::get_by_id(&state.db, &conversation_id).await?;

    let participant_ids =
        user_participation::get_participant_user_ids_for_conversation(&state.db, &conversation_id)
            .await?;
    if !participant_ids.contains(&user.id) {
        return Err(ComhairleError::UserNotAuthorized);
    }

    // Check if email is already registered for this conversation
    if let Ok(_existing) = email_recipients_model::get_by_conversation_and_email(
        &state.db,
        &conversation_id,
        &request.email,
    )
    .await
    {
        return Ok((
            StatusCode::OK,
            Json(RegisterEmailResponse {
                id: _existing.id,
                conversation_id,
                email: request.email.clone(),
                message: "Email is already registered for updates on this conversation".to_string(),
            }),
        ));
    }

    // Create new email registration
    let create_request = CreateConversationEmailNotificationRecipients {
        conversation_id,
        email: request.email.clone(),
        receive_updates_by_email: request.receive_updates_by_email,
        receive_similar_conversation_updates_by_email: request
            .receive_similar_conversation_updates_by_email,
    };

    let recipient = email_recipients_model::create(&state.db, &create_request).await?;

    Ok((
        StatusCode::CREATED,
        Json(RegisterEmailResponse {
            id: recipient.id,
            conversation_id,
            email: request.email,
            message: "Successfully registered for email updates".to_string(),
        }),
    ))
}

type CsvExportResponse = (StatusCode, [(String, String); 2], String);

#[instrument(err(Debug), skip(state))]
async fn export_conversation_contacts(
    State(state): State<Arc<ComhairleState>>,
    Path(conversation_id): Path<Uuid>,
) -> Result<CsvExportResponse, ComhairleError> {
    // Get all contacts who opted in
    let contacts =
        user_conversation_preferences::get_contacts_for_export(&state.db, &conversation_id).await?;

    // Generate CSV
    let mut csv_output = Vec::new();
    {
        let mut writer = csv::Writer::from_writer(&mut csv_output);

        // Write headers
        writer.write_record([
            "Email",
            "User Type",
            "Conversation Updates",
            "Similar Conversations Updates",
            "Signup Date",
        ])?;

        // Write data rows
        for contact in contacts {
            writer.write_record(&[
                contact.email,
                contact.user_type,
                if contact.conversation_updates {
                    "Yes"
                } else {
                    "No"
                }
                .to_string(),
                if contact.similar_conversations_updates {
                    "Yes"
                } else {
                    "No"
                }
                .to_string(),
                contact.signup_date.to_rfc3339(),
            ])?;
        }

        writer.flush()?;
    }

    let csv_string = String::from_utf8(csv_output)?;
    let filename = format!(
        "conversation-contacts-{}.csv",
        chrono::Utc::now().format("%Y-%m-%d")
    );

    Ok((
        StatusCode::OK,
        [
            (
                "Content-Type".to_string(),
                "text/csv; charset=utf-8".to_string(),
            ),
            (
                "Content-Disposition".to_string(),
                format!("attachment; filename=\"{}\"", filename),
            ),
        ],
        csv_string,
    ))
}

fn render_demographics_csv(
    export: &demographics::types::ConversationDemographicsExport,
) -> Result<String, ComhairleError> {
    let mut csv_output = Vec::new();
    {
        let mut writer = csv::Writer::from_writer(&mut csv_output);

        let headers = ["User ID".to_string(), "Profile Created At".to_string()]
            .into_iter()
            .chain(
                export
                    .questions
                    .iter()
                    .map(|question| question.text.clone()),
            );
        writer.write_record(headers)?;

        for participant in &export.participants {
            let cells = [
                participant.user_id.to_string(),
                participant.profile_created_at.to_rfc3339(),
            ]
            .into_iter()
            .chain(export.questions.iter().map(|question| {
                participant
                    .answers
                    .get(&question.question_id)
                    .map(render_answer_cell)
                    .unwrap_or_default()
            }));
            writer.write_record(cells)?;
        }

        writer.flush()?;
    }
    Ok(String::from_utf8(csv_output)?)
}

fn render_answer_cell(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

#[instrument(err(Debug), skip(state))]
async fn export_conversation_demographics(
    State(state): State<Arc<ComhairleState>>,
    LocaleExtractor(locale): LocaleExtractor,
    Path(conversation_id): Path<Uuid>,
) -> Result<CsvExportResponse, ComhairleError> {
    let export =
        demographics::report::export_for_conversation(&state.db, &conversation_id, &locale).await?;
    let csv_string = render_demographics_csv(&export)?;
    let filename = format!(
        "conversation-demographics-{}.csv",
        chrono::Utc::now().format("%Y-%m-%d")
    );

    Ok((
        StatusCode::OK,
        [
            (
                "Content-Type".to_string(),
                "text/csv; charset=utf-8".to_string(),
            ),
            (
                "Content-Disposition".to_string(),
                format!("attachment; filename=\"{}\"", filename),
            ),
        ],
        csv_string,
    ))
}

pub fn router() -> ApiRouter<Arc<ComhairleState>> {
    let requirement = PermissionRequirement::<ConversationResource>::new;
    let system_requirement = PermissionRequirement::<SystemResource>::new;
    ApiRouter::new()
        .merge(areas::router())
        .api_route(
            "/",
            post_with(create_conversation, |op| {
                op.id("CreateConversation")
                    .summary("Create a new conversation")
                    .tag("Conversation")
                    .description("Creates a new conversation")
                    .response::<201, Json<ConversationDto>>()
            })
                .route_layer(from_fn_with_state(system_requirement(crate::models::permissions::system::Action::ConversationCreate), permission_middleware::<SystemResource>))
        )
        .api_route(
            "/",
            get_with(list_conversations, |op| {
                op.id("ListConversations")
                    .summary("List conversations with optional filtering and ordering")
                    .tag("Conversation")
                    .description("List conversations")
                    .response::<200, Json<PaginatedResults<LocalizedConversationDto>>>()
            }),
        )
        .api_route(
            "/{conversation_id}",
            get_with(get_conversation, |op| {
                op.id("GetConversation")
                    .summary("Get a conversation by id or slug")
                    .tag("Conversation")
                    .description("Get a conversation by id or slug. If user is admin and withTranslations=true, returns detailed translation data.")
                    .response::<200, Json<ConversationResponse>>()
            }),
        )
        .api_route(
            "/{conversation_id}",
            put_with(update_conversation, |op| {
                op.id("UpdateConversation")
                    .summary("Update a conversation")
                    .tag("Conversation")
                    .description("Update a conversation")
                    .response::<200, Json<ConversationDto>>()
            })
                .route_layer(from_fn_with_state(requirement(Action::Update), permission_middleware::<ConversationResource>)),
    )
        .api_route(
            "/{conversation_id}",
            delete_with(delete_conversation, |op| {
                op.id("DeleteConversation")
                    .summary("Delete the conversation and all related content")
                    .tag("Conversation")
                    .description("Delete the conversation and all related content")
                    .response::<200, Json<ConversationDto>>()
            })
                .route_layer(from_fn_with_state(requirement(Action::Delete), permission_middleware::<ConversationResource>)),
        )
        .api_route(
            "/{conversation_id}/metadata",
            patch_with(patch_conversation_metadata, |op| {
                op.id("PatchConversationMetadata")
                    .summary("Shallow-merge keys into conversation metadata")
                    .tag("Conversation")
                    .description(
                        "Accepts a JSON object and merges it into the conversation's \
                         `metadata` jsonb column at the top level. Keys in the body \
                         overwrite existing keys; keys not present are left untouched. \
                         Nested objects are replaced, not deep-merged.",
                    )
                    .response::<200, Json<ConversationDto>>()
            })
                .route_layer(from_fn_with_state(requirement(Action::Update), permission_middleware::<ConversationResource>)),
        )
        .api_route(
            "/{conversation_id}/organization",
            put_with(set_conversation_hosting_organization, |op| {
                op.id("SetConversationHostingOrganization")
                    .summary("Set or clear the organization hosting a conversation")
                    .security_requirement("JWT")
                    .response::<200, Json<ConversationDto>>()
            })
                .route_layer(from_fn_with_state(requirement(Action::Admin), permission_middleware::<ConversationResource>)),
        )
        .api_route(
            "/{conversation_id}/transfer-ownership",
            post_with(transfer_conversation_ownership, |op| {
                op.id("TransferConversationOwnership")
                    .summary("Transfer a conversation to another user")
                    .security_requirement("JWT")
                    .response::<200, Json<ConversationDto>>()
            })
                .route_layer(from_fn_with_state(requirement(Action::Admin), permission_middleware::<ConversationResource>)),
        )
        .api_route(
            "/{conversation_id}/launch",
            put_with(launch_conversation, |op| {
                op.id("LaunchConversation")
                    .summary("Makes the conversation live")
                    .tag("Conversation")
                    .description("Makes the conversation live for participants")
                    .response::<200, Json<ConversationDto>>()
            })
                .route_layer(from_fn_with_state(requirement(Action::Launch), permission_middleware::<ConversationResource>)),
        )
        .api_route(
            "/{conversation_id}/cohosts",
            get_with(list_conversation_cohosts, |op| {
                op.id("ListConversationCoHostOrganizations")
                    .summary("List co-host organizations for a conversation")
                    .tag("Conversation")
                    .description(
                        "Returns organizations that hold the conversation co-host role for this conversation.",
                    )
                    .response::<200, Json<Vec<OrganizationWithPermissionDto>>>()
            })
                .route_layer(from_fn_with_state(requirement(Action::Read), permission_middleware::<ConversationResource>)),
        )
        .api_route(
            "/{conversation_id}/cohosts",
            post_with(add_conversation_cohost, |op| {
                op.id("AddConversationCoHostOrganization")
                    .summary("Add an organization as a co-host for a conversation")
                    .tag("Conversation")
                    .description(
                        "Grants the conversation co-host role to the specified organization.",
                    )
                    .response::<201, Json<OrganizationWithPermissionDto>>()
            })
                .route_layer(from_fn_with_state(requirement(Action::Admin), permission_middleware::<ConversationResource>)),
        )
        .api_route(
            "/{conversation_id}/cohosts/{cohost_id}",
            delete_with(remove_conversation_cohost, |op| {
                op.id("RemoveConversationCoHostOrganization")
                    .summary("Remove an organization as a co-host for a conversation")
                    .tag("Conversation")
                    .description(
                        "Revokes the conversation co-host role from the specified organization.",
                    )
                    .response::<200, Json<OrganizationWithPermissionDto>>()
            })
                .route_layer(from_fn_with_state(requirement(Action::Admin), permission_middleware::<ConversationResource>)),
        )
        .api_route(
            "/{conversation_id}/notifications",
            post_with(send_notification_to_participants, |op| {
                op.id("SendNotificationToParticipants")
                    .summary("Send notification to all conversation participants")
                    .description("Creates a notification and sends it to all users participating in workflows within the conversation. Only conversation owners can send notifications.")
                    .response::<201, Json<SendEmailNotificationResponse>>()
                    .tag("Notifications")
            })
                .route_layer(from_fn_with_state(requirement(Action::Admin), permission_middleware::<ConversationResource>)),
        )
        .api_route(
            "/{conversation_id}/notifications/recipients",
            get_with(get_notification_recipients, |op| {
                op.id("GetNotificationRecipients")
                    .summary("Preview notification recipients")
                    .description("Returns participant count for in-app delivery and the list of email addresses opted in to broadcast emails. Owner-only.")
                    .response::<200, Json<NotificationRecipientsResponse>>()
                    .tag("Notifications")
            })
                .route_layer(from_fn_with_state(requirement(Action::Admin), permission_middleware::<ConversationResource>)),
        )
        .api_route(
            "/{conversation_id}/participation-count",
            get_with(get_participation_count, |op| {
                op.id("GetParticipationCount")
                    .summary("Count the people who have taken part")
                    .description("Returns how many distinct people have at least one done step in this conversation.")
                    .response::<200, Json<ParticipationCountResponse>>()
                    .tag("Conversation")
            }),
        )
        .api_route(
            "/{conversation_id}/email-updates",
            post_with(register_email_for_updates, |op| {
                op.id("RegisterEmailForUpdates")
                    .summary("Register email address for conversation updates")
                    .description("Lets a participant on the conversation (usually a guest) register an email address to receive updates about it. If the email is already registered, returns the existing registration.")
                    .response::<201, Json<RegisterEmailResponse>>()
                    .response::<200, Json<RegisterEmailResponse>>()
                    .tag("Email Notifications")
            }),
        )
        .api_route(
            "/{conversation_id}/contacts/export",
            get_with(export_conversation_contacts, |op| {
                op.id("ExportConversationContacts")
                    .summary("Export contact list for conversation")
                    .description("Exports a CSV file containing all users who have opted in to receive email updates for this conversation")
                    .tag("Conversation")
            })
                    .route_layer(from_fn_with_state(requirement(Action::Export), permission_middleware::<ConversationResource>)),
        )
        .api_route(
            "/{conversation_id}/demographics/export",
            get_with(export_conversation_demographics, |op| {
                op.id("ExportConversationDemographics")
                    .summary("Export demographics for conversation participants")
                    .description("Exports consented participant demographics. Requires conversation data access.")
                    .tag("Conversation")
            })
                .route_layer(from_fn_with_state(requirement(Action::Export), permission_middleware::<ConversationResource>)),
        )
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::error::Error;
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::StatusCode;
    use serde_json::json;
    use sqlx::PgPool;
    use uuid::Uuid;

    use crate::bot_service::{ComhairleChat, ComhairleKnowledgeBase, MockComhairleBotService};
    use crate::bulk_storage_service::MockBulkStorageService;
    use crate::config::BotServiceConfig;
    use crate::models::conversation::PartialConversation;
    use crate::models::media::{UploadMediaDto, UploadMediaResponseDto};
    use crate::models::pagination::PaginatedResults;
    use crate::models::permissions::conversation::Role;
    use crate::models::permissions::{
        ActorId, GrantRoleRequest, OrganizationWithPermissionDto, PermissionRole, grant_role,
        system,
    };
    use crate::routes::conversations::dto::{ConversationDto, LocalizedConversationDto};
    use crate::routes::conversations::{CohostInfo, ConversationResponse};
    use crate::routes::permissions::GrantPermissionBody;
    use crate::routes::translations::dto::TextContentDto;
    use crate::test_helpers::{TEST_PASSWORD, UserSession, test_config, test_state};
    use crate::{ComhairleState, setup_server};

    const CONVERSATION_RESOURCE_TYPE: &str = "conversation";

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_set_and_clear_hosting_organization_only_as_organization_admin(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = Arc::new(test_state().db(pool).call()?);
        let app = setup_server(state.clone()).await?;

        let mut org_admin = UserSession::new_admin();
        org_admin.signup(&app).await?;
        let (status, response, _) = org_admin.create_random_organization(&app).await?;
        assert_eq!(status, StatusCode::CREATED, "{response}");
        let organization: crate::routes::organizations::dto::OrganizationDto =
            serde_json::from_value(response)?;

        let mut other_admin = UserSession::new("other_admin", TEST_PASSWORD, "test1@crown-shy.com");
        other_admin.signup(&app).await?;
        grant_role(
            &state,
            GrantRoleRequest {
                actor_id: ActorId::User(other_admin.id.unwrap()),
                permission_triplet: system::Role::Admin.system_triplet()?,
                granted_by: &org_admin.id.unwrap(),
                grant_reason: "Hosting organization test setup",
            },
        )
        .await?;

        let (status, response, _) = other_admin
            .create_random_unlaunched_conversation(&app)
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{response}");
        let other_conversation: ConversationDto = serde_json::from_value(response)?;
        let other_url = format!("/conversation/{}/organization", other_conversation.id);
        let (status, _, _) = other_admin
            .put(
                &app,
                &other_url,
                json!({ "organization_id": organization.id })
                    .to_string()
                    .into(),
            )
            .await?;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "an admin of another organization cannot host here"
        );

        let (status, response, _) = org_admin
            .create_random_unlaunched_conversation(&app)
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{response}");
        let conversation: ConversationDto = serde_json::from_value(response)?;
        let url = format!("/conversation/{}/organization", conversation.id);
        let (status, response, _) = org_admin
            .put(
                &app,
                &url,
                json!({ "organization_id": organization.id })
                    .to_string()
                    .into(),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);
        let updated: ConversationDto = serde_json::from_value(response)?;
        assert_eq!(updated.organization_id, Some(organization.id));

        let (status, response, _) = org_admin
            .put(
                &app,
                &url,
                json!({ "organization_id": null }).to_string().into(),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);
        let updated: ConversationDto = serde_json::from_value(response)?;
        assert_eq!(updated.organization_id, None);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_refuse_hosting_organization_change_through_update_for_non_admins(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = Arc::new(test_state().db(pool).call()?);
        let app = setup_server(Arc::clone(&state)).await?;

        let mut org_admin = UserSession::new_admin();
        org_admin.signup(&app).await?;
        let (status, response, _) = org_admin.create_random_organization(&app).await?;
        assert_eq!(status, StatusCode::CREATED, "{response}");
        let organization: crate::routes::organizations::dto::OrganizationDto =
            serde_json::from_value(response)?;

        let mut other_admin = UserSession::new("other_admin", TEST_PASSWORD, "test1@crown-shy.com");
        other_admin.signup(&app).await?;
        grant_role(
            &state,
            GrantRoleRequest {
                actor_id: ActorId::User(other_admin.id.unwrap()),
                permission_triplet: system::Role::Admin.system_triplet()?,
                granted_by: &org_admin.id.unwrap(),
                grant_reason: "Hosting organization test setup",
            },
        )
        .await?;
        let (status, response, _) = other_admin
            .create_random_unlaunched_conversation(&app)
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{response}");
        let conversation: ConversationDto = serde_json::from_value(response)?;

        let (status, _, _) = other_admin
            .put(
                &app,
                &format!("/conversation/{}", conversation.id),
                json!({ "organization_id": organization.id })
                    .to_string()
                    .into(),
            )
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_transfer_ownership_to_another_admin_and_keep_previous_owner_as_admin(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut owner = UserSession::new_admin();
        owner.signup(&app).await?;
        let mut new_owner = UserSession::new("new_owner", TEST_PASSWORD, "test1@crown-shy.com");
        new_owner.signup(&app).await?;
        let mut participant =
            UserSession::new("participant", TEST_PASSWORD, "participant@example.com");
        participant.signup(&app).await?;

        let (_, response, _) = owner.create_random_unlaunched_conversation(&app).await?;
        let conversation: ConversationDto = serde_json::from_value(response)?;
        let url = format!("/conversation/{}/transfer-ownership", conversation.id);
        let draft_url = format!("/conversation/{}", conversation.id);

        let (status, _, _) = new_owner.get(&app, &draft_url).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _, _) = owner
            .post(
                &app,
                &url,
                json!({ "new_owner_email": "participant@example.com" })
                    .to_string()
                    .into(),
            )
            .await?;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "only admin users can receive a conversation"
        );

        let (status, _, _) = owner.post(&app, &url, json!({}).to_string().into()).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (status, _, _) = owner
            .post(
                &app,
                &url,
                json!({ "new_owner_email": "test1@crown-shy.com" })
                    .to_string()
                    .into(),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);

        let (status, _, _) = new_owner.get(&app, &draft_url).await?;
        assert_eq!(status, StatusCode::OK, "new owner can read the draft");
        let (status, _, _) = owner.get(&app, &draft_url).await?;
        assert_eq!(status, StatusCode::OK, "previous owner keeps access");

        let (status, _, _) = owner
            .post(
                &app,
                &url,
                json!({ "new_owner_email": "admin@crown-shy.com" })
                    .to_string()
                    .into(),
            )
            .await?;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "a previous owner holding the Admin role is not the owner"
        );

        let (status, _, _) = new_owner
            .post(
                &app,
                &url,
                json!({ "new_owner_email": "admin@crown-shy.com" })
                    .to_string()
                    .into(),
            )
            .await?;
        assert_eq!(status, StatusCode::OK, "the new owner can transfer it back");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_add_and_list_conversation_cohost_organizations(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut owner_session = UserSession::new_admin();
        owner_session.signup(&app).await?;

        let (_, response, _) = owner_session.create_random_conversation(&app).await?;
        let conversation: ConversationDto = serde_json::from_value(response)?;

        let (_, response, _) = owner_session.create_random_organization(&app).await?;
        let organization: crate::routes::organizations::dto::OrganizationDto =
            serde_json::from_value(response)?;

        let (status, _, _) = owner_session
            .post(
                &app,
                &format!("/conversation/{}/cohosts", conversation.id),
                Body::from(serde_json::to_string(&CohostInfo {
                    organization_id: organization.id,
                })?),
            )
            .await?;

        assert_eq!(status, StatusCode::CREATED);

        let (status, response, _) = owner_session
            .get(&app, &format!("/conversation/{}/cohosts", conversation.id))
            .await?;

        assert_eq!(status, StatusCode::OK);

        let organizations: Vec<OrganizationWithPermissionDto> = serde_json::from_value(response)?;

        assert_eq!(organizations.len(), 1);
        assert_eq!(organizations[0].id, organization.id);
        assert_eq!(organizations[0].role_name, Role::Observer.as_ref());

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_revoke_conversation_cohost_organization(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut owner_session = UserSession::new_admin();
        owner_session.signup(&app).await?;

        let (_, response, _) = owner_session.create_random_conversation(&app).await?;
        let conversation: ConversationDto = serde_json::from_value(response)?;

        let (_, response, _) = owner_session.create_random_organization(&app).await?;
        let organization: crate::routes::organizations::dto::OrganizationDto =
            serde_json::from_value(response)?;

        // Add co-host
        let (status, _, _) = owner_session
            .post(
                &app,
                &format!("/conversation/{}/cohosts", conversation.id),
                Body::from(serde_json::to_string(&CohostInfo {
                    organization_id: organization.id,
                })?),
            )
            .await?;

        assert_eq!(status, StatusCode::CREATED);

        // Remove co-host
        let (status, _, _) = owner_session
            .delete(
                &app,
                &format!(
                    "/conversation/{}/cohosts/{}",
                    conversation.id, organization.id
                ),
            )
            .await?;

        assert_eq!(status, StatusCode::OK);

        // Verify co-host is removed
        let (status, response, _) = owner_session
            .get(&app, &format!("/conversation/{}/cohosts", conversation.id))
            .await?;

        assert_eq!(status, StatusCode::OK);

        let organizations: Vec<OrganizationWithPermissionDto> = serde_json::from_value(response)?;

        assert_eq!(organizations.len(), 0);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_create_conversation_without_bot_service_resources(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut config = test_config()?;
        config.bot_service = None;
        let state = test_state().db(pool).config(config).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (status, response, _) = session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "tags" : ["one", "two", "three"],
                    "is_public" : false,
                    "is_live": true,
                    "is_invite_only" : false,
                    "slug" : "new_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;
        let conversation: ConversationDto = serde_json::from_value(response)?;

        assert_eq!(status, StatusCode::CREATED, "Should be created");
        assert!(
            conversation.knowledge_base_id.is_none(),
            "incorrect knowledge_base_id"
        );
        assert!(conversation.chat_bot_id.is_none(), "incorrect chat_bot_id");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_create_conversation_with_bot_service_resources(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut config = test_config()?;
        config.bot_service = Some(BotServiceConfig {
            host: "test_host".to_string(),
            api_key: "test_api_key".to_string(),
            default_knowledge_base_id: "test_kb_id".to_string(),
            elicitation_bot_agent_id: "test_ea_id".to_string(),
        });
        let state = test_state().db(pool).config(config).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (status, response, _) = session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "tags" : ["one", "two", "three"],
                    "is_public" : false,
                    "is_live": true,
                    "is_invite_only" : false,
                    "slug" : "new_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;
        let conversation: ConversationDto = serde_json::from_value(response)?;

        assert_eq!(status, StatusCode::CREATED, "Should be created");
        assert!(
            conversation.knowledge_base_id.is_some(),
            "incorrect knowledge_base_id"
        );
        assert!(conversation.chat_bot_id.is_some(), "incorrect chat_bot_id");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_list_only_featured_conversations_when_filtered(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = Arc::new(test_state().db(pool).call()?);
        let app = setup_server(state.clone()).await?;

        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;
        grant_system_role(&state, &admin, system::Role::SuperAdmin).await?;

        let (_, featured, _) = admin.create_random_conversation(&app).await?;
        let featured: ConversationDto = serde_json::from_value(featured)?;
        admin.create_random_conversation(&app).await?;

        let (status, response, _) = admin
            .update_conversation(
                &app,
                &featured.id.to_string(),
                json!({ "is_featured": true }),
            )
            .await?;
        assert_eq!(status, StatusCode::OK, "{response}");

        let (status, response, _) = admin.get(&app, "/conversation?is_featured=true").await?;
        assert_eq!(status, StatusCode::OK, "{response}");
        let results: PaginatedResults<LocalizedConversationDto> = serde_json::from_value(response)?;

        assert_eq!(results.total, 1);
        assert_eq!(results.records[0].id, featured.id);
        assert!(results.records[0].is_featured);

        Ok(())
    }

    async fn grant_system_role(
        state: &Arc<ComhairleState>,
        session: &UserSession,
        role: system::Role,
    ) -> Result<(), Box<dyn Error>> {
        let user_id = session.id.unwrap();
        grant_role(
            state,
            GrantRoleRequest {
                actor_id: ActorId::User(user_id),
                permission_triplet: role.system_triplet()?,
                granted_by: &user_id,
                grant_reason: "Featuring test setup",
            },
        )
        .await?;
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_not_let_a_site_admin_feature_a_conversation(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = Arc::new(test_state().db(pool).call()?);
        let app = setup_server(state.clone()).await?;

        let mut site_admin = UserSession::new("site_admin", TEST_PASSWORD, "site@example.com");
        site_admin.signup(&app).await?;
        grant_system_role(&state, &site_admin, system::Role::Admin).await?;
        let (_, conversation, _) = site_admin.create_random_conversation(&app).await?;
        let conversation: ConversationDto = serde_json::from_value(conversation)?;

        let (status, _, _) = site_admin
            .update_conversation(
                &app,
                &conversation.id.to_string(),
                json!({ "is_featured": true }),
            )
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_not_let_a_conversation_editor_feature_it(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = Arc::new(test_state().db(pool).call()?);
        let app = setup_server(state.clone()).await?;

        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;
        let (_, conversation, _) = admin.create_random_conversation(&app).await?;
        let conversation: ConversationDto = serde_json::from_value(conversation)?;

        let mut editor = UserSession::new("editor", TEST_PASSWORD, "editor@example.com");
        editor.signup(&app).await?;
        grant_role(
            &state,
            GrantRoleRequest {
                actor_id: ActorId::User(editor.id.unwrap()),
                permission_triplet: Role::ContentEditor.triplet(&conversation.id)?,
                granted_by: &admin.id.unwrap(),
                grant_reason: "Featuring test setup",
            },
        )
        .await?;

        let id = conversation.id.to_string();
        let (status, _, _) = editor
            .update_conversation(&app, &id, json!({ "is_featured": true }))
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, response, _) = editor
            .update_conversation(&app, &id, json!({ "is_public": true }))
            .await?;
        assert_eq!(
            status,
            StatusCode::OK,
            "editors can still change other fields: {response}"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_update_a_conversation(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let (status, conversation, _) = session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : false,
                    "is_live": true,
                    "is_invite_only" : false,
                    "slug" : "new_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;
        assert_eq!(status, StatusCode::CREATED, "Should be created");

        let id: String = serde_json::from_value(conversation.get("id").unwrap().clone()).unwrap();

        let (status, conversation, _) = session
            .update_conversation(
                &app,
                &id,
                json!({
                    "is_public":true
                }),
            )
            .await?;
        let conversation: ConversationDto = serde_json::from_value(conversation)?;

        assert_eq!(status, StatusCode::OK, "Should update resource");
        assert!(conversation.is_public, "should have updated public status");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_not_be_able_to_udpate_owner_id(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (status, conversation, _) = session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : false,
                    "is_live": true,
                    "is_invite_only" : false,
                    "slug" : "new_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;

        assert_eq!(status, StatusCode::CREATED, "Should be created");

        let id: String = serde_json::from_value(conversation.get("id").unwrap().clone()).unwrap();

        let (status, _, _) = session
            .update_conversation(
                &app,
                &id,
                json!({
                    "owner_id": session.id.unwrap(),
                }),
            )
            .await?;

        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "fail to update protected field owner id"
        );

        Ok(())
    }
    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_list_conversations(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : true,
                    "is_live": true,
                    "is_invite_only" : false,
                    "slug" : "new_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;

        let (_status, _result, _) = session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Another Test",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : true,
                    "is_live" : true,
                    "primary_locale": "en",
                    "supported_languages":["en"],
                    "is_invite_only" : false,
                    "slug" : "new_new_conversation"
                }),
            )
            .await?;

        let (status, conversations, _) = session.list_conversations(&app, 0, 10).await?;

        assert_eq!(status, StatusCode::OK, "Should be found");

        let total: i32 =
            serde_json::from_value(conversations.get("total").to_owned().unwrap().to_owned())
                .unwrap();
        assert_eq!(total, 2, "Should have the right number of entries");

        let conversations: Vec<LocalizedConversationDto> =
            serde_json::from_value(conversations.get("records").to_owned().unwrap().to_owned())
                .unwrap();

        assert_eq!(conversations[0].title, "Test conversation".to_string(),);

        assert_eq!(conversations[1].title, "Another Test".to_string());

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_search_conversations(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        for i in 0..10 {
            session
                .create_conversation(
                    &app,
                    json! ({
                        "title" : format!("{i}"),
                        "short_description" : "A test conversation",
                        "description" : "A longer description",
                        "image_url" : "http://someimage.png",
                        "tags" : ["one", "two", "three"],
                        "is_public" : true,
                        "is_live" : true,
                        "is_invite_only" : false,
                        "slug" : format!("{i}"),
                        "primary_locale" : "en",
                        "supported_languages" : ["en"]
                    }),
                )
                .await?;
        }

        session
            .create_conversation(
                &app,
                json! ({
                    "title" : "this is the target".to_string(),
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : true,
                    "is_live" : true,
                    "is_invite_only" : false,
                    "slug" : "target_slug".to_string(),
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;

        let url = format!("/conversation?keyword=target&offset={}&limit={}", 0, 10);
        let (status, conversations, _) = session.get(&app, &url).await?;

        let conversations: Vec<serde_json::Value> =
            serde_json::from_value(conversations.get("records").to_owned().unwrap().to_owned())?;

        assert_eq!(status, StatusCode::OK, "Should have ok status");

        assert_eq!(conversations.len(), 1, "should only get one back ");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_order_conversations(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        for i in 0..5 {
            session
                .create_conversation(
                    &app,
                    json! ({
                        "title" : format!("{i}"),
                        "short_description" : "A test conversation",
                        "description" : "A longer description",
                        "image_url" : "http://someimage.png",
                        "tags" : ["one", "two", "three"],
                        "is_public" : true,
                        "is_live" : true,
                        "is_invite_only" : false,
                        "slug" : format!("{i}"),
                        "primary_locale" : "en",
                        "supported_languages" : ["en"]
                    }),
                )
                .await?;
        }

        // Testing ASC
        let url = "/conversation?sort=created_at+asc&limit=20";
        let (status, conversations, _) = session.get(&app, url).await?;

        let conversations: Vec<HashMap<String, serde_json::Value>> =
            serde_json::from_value(conversations.get("records").to_owned().unwrap().to_owned())
                .unwrap();

        let titles: Vec<serde_json::Value> = conversations
            .iter()
            .map(|c| c.get("title").to_owned().unwrap().to_owned())
            .collect();

        assert_eq!(status, StatusCode::OK, "Should have ok status");

        assert_eq!(
            titles,
            vec![json!("0"), json!("1"), json!("2"), json!("3"), json!("4")],
            "should get the right records back"
        );

        // Testing DESC
        let url = "/conversation?sort=created_at+desc&limit=20";
        let (status, conversations, _) = session.get(&app, url).await?;

        let conversations: Vec<HashMap<String, serde_json::Value>> =
            serde_json::from_value(conversations.get("records").to_owned().unwrap().to_owned())
                .unwrap();

        let titles: Vec<serde_json::Value> = conversations
            .iter()
            .map(|c| c.get("title").to_owned().unwrap().to_owned())
            .collect();

        assert_eq!(status, StatusCode::OK, "Should have ok status");

        assert_eq!(
            titles,
            vec![json!("4"), json!("3"), json!("2"), json!("1"), json!("0")],
            "should get the right records back"
        );
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_correctly_page_conversations(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        for i in 0..40 {
            session
                .create_conversation(
                    &app,
                    json! ({
                        "title" : format!("{i}"),
                        "short_description" : "A test conversation",
                        "description" : "A longer description",
                        "image_url" : "http://someimage.png",
                        "tags" : ["one", "two", "three"],
                        "is_public" : true,
                        "is_live" : true,
                        "is_invite_only" : false,
                        "slug" : format!("{i}"),
                        "primary_locale" : "en",
                        "supported_languages" : ["en"]
                    }),
                )
                .await?;
        }

        let (status, conversations, _) = session.list_conversations(&app, 5, 3).await?;

        assert_eq!(status, StatusCode::OK, "Should be found");

        let total: i32 =
            serde_json::from_value(conversations.get("total").to_owned().unwrap().to_owned())
                .unwrap();
        assert_eq!(total, 40, "Should have the right total number of entries");

        let conversations: Vec<HashMap<String, serde_json::Value>> =
            serde_json::from_value(conversations.get("records").to_owned().unwrap().to_owned())
                .unwrap();

        let titles: Vec<serde_json::Value> = conversations
            .iter()
            .map(|c| c.get("title").to_owned().unwrap().to_owned())
            .collect();

        assert_eq!(
            titles,
            vec![json!("5"), json!("6"), json!("7")],
            "should get the right records back"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_get_a_created_conversation_by_id(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, convo1, _) = session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : true,
                    "is_live": true,
                    "is_invite_only" : false,
                    "slug" : "new_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;

        let (_, convo2, _) = session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Second convo",
                    "short_description" : "another convo",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "three"],
                    "is_public" : false,
                    "is_live" : true,
                    "is_invite_only" : false,
                    "slug" : "new_conversation_two",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;

        let convo1: HashMap<String, Option<serde_json::Value>> = serde_json::from_value(convo1)?;
        let convo2: HashMap<String, Option<serde_json::Value>> = serde_json::from_value(convo2)?;

        let id1: String =
            serde_json::from_value(convo1.get("id").unwrap().clone().unwrap()).unwrap();

        let id2: String =
            serde_json::from_value(convo2.get("id").unwrap().clone().unwrap()).unwrap();

        let slug: String =
            serde_json::from_value(convo2.get("slug").unwrap().clone().unwrap()).unwrap();

        let (status, value, _) = session.get_conversation(&app, &id1).await?;

        assert_eq!(status, StatusCode::OK, "Sould get it fine");

        assert_eq!(
            value.get("id"),
            Some(&json!(id1)),
            "should get back the correct conversation by id "
        );

        let (_, value, _) = session.get_conversation(&app, &slug).await?;

        assert_eq!(
            value.get("id"),
            Some(&json!(id2)),
            "should get back the correct conversation by slug"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_get_a_created_conversation_with_translations(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, convo_res, _) = session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : true,
                    "is_live": true,
                    "is_invite_only" : false,
                    "slug" : "new_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;
        let conversation: ConversationDto = serde_json::from_value(convo_res)?;

        let create_privacy_policy = json!({
            "primary_locale": "en",
            "format": "plain",
            "content": "Test privacy policy",
            "scope": { "type": "conversation", "id": conversation.id }
        });
        let create_faqs = json!({
            "primary_locale": "en",
            "format": "plain",
            "content": "Test faqs",
            "scope": { "type": "conversation", "id": conversation.id }
        });
        let (_, privacy_policy_res, _) = session
            .post(
                &app,
                "/translations",
                create_privacy_policy.to_string().into(),
            )
            .await?;
        let (_, faqs_res, _) = session
            .post(&app, "/translations", create_faqs.to_string().into())
            .await?;
        let privacy_policy: TextContentDto = serde_json::from_value(privacy_policy_res)?;
        let faqs: TextContentDto = serde_json::from_value(faqs_res)?;

        let (_, _update_res, _) = session
            .put(
                &app,
                &format!("/conversation/{}", conversation.id),
                json!({
                    "privacy_policy": privacy_policy.id,
                    "faqs": faqs.id,
                })
                .to_string()
                .into(),
            )
            .await?;

        let (status, value, _) = session
            .get(
                &app,
                &format!("/conversation/{}?withTranslations=true", conversation.id),
            )
            .await?;
        let response: ConversationResponse = serde_json::from_value(value)?;

        assert_eq!(status, StatusCode::OK, "Sould get it fine");

        match response {
            ConversationResponse::WithTranslations(conversation) => {
                assert_eq!(
                    conversation.title,
                    "Test conversation".to_string(),
                    "incorrect localized top level fields"
                );
                assert_eq!(
                    conversation
                        .translations
                        .short_description
                        .text_translations[0]
                        .content,
                    "A test conversation",
                    "incorrect translation for required field"
                );
                assert_eq!(
                    conversation
                        .translations
                        .privacy_policy
                        .unwrap()
                        .text_translations[0]
                        .content,
                    "Test privacy policy",
                    "incorrect translation for optional privacy_policy"
                );
                assert_eq!(
                    conversation.translations.faqs.unwrap().text_translations[0].content,
                    "Test faqs",
                    "incorrect translation for optional faqs"
                );
            }
            _ => panic!("Expected ConversationResponse::WithTranslations"),
        }

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_return_translations_to_conversation_editors_only(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = Arc::new(test_state().db(pool).call()?);
        let app = setup_server(state.clone()).await?;

        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;
        let (_, conversation, _) = admin.create_random_conversation(&app).await?;
        let conversation: ConversationDto = serde_json::from_value(conversation)?;

        let mut editor = UserSession::new("editor", TEST_PASSWORD, "editor@example.com");
        editor.signup(&app).await?;
        grant_role(
            &state,
            GrantRoleRequest {
                actor_id: ActorId::User(editor.id.unwrap()),
                permission_triplet: Role::ContentEditor.triplet(&conversation.id)?,
                granted_by: &admin.id.unwrap(),
                grant_reason: "Translations test setup",
            },
        )
        .await?;

        let mut translator =
            UserSession::new("translator", TEST_PASSWORD, "translator@example.com");
        translator.signup(&app).await?;
        grant_role(
            &state,
            GrantRoleRequest {
                actor_id: ActorId::User(translator.id.unwrap()),
                permission_triplet: Role::Translator.triplet(&conversation.id)?,
                granted_by: &admin.id.unwrap(),
                grant_reason: "Translations test setup",
            },
        )
        .await?;

        let mut participant =
            UserSession::new("participant", TEST_PASSWORD, "participant@example.com");
        participant.signup(&app).await?;

        let url = format!("/conversation/{}?withTranslations=true", conversation.id);

        let (status, value, _) = editor.get(&app, &url).await?;
        assert_eq!(status, StatusCode::OK);
        assert!(
            matches!(
                serde_json::from_value(value)?,
                ConversationResponse::WithTranslations(_)
            ),
            "an editor needs translation ids to save title and description"
        );

        let (status, value, _) = translator.get(&app, &url).await?;
        assert_eq!(status, StatusCode::OK);
        assert!(
            matches!(
                serde_json::from_value(value)?,
                ConversationResponse::WithTranslations(_)
            ),
            "a translator needs translation ids to save title and description"
        );

        let (status, value, _) = participant.get(&app, &url).await?;
        assert_eq!(status, StatusCode::OK);
        assert!(
            matches!(
                serde_json::from_value(value)?,
                ConversationResponse::Localized(_)
            ),
            "a participant should only get the localized conversation"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_be_able_to_get_conversation_with_media(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let filename = "test-filename.jpg";

        let mut bulk_storage_service = MockBulkStorageService::new();
        bulk_storage_service
            .expect_get_write_file_url()
            .once()
            .returning(move |_, _| {
                Box::pin(async move { Ok(format!("https://storage.com/{}", &filename)) })
            });

        let state = test_state()
            .db(pool)
            .bulk_storage_service(Arc::new(bulk_storage_service))
            .call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;
        let (_, value, _) = session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : false,
                    "is_live" : false,
                    "is_invite_only" : false,
                    "slug" : "new_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;
        let conversation: ConversationDto = serde_json::from_value(value)?;

        let body = UploadMediaDto {
            filename: filename.to_string(),
            content_type: String::from("image/jpeg"),
            name: String::from("test-name"),
            alt: String::from("test-alt"),
            size: 12_000_000,
        };

        let (_, value, _) = session
            .post(&app, "/media", Body::from(serde_json::to_string(&body)?))
            .await?;
        let upload_media: UploadMediaResponseDto = serde_json::from_value(value)?;

        session
            .update_conversation(
                &app,
                &conversation.id.to_string(),
                json!({ "image": upload_media.media.id }),
            )
            .await?;

        let (_, value, _) = session
            .get(&app, &format!("/conversation/{}", conversation.id))
            .await?;
        let conversation: LocalizedConversationDto = serde_json::from_value(value)?;

        assert!(
            conversation
                .image_url
                .contains(format!("/images/{}", filename).as_str()),
            "incorrect image_url"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_delete_conversation(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let mut bot_service = MockComhairleBotService::new();
        bot_service
            .expect_create_knowledge_base()
            .once()
            .returning(|_, _| {
                Box::pin(async move {
                    Ok((
                        StatusCode::CREATED,
                        ComhairleKnowledgeBase {
                            ..Default::default()
                        },
                    ))
                })
            });
        bot_service.expect_create_chat().once().returning(|_| {
            Box::pin(async move {
                Ok((
                    StatusCode::CREATED,
                    ComhairleChat {
                        ..Default::default()
                    },
                ))
            })
        });
        bot_service
            .expect_delete_knowledge_base()
            .once()
            .returning(|_| Box::pin(async move { Ok(StatusCode::OK) }));
        bot_service
            .expect_delete_chat()
            .once()
            .returning(|_| Box::pin(async move { Ok(StatusCode::OK) }));
        let state = test_state()
            .db(pool)
            .bot_service(Arc::new(bot_service))
            .call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;
        let (_, conversation, _) = session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : false,
                    "is_live" : false,
                    "is_invite_only" : false,
                    "slug" : "new_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;

        let id = conversation.get("id").unwrap().to_owned();
        let id: String = serde_json::from_value(id).unwrap();

        let (status, _, _) = session.delete_conversation(&app, &id).await?;

        assert_eq!(status, StatusCode::OK, "Should report ok for deletion");

        let (status, _, _) = session.get_conversation(&app, &id).await?;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "Should not be able to get conversation after deletion"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_delete_conversation_with_event_workflow(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut bot_service = MockComhairleBotService::new();
        bot_service
            .expect_create_knowledge_base()
            .once()
            .returning(|_, _| {
                Box::pin(async move {
                    Ok((
                        StatusCode::CREATED,
                        ComhairleKnowledgeBase {
                            ..Default::default()
                        },
                    ))
                })
            });
        bot_service.expect_create_chat().once().returning(|_| {
            Box::pin(async move {
                Ok((
                    StatusCode::CREATED,
                    ComhairleChat {
                        ..Default::default()
                    },
                ))
            })
        });
        bot_service
            .expect_delete_knowledge_base()
            .once()
            .returning(|_| Box::pin(async move { Ok(StatusCode::OK) }));
        bot_service
            .expect_delete_chat()
            .once()
            .returning(|_| Box::pin(async move { Ok(StatusCode::OK) }));
        let state = test_state()
            .db(pool)
            .bot_service(Arc::new(bot_service))
            .call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;
        let (_, conversation, _) = session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : false,
                    "is_live" : false,
                    "is_invite_only" : false,
                    "slug" : "event_workflow_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;
        let conversation_id = conversation.get("id").unwrap().as_str().unwrap().to_owned();

        let (_, event, _) = session.create_random_event(&app, &conversation_id).await?;
        let event_id = event.get("id").unwrap().as_str().unwrap().to_owned();
        let (status, _, _) = session
            .create_random_event_workflow(&app, &conversation_id, &event_id)
            .await?;
        assert_eq!(status, StatusCode::CREATED, "Should create event workflow");

        let (status, _, _) = session.delete_conversation(&app, &conversation_id).await?;

        assert_eq!(
            status,
            StatusCode::OK,
            "Should delete conversation with an event workflow attached"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn conversation_slugs_should_be_unique(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : false,
                    "is_live" : false,
                    "is_invite_only" : false,
                    "slug" : "new_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;

        let (status, _, _) = session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Second convo",
                    "short_description" : "another convo",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "three"],
                    "is_public" : false,
                    "is_live" : false,
                    "is_invite_only" : false,
                    "slug" : "new_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;

        assert_eq!(status, StatusCode::CONFLICT, "Slugs should be unique");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_export_conversation_demographics(pool: PgPool) -> Result<(), Box<dyn Error>> {
        use crate::models::demographics::questions;
        use crate::models::demographics::responses::{record_response, set_consent};
        use crate::models::demographics::types::QuestionVersionDto;
        use crate::models::{user_participation, user_profile};
        use crate::routes::auth::SignupRequest;

        async fn publish_default_question(
            pool: &PgPool,
            draft: serde_json::Value,
        ) -> Result<QuestionVersionDto, Box<dyn Error>> {
            let mut draft = draft;
            let tag = match questions::list_tags(pool, None).await?.into_iter().next() {
                Some(tag) => tag,
                None => questions::create_tag(pool, None, "Test category").await?,
            };
            draft["tag_ids"] = json!([tag.id]);
            let created =
                questions::create_question(pool, None, &serde_json::from_value(draft)?, "en")
                    .await?;
            let published =
                questions::publish_question(pool, None, created.question.id, "en").await?;
            Ok(published
                .latest_published
                .ok_or("publish left no version")?)
        }

        async fn answer(
            pool: &PgPool,
            user_id: Uuid,
            conversation_id: Uuid,
            version_id: Uuid,
            value: serde_json::Value,
        ) -> Result<(), Box<dyn Error>> {
            let mut conn = pool.acquire().await?;
            record_response(
                &mut conn,
                user_id,
                version_id,
                Some(conversation_id),
                &value,
            )
            .await?;
            Ok(())
        }

        let age = publish_default_question(
            &pool,
            json!({"text": "What is your age?", "question_type": "number"}),
        )
        .await?;
        let gender = publish_default_question(
            &pool,
            json!({"text": "What is your gender?", "question_type": "text"}),
        )
        .await?;
        let ethnicity = publish_default_question(
            &pool,
            json!({
                "text": "What is your ethnicity?",
                "question_type": "text",
                "special_category": true,
                "consent_text": "We only ask with your consent.",
            }),
        )
        .await?;

        let state = Arc::new(test_state().db(pool.clone()).call()?);
        let app = setup_server(state.clone()).await?;

        let mut admin_session = UserSession::new_admin();
        admin_session.signup(&app).await?;

        // Create conversation and workflow
        let (_, conversation, _) = admin_session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : true,
                    "is_live" : true,
                    "is_invite_only" : false,
                    "slug" : "test_demo_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;
        let conversation: ConversationDto = serde_json::from_value(conversation)?;

        let (_, workflow, _) = admin_session
            .create_random_workflow(&app, &conversation.id.to_string())
            .await?;
        let workflow: crate::routes::workflows::dto::WorkflowDto =
            serde_json::from_value(workflow)?;

        for question in [&age, &gender, &ethnicity] {
            let (status, _, _) = admin_session
                .create_workflow_step(
                    &app,
                    &conversation.id.to_string(),
                    &workflow.id.to_string(),
                    json!({
                        "name": "Demographic question",
                        "step_order": 1,
                        "activation_rule": "manual",
                        "description": "Demographic question",
                        "is_offline": false,
                        "required": false,
                        "tool_setup": {
                            "type": "demographicquestion",
                            "question_id": question.version.question_id,
                            "version": { "type": "latest" }
                        },
                    }),
                )
                .await?;
            assert_eq!(status, StatusCode::CREATED);
        }

        let user1 = crate::models::users::create_user(
            &SignupRequest {
                username: "demo_user1".to_string(),
                password: "password".to_string(),
                email: "user1@test.com".to_string(),
                avatar_url: None,
            },
            &pool,
        )
        .await?;

        user_profile::create(
            &pool,
            &user_profile::CreateUserProfile {
                user_id: user1.id,
                consented: true,
            },
        )
        .await?;
        answer(&pool, user1.id, conversation.id, age.version.id, json!(25)).await?;
        answer(
            &pool,
            user1.id,
            conversation.id,
            gender.version.id,
            json!("Female"),
        )
        .await?;
        set_consent(&pool, user1.id, ethnicity.version.id, true, "en").await?;
        answer(
            &pool,
            user1.id,
            conversation.id,
            ethnicity.version.id,
            json!("Asian"),
        )
        .await?;

        let user2 = crate::models::users::create_user(
            &SignupRequest {
                username: "demo_user2".to_string(),
                password: "password".to_string(),
                email: "user2@test.com".to_string(),
                avatar_url: None,
            },
            &pool,
        )
        .await?;

        user_profile::create(
            &pool,
            &user_profile::CreateUserProfile {
                user_id: user2.id,
                consented: false, // This user should not appear in export
            },
        )
        .await?;
        answer(&pool, user2.id, conversation.id, age.version.id, json!(30)).await?;
        answer(
            &pool,
            user2.id,
            conversation.id,
            gender.version.id,
            json!("Male"),
        )
        .await?;

        // Register users to workflow
        user_participation::create(&pool, &user1.id, &workflow.id).await?;
        user_participation::create(&pool, &user2.id, &workflow.id).await?;

        // Export demographics as conversation owner
        use axum::body::Body;
        use axum::http::Request;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let url = format!("/conversation/{}/demographics/export", conversation.id);
        let mut request = Request::builder().uri(&url).method("GET");

        if let Some(cookie) = &admin_session.cookie_header() {
            request = request.header("Cookie", cookie);
        }

        let request = request.body(Body::empty()).unwrap();
        let response = app.clone().oneshot(request).await?;
        let status = response.status();

        let body = response.into_body().collect().await?.to_bytes();
        assert_eq!(status, StatusCode::OK, "Should export successfully");

        let csv_string = String::from_utf8(body.to_vec())?;

        // Verify CSV contains expected headers
        assert!(
            csv_string.contains("User ID"),
            "CSV should have User ID header"
        );
        assert!(
            csv_string.contains("What is your ethnicity?"),
            "CSV should have Ethnicity question header"
        );
        assert!(
            csv_string.contains("What is your age?"),
            "CSV should have Age question header"
        );
        assert!(
            csv_string.contains("What is your gender?"),
            "CSV should have Gender question header"
        );

        // Verify only consented user appears
        assert!(
            csv_string.contains(&user1.id.to_string()),
            "Should include consented user"
        );
        assert!(
            csv_string.contains("Asian"),
            "Should include user1's ethnicity"
        );
        assert!(
            !csv_string.contains(&user2.id.to_string()),
            "Should not include non-consented user"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_deny_demographics_export_to_non_owner(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut owner_session = UserSession::new_admin();
        owner_session.signup(&app).await?;

        let mut non_owner_session = UserSession::new_admin();
        non_owner_session.signup(&app).await?;

        // Create conversation as owner
        let (_, conversation, _) = owner_session
            .create_conversation(
                &app,
                json! ({
                    "title" : "Test conversation",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one", "two", "three"],
                    "is_public" : true,
                    "is_live" : true,
                    "is_invite_only" : false,
                    "slug" : "auth_test_conversation",
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;
        let conversation: ConversationDto = serde_json::from_value(conversation)?;

        // Try to export as non-owner
        let url = format!("/conversation/{}/demographics/export", conversation.id);
        let (status, _, _) = non_owner_session.get(&app, &url).await?;

        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "Non-owner should not be able to export demographics"
        );

        Ok(())
    }

    /// Returns a fresh mock mailer that records every email passed to
    /// `send_conversation_broadcast_email` into the given shared `Vec`,
    /// and is tolerant of unrelated mail calls triggered by signup, etc.
    fn recording_mailer(
        sent: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) -> crate::mailer::MockComhairleMailer {
        use crate::mailer::MockComhairleMailer;
        let mut mailer = MockComhairleMailer::new();
        mailer.expect_send_welcome_email().returning(|_, _| Ok(()));
        mailer
            .expect_send_verification_email()
            .returning(|_, _, _| Ok(()));
        mailer.expect_send_email().returning(|_, _, _, _, _| Ok(()));
        mailer
            .expect_send_otp_email()
            .returning(|_, _, _, _| Ok(()));
        mailer
            .expect_send_password_reset_email()
            .returning(|_, _, _| Ok(()));
        mailer
            .expect_send_event_registration_email()
            .returning(|_, _, _, _, _, _| Box::pin(async move { Ok(()) }));
        mailer
            .expect_send_event_confirmation_email()
            .returning(|_, _, _, _, _| Box::pin(async move { Ok(()) }));
        mailer
            .expect_send_event_reminder()
            .returning(|_, _, _, _, _, _| Box::pin(async move { Ok(()) }));
        mailer.expect_send_conversation_broadcast_email().returning(
            move |email, _subject, _html| {
                sent.lock().unwrap().push(email.to_string());
                Ok(())
            },
        );
        mailer
    }

    /// Helper: create the conversation and return its id.
    async fn make_conversation(
        session: &mut UserSession,
        app: &crate::App,
        slug: &str,
    ) -> Result<uuid::Uuid, Box<dyn Error>> {
        let (_, conversation, _) = session
            .create_conversation(
                app,
                json!({
                    "title" : "Broadcast test",
                    "short_description" : "A test conversation",
                    "description" : "A longer description",
                    "image_url" : "http://someimage.png",
                    "tags" : ["one"],
                    "is_public" : true,
                    "is_live" : true,
                    "is_invite_only" : false,
                    "slug" : slug,
                    "primary_locale" : "en",
                    "supported_languages" : ["en"]
                }),
            )
            .await?;
        let conversation: ConversationDto = serde_json::from_value(conversation)?;
        Ok(conversation.id)
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn broadcast_email_only_sent_to_opted_in_authenticated_users(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use std::sync::{Arc, Mutex};

        use crate::models::user_conversation_preferences::{
            self, CreateUserConversationPreferences,
        };
        use crate::models::users::create_user;
        use crate::routes::auth::SignupRequest;

        let sent: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let mailer = recording_mailer(sent.clone());

        let state = test_state()
            .db(pool.clone())
            .mailer(Arc::new(mailer))
            .call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;

        let conversation_id = make_conversation(&mut admin, &app, "opt_in_authed").await?;

        // user1: opted in
        let user1 = create_user(
            &SignupRequest {
                username: "opt_in_user".into(),
                password: "password".into(),
                email: "user1@test.com".into(),
                avatar_url: None,
            },
            &pool,
        )
        .await?;
        user_conversation_preferences::create(
            &pool,
            &CreateUserConversationPreferences {
                user_id: user1.id,
                conversation_id,
                receive_updates_by_notification: Some(false),
                receive_updates_by_email: Some(true),
                receive_similar_conversation_updates_by_email: Some(false),
                receive_similar_conversation_updates_by_notification: Some(false),
            },
        )
        .await?;

        // user2: explicitly opted out (preferences row exists, flag false)
        let user2 = create_user(
            &SignupRequest {
                username: "opt_out_user".into(),
                password: "password".into(),
                email: "user2@test.com".into(),
                avatar_url: None,
            },
            &pool,
        )
        .await?;
        user_conversation_preferences::create(
            &pool,
            &CreateUserConversationPreferences {
                user_id: user2.id,
                conversation_id,
                receive_updates_by_notification: Some(true),
                receive_updates_by_email: Some(false),
                receive_similar_conversation_updates_by_email: Some(false),
                receive_similar_conversation_updates_by_notification: Some(false),
            },
        )
        .await?;

        // user3: no preferences row at all (default = not opted in)
        let _user3 = create_user(
            &SignupRequest {
                username: "no_prefs_user".into(),
                password: "password".into(),
                email: "user3@test.com".into(),
                avatar_url: None,
            },
            &pool,
        )
        .await?;

        let (status, body, _) = admin
            .post(
                &app,
                &format!("/conversation/{conversation_id}/notifications"),
                json!({
                    "title": "Hello",
                    "content": "{}",
                    "delivery_method": "email",
                    "html_content": "<p>Hi</p>",
                })
                .to_string()
                .into(),
            )
            .await?;

        assert_eq!(
            status,
            StatusCode::CREATED,
            "broadcast send should succeed, got body: {body:#?}"
        );

        let recorded = sent.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec!["user1@test.com".to_string()],
            "broadcast must reach only the opted-in authenticated user"
        );

        let notified = body.get("participantsNotified").and_then(|v| v.as_i64());
        assert_eq!(notified, Some(1), "participantsNotified should be 1");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn broadcast_email_respects_anonymous_opt_in_flag(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use std::sync::{Arc, Mutex};

        use crate::models::conversation_email_notification_recipients::{
            self as anon_model, CreateConversationEmailNotificationRecipients,
        };

        let sent: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let mailer = recording_mailer(sent.clone());

        let state = test_state()
            .db(pool.clone())
            .mailer(Arc::new(mailer))
            .call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;

        let conversation_id = make_conversation(&mut admin, &app, "opt_in_anon").await?;

        // Anonymous opt-in
        anon_model::create(
            &pool,
            &CreateConversationEmailNotificationRecipients {
                conversation_id,
                email: "anon_in@test.com".into(),
                receive_updates_by_email: true,
                receive_similar_conversation_updates_by_email: false,
            },
        )
        .await?;

        // Anonymous opt-out (e.g. registered only for similar-conversation updates)
        anon_model::create(
            &pool,
            &CreateConversationEmailNotificationRecipients {
                conversation_id,
                email: "anon_out@test.com".into(),
                receive_updates_by_email: false,
                receive_similar_conversation_updates_by_email: true,
            },
        )
        .await?;

        let (status, _, _) = admin
            .post(
                &app,
                &format!("/conversation/{conversation_id}/notifications"),
                json!({
                    "title": "Hello",
                    "content": "{}",
                    "delivery_method": "email",
                    "html_content": "<p>Hi</p>",
                })
                .to_string()
                .into(),
            )
            .await?;
        assert_eq!(status, StatusCode::CREATED);

        let recorded = sent.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec!["anon_in@test.com".to_string()],
            "broadcast must reach only the opted-in anonymous registrant"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn broadcast_email_returns_zero_when_nobody_is_opted_in(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use std::sync::{Arc, Mutex};

        let sent: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let mailer = recording_mailer(sent.clone());

        let state = test_state()
            .db(pool.clone())
            .mailer(Arc::new(mailer))
            .call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;

        let conversation_id = make_conversation(&mut admin, &app, "opt_in_empty").await?;

        let (status, body, _) = admin
            .post(
                &app,
                &format!("/conversation/{conversation_id}/notifications"),
                json!({
                    "title": "Hello",
                    "content": "{}",
                    "delivery_method": "email",
                    "html_content": "<p>Hi</p>",
                })
                .to_string()
                .into(),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body.get("participantsNotified").and_then(|v| v.as_i64()),
            Some(0)
        );
        assert!(
            sent.lock().unwrap().is_empty(),
            "no mail should be sent when nobody is opted in"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn recipients_endpoint_lists_only_opted_in_emails(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use std::sync::{Arc, Mutex};

        use crate::models::conversation_email_notification_recipients::{
            self as anon_model, CreateConversationEmailNotificationRecipients,
        };
        use crate::models::user_conversation_preferences::{
            self, CreateUserConversationPreferences,
        };
        use crate::models::users::create_user;
        use crate::routes::auth::SignupRequest;

        let sent: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let mailer = recording_mailer(sent);

        let state = test_state()
            .db(pool.clone())
            .mailer(Arc::new(mailer))
            .call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;

        let conversation_id = make_conversation(&mut admin, &app, "recipients_preview").await?;

        // Authenticated opt-in
        let user_in = create_user(
            &SignupRequest {
                username: "in_user".into(),
                password: "password".into(),
                email: "authed_in@test.com".into(),
                avatar_url: None,
            },
            &pool,
        )
        .await?;
        user_conversation_preferences::create(
            &pool,
            &CreateUserConversationPreferences {
                user_id: user_in.id,
                conversation_id,
                receive_updates_by_notification: Some(false),
                receive_updates_by_email: Some(true),
                receive_similar_conversation_updates_by_email: Some(false),
                receive_similar_conversation_updates_by_notification: Some(false),
            },
        )
        .await?;

        // Authenticated opt-out
        let user_out = create_user(
            &SignupRequest {
                username: "out_user".into(),
                password: "password".into(),
                email: "authed_out@test.com".into(),
                avatar_url: None,
            },
            &pool,
        )
        .await?;
        user_conversation_preferences::create(
            &pool,
            &CreateUserConversationPreferences {
                user_id: user_out.id,
                conversation_id,
                receive_updates_by_notification: Some(false),
                receive_updates_by_email: Some(false),
                receive_similar_conversation_updates_by_email: Some(false),
                receive_similar_conversation_updates_by_notification: Some(false),
            },
        )
        .await?;

        // Anonymous opt-in + opt-out
        anon_model::create(
            &pool,
            &CreateConversationEmailNotificationRecipients {
                conversation_id,
                email: "anon_in@test.com".into(),
                receive_updates_by_email: true,
                receive_similar_conversation_updates_by_email: false,
            },
        )
        .await?;
        anon_model::create(
            &pool,
            &CreateConversationEmailNotificationRecipients {
                conversation_id,
                email: "anon_out@test.com".into(),
                receive_updates_by_email: false,
                receive_similar_conversation_updates_by_email: true,
            },
        )
        .await?;

        let url = format!("/conversation/{conversation_id}/notifications/recipients");
        let (status, body, _) = admin.get(&app, &url).await?;
        assert_eq!(status, StatusCode::OK);

        let mut emails: Vec<String> = body
            .get("emailRecipients")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        emails.sort();

        assert_eq!(
            emails,
            vec![
                "anon_in@test.com".to_string(),
                "authed_in@test.com".to_string()
            ],
            "recipients endpoint must list only opted-in emails (auth + anon)"
        );
        assert_eq!(
            body.get("emailRecipientCount").and_then(|v| v.as_i64()),
            Some(2)
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn recipients_endpoint_denies_non_owner(pool: sqlx::PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut owner = UserSession::new_admin();
        owner.signup(&app).await?;
        let mut intruder = UserSession::new("intruder", "password", "intruder@test.com");
        intruder.signup(&app).await?;

        let conversation_id = make_conversation(&mut owner, &app, "recipients_auth").await?;

        let url = format!("/conversation/{conversation_id}/notifications/recipients");
        let (status, _, _) = intruder.get(&app, &url).await?;

        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "non-owner must not see recipient preview"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_allow_permitted_user_to_update_conversation(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut owner_session = UserSession::new_admin();
        owner_session.signup(&app).await?;

        let editor_email = "test@crown-shy.com";
        let editor_password = "Password_123(*&)";

        let mut editor_session = UserSession::new("editor", editor_password, editor_email);
        editor_session.signup(&app).await?;
        let (_, editor, _) = editor_session.current_user(&app).await?;

        let (_, value, _) = owner_session
            .create_random_unlaunched_conversation(&app)
            .await?;
        let conversation: ConversationDto = serde_json::from_value(value)?;

        // Grant editor user `content_editor` permission
        let grant_body = GrantPermissionBody {
            user_id: Some(editor.id),
            organization_id: None,
            user_email: None,
            role_name: Role::ContentEditor.as_ref().into(),
            grant_reason: "Testing".into(),
        };

        let body = Body::from(serde_json::to_string(&grant_body)?);

        owner_session
            .post(
                &app,
                &format!(
                    "/permissions/{}/{}",
                    CONVERSATION_RESOURCE_TYPE, conversation.id
                ),
                body,
            )
            .await?;

        // Update by editor
        let editor_update = PartialConversation {
            is_public: Some(true),
            ..Default::default()
        };
        let body = Body::from(serde_json::to_string(&editor_update)?);
        let (_, editor_response, _) = editor_session
            .put(&app, &format!("/conversation/{}", conversation.id), body)
            .await?;
        let editor_updated_conversation: ConversationDto = serde_json::from_value(editor_response)?;

        assert!(
            editor_updated_conversation.is_public,
            "is_public incorrect after editor update"
        );

        // Update by owner
        let owner_update = PartialConversation {
            is_public: Some(false),
            ..Default::default()
        };
        let body = Body::from(serde_json::to_string(&owner_update)?);
        let (_, owner_response, _) = owner_session
            .put(&app, &format!("/conversation/{}", conversation.id), body)
            .await?;
        let owner_updated_conversation: ConversationDto = serde_json::from_value(owner_response)?;

        assert!(
            !owner_updated_conversation.is_public,
            "is_public incorrect after owner update"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_allow_non_permitted_super_admin_users_to_update_conversation(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = Arc::new(test_state().db(pool).call()?);
        let app = setup_server(Arc::clone(&state)).await?;

        let mut owner_session = UserSession::new_admin();
        owner_session.signup(&app).await?;

        let other_user_email = "test@crown-shy.com";
        let other_user_password = "Password_123(*&)";

        let mut other_user_session =
            UserSession::new("editor", other_user_password, other_user_email);
        other_user_session.signup(&app).await?;

        // Grant other user super admin role
        grant_role(
            &state,
            GrantRoleRequest {
                actor_id: ActorId::User(other_user_session.id.unwrap()),
                permission_triplet: system::Role::SuperAdmin.system_triplet()?,
                granted_by: &owner_session.id.unwrap(),
                grant_reason: "Testing",
            },
        )
        .await?;

        let (_, value, _) = owner_session
            .create_random_unlaunched_conversation(&app)
            .await?;
        let conversation: ConversationDto = serde_json::from_value(value)?;

        // Update by other super admin user. Super admins are globally authorized.
        let other_user_update = PartialConversation {
            is_public: Some(true),
            ..Default::default()
        };
        let body = Body::from(serde_json::to_string(&other_user_update)?);
        let (_, other_user_response, _) = other_user_session
            .put(&app, &format!("/conversation/{}", conversation.id), body)
            .await?;
        let other_user_updated_conversation: ConversationDto =
            serde_json::from_value(other_user_response)?;
        assert!(
            other_user_updated_conversation.is_public,
            "is_public incorrect after other admin update"
        );

        // Update by owner
        let owner_update = PartialConversation {
            is_public: Some(true),
            ..Default::default()
        };
        let body = Body::from(serde_json::to_string(&owner_update)?);
        let (_, owner_response, _) = owner_session
            .put(&app, &format!("/conversation/{}", conversation.id), body)
            .await?;
        let owner_updated_conversation: ConversationDto = serde_json::from_value(owner_response)?;

        assert!(
            owner_updated_conversation.is_public,
            "is_public incorrect after owner update"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_allow_content_editor_to_read_draft_conversation(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut owner_session = UserSession::new_admin();
        owner_session.signup(&app).await?;

        let mut editor_session = UserSession::new(
            "content_editor_user",
            "Password_123(*&)",
            "content_editor@example.com",
        );
        editor_session.signup(&app).await?;
        let (_, editor, _) = editor_session.current_user(&app).await?;

        let (_, value, _) = owner_session
            .create_random_unlaunched_conversation(&app)
            .await?;
        let conversation: ConversationDto = serde_json::from_value(value)?;

        // Non-owner without role should be denied draft access.
        let (status, _, _) = editor_session
            .get_conversation(&app, &conversation.id.to_string())
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Grant read permission via content editor role.
        let grant_body = GrantPermissionBody {
            user_id: Some(editor.id),
            organization_id: None,
            user_email: None,
            role_name: Role::ContentEditor.as_ref().into(),
            grant_reason: "Testing draft read permission".into(),
        };
        let body = Body::from(serde_json::to_string(&grant_body)?);

        let (status, _, _) = owner_session
            .post(
                &app,
                &format!(
                    "/permissions/{}/{}",
                    CONVERSATION_RESOURCE_TYPE, conversation.id
                ),
                body,
            )
            .await?;
        assert_eq!(status, StatusCode::CREATED);

        // Non-owner with content_editor should now be allowed to read draft.
        let (status, value, _) = editor_session
            .get_conversation(&app, &conversation.id.to_string())
            .await?;
        assert_eq!(status, StatusCode::OK);

        let response_id = value
            .get("id")
            .cloned()
            .ok_or("missing conversation response payload")?;
        let id: uuid::Uuid = serde_json::from_value(response_id)?;
        assert_eq!(id, conversation.id);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_allow_org_cohost_to_read_draft_conversation(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut owner_session = UserSession::new_admin();
        owner_session.signup(&app).await?;

        let mut org_member_session = UserSession::new(
            "org_member_user",
            "Password_123(*&)",
            "org_member@example.com",
        );
        org_member_session.signup(&app).await?;

        let (_, org_response, _) = owner_session.create_random_organization(&app).await?;
        let organization: crate::routes::organizations::dto::OrganizationDto =
            serde_json::from_value(org_response)?;

        let (_, member_user, _) = org_member_session.current_user(&app).await?;

        let (_, _, _) = org_member_session
            .put(
                &app,
                "/user/details",
                serde_json::to_string(&json!({ "organization_id": organization.id }))?.into(),
            )
            .await?;

        let (_, value, _) = owner_session
            .create_random_unlaunched_conversation(&app)
            .await?;
        let conversation: ConversationDto = serde_json::from_value(value)?;

        let (status, _, _) = org_member_session
            .get_conversation(&app, &conversation.id.to_string())
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let grant_body = GrantPermissionBody {
            user_id: None,
            organization_id: Some(organization.id),
            user_email: None,
            role_name: Role::Observer.as_ref().into(),
            grant_reason: "Testing org co-host draft read permission".into(),
        };

        let (status, _, _) = owner_session
            .post(
                &app,
                &format!(
                    "/permissions/{}/{}",
                    CONVERSATION_RESOURCE_TYPE, conversation.id
                ),
                Body::from(serde_json::to_string(&grant_body)?),
            )
            .await?;
        assert_eq!(status, StatusCode::CREATED);

        let (status, value, _) = org_member_session
            .get_conversation(&app, &conversation.id.to_string())
            .await?;
        assert_eq!(status, StatusCode::OK);

        let response_id = value
            .get("id")
            .cloned()
            .ok_or("missing conversation response payload")?;
        let id: uuid::Uuid = serde_json::from_value(response_id)?;
        assert_eq!(id, conversation.id);

        // Keep this variable used to avoid accidental changes to the test setup where user lookup fails.
        assert_eq!(member_user.email.as_deref(), Some("org_member@example.com"));

        Ok(())
    }

    async fn register_and_mark_step_done(
        session: &mut UserSession,
        app: &crate::App,
        conversation_id: &str,
        workflow_id: &str,
        step: &serde_json::Value,
    ) -> Result<(), Box<dyn Error>> {
        let step_id = step["id"].as_str().unwrap();
        let workflow_url = format!("/conversation/{conversation_id}/workflow/{workflow_id}");
        session
            .post(app, &format!("{workflow_url}/register"), Body::empty())
            .await?;
        session
            .put(
                app,
                &format!("{workflow_url}/progress/{step_id}"),
                serde_json::json!({ "status": "done" }).to_string().into(),
            )
            .await?;
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn participation_count_only_counts_people_with_a_done_step(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;
        let (_, conversation, _) = admin.create_random_conversation(&app).await?;
        let conversation_id = conversation["id"].as_str().unwrap().to_string();
        let (_, workflow, _) = admin.create_random_workflow(&app, &conversation_id).await?;
        let workflow_id = workflow["id"].as_str().unwrap().to_string();
        let steps = admin
            .create_random_workflow_steps(&app, &conversation_id, &workflow_id, 2)
            .await?;
        let count_url = format!("/conversation/{conversation_id}/participation-count");

        let mut registered_only = UserSession::new_guest();
        registered_only.signup_guest(&app).await?;
        registered_only
            .post(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/register"),
                Body::empty(),
            )
            .await?;

        let (status, value, _) = registered_only.get(&app, &count_url).await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["participantCount"], 0);

        let mut done_both = UserSession::new_guest();
        done_both.signup_guest(&app).await?;
        for step in &steps {
            register_and_mark_step_done(&mut done_both, &app, &conversation_id, &workflow_id, step)
                .await?;
        }

        let (status, value, _) = done_both.get(&app, &count_url).await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["participantCount"], 1);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn participation_count_spans_every_workflow_in_the_conversation(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;
        let (_, conversation, _) = admin.create_random_conversation(&app).await?;
        let conversation_id = conversation["id"].as_str().unwrap().to_string();
        let mut first_steps = vec![];
        for _ in 0..2 {
            let (_, workflow, _) = admin.create_random_workflow(&app, &conversation_id).await?;
            let workflow_id = workflow["id"].as_str().unwrap().to_string();
            let steps = admin
                .create_random_workflow_steps(&app, &conversation_id, &workflow_id, 1)
                .await?;
            first_steps.push((workflow_id, steps[0].clone()));
        }

        let mut in_both = UserSession::new_guest();
        in_both.signup_guest(&app).await?;
        for (workflow_id, step) in &first_steps {
            register_and_mark_step_done(&mut in_both, &app, &conversation_id, workflow_id, step)
                .await?;
        }

        let mut in_second_only = UserSession::new_guest();
        in_second_only.signup_guest(&app).await?;
        let (second_workflow_id, second_step) = &first_steps[1];
        register_and_mark_step_done(
            &mut in_second_only,
            &app,
            &conversation_id,
            second_workflow_id,
            second_step,
        )
        .await?;

        let (status, value, _) = in_second_only
            .get(
                &app,
                &format!("/conversation/{conversation_id}/participation-count"),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["participantCount"], 2);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn participation_count_is_hidden_until_the_conversation_is_live(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;
        let (_, conversation, _) = admin.create_random_unlaunched_conversation(&app).await?;
        let count_url = format!(
            "/conversation/{}/participation-count",
            conversation["id"].as_str().unwrap()
        );

        let mut guest = UserSession::new_guest();
        guest.signup_guest(&app).await?;
        let (status, _, _) = guest.get(&app, &count_url).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _, _) = admin.get(&app, &count_url).await?;
        assert_eq!(status, StatusCode::OK);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn participant_can_register_email_for_updates(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;
        let (_, conversation, _) = admin.create_random_conversation(&app).await?;
        let conversation_id = conversation["id"].as_str().unwrap().to_string();
        let (_, workflow, _) = admin.create_random_workflow(&app, &conversation_id).await?;
        let workflow_id = workflow["id"].as_str().unwrap().to_string();

        let mut guest = UserSession::new_guest();
        guest.signup_guest(&app).await?;
        guest
            .post(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/register"),
                Body::empty(),
            )
            .await?;

        let (status, _, _) = guest
            .post(
                &app,
                &format!("/conversation/{conversation_id}/email-updates"),
                json!({
                    "email": "guest@example.com",
                    "receive_updates_by_email": true,
                    "receive_similar_conversation_updates_by_email": false
                })
                .to_string()
                .into(),
            )
            .await?;

        assert_eq!(status, StatusCode::CREATED);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn non_participant_cannot_register_email_for_updates(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;
        let (_, conversation, _) = admin.create_random_conversation(&app).await?;
        let conversation_id = conversation["id"].as_str().unwrap().to_string();

        let mut outsider = UserSession::new_guest();
        outsider.signup_guest(&app).await?;

        let (status, _, _) = outsider
            .post(
                &app,
                &format!("/conversation/{conversation_id}/email-updates"),
                json!({
                    "email": "outsider@example.com",
                    "receive_updates_by_email": true,
                    "receive_similar_conversation_updates_by_email": false
                })
                .to_string()
                .into(),
            )
            .await?;

        assert_eq!(status, StatusCode::FORBIDDEN);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn owning_organization_members_read_and_administrators_edit_until_the_owner_changes(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use crate::models::model_test_helpers::get_random_user_id;

        let state = test_state().db(pool.clone()).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut owner = UserSession::new_admin();
        owner.signup(&app).await?;
        let organization_id =
            crate::models::model_test_helpers::get_random_organization_id(&app, &mut owner).await?;
        let other_organization_id =
            crate::models::model_test_helpers::get_random_organization_id(&app, &mut owner).await?;

        let mut member = UserSession::new_guest();
        let member_id = get_random_user_id(&app, &mut member).await?;
        let mut administrator = UserSession::new_guest();
        let administrator_id = get_random_user_id(&app, &mut administrator).await?;
        for (group, user_id) in [("members", member_id), ("admins", administrator_id)] {
            let (status, _, _) = owner
                .put(
                    &app,
                    &format!("/organizations/{organization_id}/groups/{group}/members/{user_id}"),
                    Body::empty(),
                )
                .await?;
            assert_eq!(status, StatusCode::OK);
        }

        let (_, value, _) = owner.create_random_unlaunched_conversation(&app).await?;
        let conversation: ConversationDto = serde_json::from_value(value)?;
        let id = conversation.id.to_string();
        let rename = json!({ "tags": ["owned"] });

        let (status, _, _) = member.get_conversation(&app, &id).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _, _) = owner
            .update_conversation(&app, &id, json!({ "organization_id": organization_id }))
            .await?;
        assert_eq!(status, StatusCode::OK);

        let (status, _, _) = member.get_conversation(&app, &id).await?;
        assert_eq!(status, StatusCode::OK, "members can read");
        let (status, _, _) = member
            .update_conversation(&app, &id, rename.clone())
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN, "members cannot edit");
        let (status, _, _) = administrator.get_conversation(&app, &id).await?;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = administrator
            .update_conversation(&app, &id, rename.clone())
            .await?;
        assert_eq!(status, StatusCode::OK, "administrators can edit");

        let (_, response, _) = owner
            .get(&app, &format!("/conversation/{id}/cohosts"))
            .await?;
        let cohosts: Vec<OrganizationWithPermissionDto> = serde_json::from_value(response)?;
        assert!(
            cohosts.is_empty(),
            "the owning organization is not a co-host"
        );

        let (status, _, _) = owner
            .update_conversation(
                &app,
                &id,
                json!({ "organization_id": other_organization_id }),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = member.get_conversation(&app, &id).await?;
        assert_eq!(status, StatusCode::FORBIDDEN, "revoked on owner change");
        let (status, _, _) = administrator.get_conversation(&app, &id).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        sqlx::query("UPDATE conversation SET organization_id = NULL WHERE id = $1")
            .bind(conversation.id)
            .execute(&pool)
            .await?;
        let remaining: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM conversation_group_permissions WHERE resource_id = $1 AND grant_reason = 'Owning organization'",
        )
        .bind(conversation.id)
        .fetch_one(&pool)
        .await?;
        assert_eq!(remaining, 0, "revoked when the owner is cleared");

        Ok(())
    }
}
