use std::sync::Arc;

use aide::OperationIo;
use aide::axum::ApiRouter;
use aide::axum::routing::{delete_with, get_with, patch_with, post_with, put_with};
use axum::extract::{FromRequestParts, Json, Path, Query, State};
use axum::http::StatusCode;
use schemars::JsonSchema;
use tracing::instrument;
use uuid::Uuid;

use crate::ComhairleState;
use crate::error::ComhairleError;
use crate::models::organization::{
    self, CreateOrganization, OrganizationFilterOptions, OrganizationOrderOptions,
    PartialOrganization,
};
use crate::models::pagination::{PageOptions, PaginatedResults};
use crate::models::permissions::organization::Action;
use crate::models::permissions::{PermissionResource, SystemResource, system};
use crate::models::user_group::{self, OrganizationGroup};
use crate::models::{translations, users};
use crate::routes::auth::{
    EmailLinkClaims, RequiredAdminUser, RequiredUser, generate_jwt, is_user_admin,
    is_user_super_admin,
};
use crate::routes::organizations::dto::{LocalizedOrganizationDto, OrganizationDto};
use crate::routes::translations::LocaleExtractor;

pub mod dto;

#[derive(Debug, serde::Deserialize)]
struct OrganizationPath {
    organization_id: Uuid,
}

#[derive(Debug, OperationIo)]
struct OrganizationResource {
    resource_id: Uuid,
}

impl FromRequestParts<Arc<ComhairleState>> for OrganizationResource {
    type Rejection = ComhairleError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &Arc<ComhairleState>,
    ) -> Result<Self, Self::Rejection> {
        let Path(OrganizationPath { organization_id }) =
            Path::<OrganizationPath>::from_request_parts(parts, state)
                .await
                .map_err(|_| {
                    ComhairleError::ResourceNotFound(
                        "Path must contain an organization_id".to_string(),
                    )
                })?;

        Ok(Self {
            resource_id: organization_id,
        })
    }
}

impl PermissionResource for OrganizationResource {
    type Action = Action;

    fn resource_id(&self) -> Uuid {
        self.resource_id
    }

    async fn can_perform_action(
        &self,
        state: &Arc<ComhairleState>,
        action: Self::Action,
        user_id: &Uuid,
    ) -> Result<bool, ComhairleError> {
        crate::models::permissions::can_perform_action(
            state,
            &self.resource_id,
            action,
            user_id,
            None,
        )
        .await
    }
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
struct OrganizationMemberPath {
    organization_id: Uuid,
    user_id: Uuid,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
struct OrganizationGroupMemberPath {
    organization_id: Uuid,
    group: OrganizationGroup,
    user_id: Uuid,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
struct UpsertOrganizationUserBody {
    email: String,
    group: Option<OrganizationGroup>,
    allow_create_user: Option<bool>,
}

#[derive(Debug, serde::Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OrganizationTeamUserDto {
    id: Uuid,
    username: Option<String>,
    email: Option<String>,
    groups: Vec<OrganizationGroup>,
}

#[derive(Debug, serde::Deserialize, JsonSchema)]
struct UpdateOrganizationBody {
    name: Option<String>,
    description: Option<String>,
    mission: Option<String>,
    org_type: Option<organization::OrganizationType>,
    contact_email: Option<Option<String>>,
    external_url: Option<Option<String>>,
    regions: Option<Vec<Uuid>>,
    metadata: Option<serde_json::Value>,
}

#[derive(Debug, serde::Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct UpsertOrganizationUserResponseDto {
    user: OrganizationTeamUserDto,
    created_account: bool,
    emailed: bool,
}

#[derive(Debug, serde::Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OrganizationTeamResponseDto {
    members: Vec<OrganizationTeamUserDto>,
}

async fn resolve_or_create_user_by_email(
    state: &Arc<ComhairleState>,
    email: &str,
    allow_create_user: bool,
) -> Result<(users::User, bool, bool), ComhairleError> {
    let trimmed = email.trim().to_lowercase();
    if trimmed.is_empty() {
        return Err(ComhairleError::BadRequest(
            "Email cannot be empty".to_string(),
        ));
    }

    match users::get_user_by_email(&trimmed, &state.db).await {
        Ok(user) => Ok((user, false, false)),
        Err(ComhairleError::NoUserFoundForEmail(_)) => {
            if !allow_create_user {
                return Err(ComhairleError::NoUserFoundForEmail(trimmed));
            }

            let user = users::create_organization_admin_user(state, &trimmed).await?;

            Ok((user, true, false))
        }
        Err(error) => Err(error),
    }
}

#[instrument(err(Debug), skip(state))]
async fn list(
    State(state): State<Arc<ComhairleState>>,
    Query(order_options): Query<OrganizationOrderOptions>,
    Query(filter_options): Query<OrganizationFilterOptions>,
    Query(page_options): Query<PageOptions>,
    LocaleExtractor(locale): LocaleExtractor,
    RequiredUser(user): RequiredUser,
) -> Result<(StatusCode, Json<PaginatedResults<LocalizedOrganizationDto>>), ComhairleError> {
    if !is_user_admin(&state, &user).await && !is_user_super_admin(&state, &user).await {
        return Err(ComhairleError::UserNotAuthorized);
    }
    let organizations = organization::list(
        &state.db,
        page_options,
        filter_options,
        order_options,
        &locale,
    )
    .await?
    .into();

    Ok((StatusCode::OK, Json(organizations)))
}

#[instrument(err(Debug), skip(state))]
async fn get(
    State(state): State<Arc<ComhairleState>>,
    Path(organization_id): Path<Uuid>,
    RequiredUser(_user): RequiredUser,
    LocaleExtractor(locale): LocaleExtractor,
) -> Result<(StatusCode, Json<LocalizedOrganizationDto>), ComhairleError> {
    let organization = organization::get_localized_by_id(&state.db, &organization_id, &locale)
        .await?
        .into();

    Ok((StatusCode::OK, Json(organization)))
}

#[instrument(err(Debug), skip(state))]
async fn get_team(
    State(state): State<Arc<ComhairleState>>,
    Path(organization_id): Path<Uuid>,
) -> Result<(StatusCode, Json<OrganizationTeamResponseDto>), ComhairleError> {
    let members = user_group::organization_team(&state.db, organization_id)
        .await?
        .into_iter()
        .map(|member| OrganizationTeamUserDto {
            id: member.id,
            username: member.username,
            email: member.email,
            groups: [
                (member.is_member, OrganizationGroup::Members),
                (member.is_admin, OrganizationGroup::Admins),
            ]
            .into_iter()
            .filter_map(|(belongs, group)| belongs.then_some(group))
            .collect(),
        })
        .collect();

    Ok((
        StatusCode::OK,
        Json(OrganizationTeamResponseDto { members }),
    ))
}

#[instrument(err(Debug), skip(state))]
async fn add_member(
    State(state): State<Arc<ComhairleState>>,
    Path(organization_id): Path<Uuid>,
    RequiredUser(user): RequiredUser,
    Json(payload): Json<UpsertOrganizationUserBody>,
) -> Result<(StatusCode, Json<UpsertOrganizationUserResponseDto>), ComhairleError> {
    let allow_create_user = payload.allow_create_user.unwrap_or(false);
    let (resolved_user, created_account, mut emailed) =
        resolve_or_create_user_by_email(&state, &payload.email, allow_create_user).await?;
    let group = payload.group.unwrap_or(OrganizationGroup::Members);

    let updated_user = resolved_user;
    let newly_added = user_group::add_organization_member(
        &state,
        organization_id,
        group,
        updated_user.id,
        user.id,
    )
    .await?;

    if created_account {
        let token = generate_jwt()
            .user(&updated_user)
            .secret(&state.config.jwt_secret)
            .custom_claims(EmailLinkClaims {
                email: updated_user.email.clone(),
            })
            .duration(chrono::Duration::hours(24))
            .call()?;
        let reset_link = format!(
            "{}/auth/password-reset/update?token={}",
            state.config.domain, token
        );
        emailed = state
            .mailer
            .send_user_account_created_email(
                &updated_user.email,
                &updated_user.username,
                reset_link,
            )
            .is_ok();
    }

    if newly_added {
        let set_password_link = if created_account {
            let token = generate_jwt()
                .user(&updated_user)
                .secret(&state.config.jwt_secret)
                .custom_claims(EmailLinkClaims {
                    email: updated_user.email.clone(),
                })
                .duration(chrono::Duration::hours(24))
                .call()?;
            let reset_link = format!(
                "{}/auth/password-reset/update?token={}",
                state.config.domain, token
            );
            Some(reset_link)
        } else {
            None
        };
        emailed = user_group::notify_organization_addition(
            &state,
            organization_id,
            updated_user.id,
            group,
            set_password_link,
        )
        .await;
    }

    let groups =
        user_group::organization_groups_of_user(&state.db, organization_id, updated_user.id)
            .await?;

    Ok((
        StatusCode::OK,
        Json(UpsertOrganizationUserResponseDto {
            user: OrganizationTeamUserDto {
                id: updated_user.id,
                username: updated_user.username,
                email: updated_user.email,
                groups,
            },
            created_account,
            emailed,
        }),
    ))
}

#[instrument(err(Debug), skip(state))]
async fn add_group_member(
    State(state): State<Arc<ComhairleState>>,
    Path(OrganizationGroupMemberPath {
        organization_id,
        group,
        user_id,
    }): Path<OrganizationGroupMemberPath>,
    RequiredUser(user): RequiredUser,
) -> Result<StatusCode, ComhairleError> {
    let newly_added =
        user_group::add_organization_member(&state, organization_id, group, user_id, user.id)
            .await?;
    if newly_added {
        user_group::notify_organization_addition(&state, organization_id, user_id, group, None)
            .await;
    }

    Ok(StatusCode::OK)
}

#[instrument(err(Debug), skip(state))]
async fn remove_group_member(
    State(state): State<Arc<ComhairleState>>,
    Path(OrganizationGroupMemberPath {
        organization_id,
        group,
        user_id,
    }): Path<OrganizationGroupMemberPath>,
    RequiredUser(user): RequiredUser,
) -> Result<StatusCode, ComhairleError> {
    user_group::remove_organization_member(&state, organization_id, group, user_id, user.id)
        .await?;

    Ok(StatusCode::OK)
}

#[instrument(err(Debug), skip(state))]
async fn remove_member(
    State(state): State<Arc<ComhairleState>>,
    Path(OrganizationMemberPath {
        organization_id,
        user_id,
    }): Path<OrganizationMemberPath>,
    RequiredUser(user): RequiredUser,
) -> Result<StatusCode, ComhairleError> {
    user_group::remove_organization_member(
        &state,
        organization_id,
        OrganizationGroup::Members,
        user_id,
        user.id,
    )
    .await?;

    Ok(StatusCode::OK)
}

#[instrument(err(Debug), skip(state))]
async fn create(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    LocaleExtractor(locale): LocaleExtractor,
    Json(payload): Json<CreateOrganization>,
) -> Result<(StatusCode, Json<OrganizationDto>), ComhairleError> {
    let organization =
        organization::create_with_administrator(&state.db, &payload, &locale, user.id).await?;

    Ok((StatusCode::CREATED, Json(organization.into())))
}

#[instrument(err(Debug), skip(state))]
async fn update(
    State(state): State<Arc<ComhairleState>>,
    Path(organization_id): Path<Uuid>,
    LocaleExtractor(locale): LocaleExtractor,
    Json(payload): Json<UpdateOrganizationBody>,
) -> Result<(StatusCode, Json<OrganizationDto>), ComhairleError> {
    let existing = organization::get_by_id(&state.db, &organization_id).await?;

    if let Some(description) = payload.description.as_ref() {
        update_localized_text_content(&state.db, &existing.description, &locale, description)
            .await?;
    }

    if let Some(mission) = payload.mission.as_ref() {
        update_localized_text_content(&state.db, &existing.mission, &locale, mission).await?;
    }

    let partial = PartialOrganization {
        name: payload.name,
        org_type: payload.org_type,
        contact_email: payload.contact_email,
        external_url: payload.external_url,
        regions: payload.regions,
        metadata: payload.metadata.into(),
    };

    let organization = if partial.to_values().is_empty() {
        existing
    } else {
        organization::update(&state.db, &organization_id, &partial).await?
    }
    .into();

    Ok((StatusCode::OK, Json(organization)))
}

/// Get the organization's `metadata` jsonb column.
#[instrument(err(Debug), skip(state))]
async fn get_metadata(
    State(state): State<Arc<ComhairleState>>,
    Path(organization_id): Path<Uuid>,
) -> Result<(StatusCode, Json<Option<serde_json::Value>>), ComhairleError> {
    let metadata = organization::get_metadata(&state.db, &organization_id).await?;

    Ok((StatusCode::OK, Json(metadata)))
}

/// Shallow-merge the request body into the organization's `metadata` jsonb
/// column. The body must be a JSON object.
#[instrument(err(Debug), skip(state))]
async fn patch_metadata(
    State(state): State<Arc<ComhairleState>>,
    Path(organization_id): Path<Uuid>,
    Json(patch): Json<serde_json::Value>,
) -> Result<(StatusCode, Json<OrganizationDto>), ComhairleError> {
    let organization = organization::patch_metadata(&state.db, &organization_id, patch)
        .await?
        .into();

    Ok((StatusCode::OK, Json(organization)))
}

async fn update_localized_text_content(
    db: &sqlx::PgPool,
    content_id: &translations::TextContentId,
    locale: &str,
    content: &str,
) -> Result<(), ComhairleError> {
    match translations::get_text_translation_by_content_and_locale(db, content_id, locale).await {
        Ok(existing_translation) => {
            translations::update_text_translation(
                db,
                &existing_translation.id,
                &translations::UpdateTextTranslation {
                    content: Some(content.to_string()),
                    ..Default::default()
                },
            )
            .await?;
        }
        Err(ComhairleError::ResourceNotFound(_)) => {
            translations::create_text_translation(
                db,
                &translations::CreateTextTranslation {
                    content_id: *content_id,
                    locale: locale.to_string(),
                    content: content.to_string(),
                    ai_generated: Some(false),
                    requires_validation: Some(false),
                },
            )
            .await?;
        }
        Err(error) => return Err(error),
    }

    Ok(())
}

#[instrument(err(Debug), skip(state))]
async fn delete(
    State(state): State<Arc<ComhairleState>>,
    Path(organization_id): Path<Uuid>,
) -> Result<(StatusCode, Json<OrganizationDto>), ComhairleError> {
    let organization = organization::delete(&state.db, &organization_id)
        .await?
        .into();

    Ok((StatusCode::OK, Json(organization)))
}

pub fn router() -> ApiRouter<Arc<ComhairleState>> {
    use axum::middleware::{from_fn, from_fn_with_state};

    use crate::middleware::permissions::{
        PermissionRequirement, authenticate, authorize as permission_middleware,
    };
    use crate::models::permissions::organization::Action as OrganizationAction;
    let requirement = PermissionRequirement::<OrganizationResource>::new;
    let system_requirement = PermissionRequirement::<SystemResource>::new;
    ApiRouter::new()
        .api_route(
            "/",
            get_with(list, |op| {
                op.id("ListOrganizations")
                    .tag("Organizations")
                    .summary("List of organizations")
                    .description("Paginated list of organizations with optional ordering")
                    .security_requirement("JWT")
                    .response::<200, Json<PaginatedResults<LocalizedOrganizationDto>>>()
            }),
        )
        .api_route(
            "/{organization_id}",
            get_with(get, |op| {
                op.id("GetOrganization")
                    .tag("Organizations")
                    .summary("Get an organization by id")
                    .description("Get an organization by id")
                    .security_requirement("JWT")
                    .response::<200, Json<LocalizedOrganizationDto>>()
            })
            .route_layer(from_fn_with_state(requirement(OrganizationAction::Read), permission_middleware::<OrganizationResource>)),
        )
        .api_route(
            "/{organization_id}/team",
            get_with(get_team, |op| {
                op.id("GetOrganizationTeam")
                    .tag("Organizations")
                    .summary("Get organization team")
                    .description("Returns the users in the organization members and admins groups")
                    .security_requirement("JWT")
                    .response::<200, Json<OrganizationTeamResponseDto>>()
                    })
                    .route_layer(from_fn_with_state(requirement(OrganizationAction::ListPermission), permission_middleware::<OrganizationResource>)),
        )
        .api_route(
            "/{organization_id}/members",
            post_with(add_member, |op| {
                op.id("AddOrganizationMember")
                    .tag("Organizations")
                    .summary("Add organization member")
                    .description("Adds a user by email to the members or admins group and bootstraps an account when needed")
                    .security_requirement("JWT")
                    .response::<200, Json<UpsertOrganizationUserResponseDto>>()
                    })
                    .route_layer(from_fn_with_state(requirement(OrganizationAction::AddMember), permission_middleware::<OrganizationResource>)),
        )
        .api_route(
            "/{organization_id}/members/{user_id}",
            delete_with(remove_member, |op| {
                op.id("RemoveOrganizationMember")
                    .tag("Organizations")
                    .summary("Remove organization member")
                    .description("Removes a user's organization membership")
                    .security_requirement("JWT")
                    .response::<200, ()>()
                    })
                    .route_layer(from_fn_with_state(requirement(OrganizationAction::RemoveMember), permission_middleware::<OrganizationResource>)),
        )
        .api_route(
            "/{organization_id}/groups/{group}/members/{user_id}",
            put_with(add_group_member, |op| {
                op.id("AddOrganizationGroupMember")
                    .tag("Organizations")
                    .summary("Add a user to an organization group")
                    .description("Adds an existing user to the organization's members or admins group. Joining the admins group also joins the members group")
                    .security_requirement("JWT")
                    .response::<200, ()>()
                    })
                    .route_layer(from_fn_with_state(requirement(OrganizationAction::AddMember), permission_middleware::<OrganizationResource>)),
        )
        .api_route(
            "/{organization_id}/groups/{group}/members/{user_id}",
            delete_with(remove_group_member, |op| {
                op.id("RemoveOrganizationGroupMember")
                    .tag("Organizations")
                    .summary("Remove a user from an organization group")
                    .description("Removes a user from the organization's admins group, or from the whole organization when the members group is given")
                    .security_requirement("JWT")
                    .response::<200, ()>()
                    })
                    .route_layer(from_fn_with_state(requirement(OrganizationAction::RemoveMember), permission_middleware::<OrganizationResource>)),
        )
        .api_route(
            "/",
            post_with(create, |op| {
                op.id("CreateOrganization")
                    .tag("Organizations")
                    .summary("Create a new organization")
                    .description("Create a new organization")
                    .security_requirement("JWT")
                    .response::<201, Json<OrganizationDto>>()
            })
            .route_layer(from_fn_with_state(
                system_requirement(system::Action::OrganizationCreate),
                permission_middleware::<SystemResource>,
            )),
        )
        .api_route(
            "/{organization_id}",
            put_with(update, |op| {
                op.id("UpdateOrganization")
                    .tag("Organizations")
                    .summary("Update an organization")
                    .description("Update an organization")
                    .security_requirement("JWT")
                    .response::<200, Json<OrganizationDto>>()
                    })
                    .route_layer(from_fn_with_state(requirement(Action::Update), permission_middleware::<OrganizationResource>))
                    .route_layer(from_fn(authenticate::<RequiredAdminUser>)),
        )
        .api_route(
            "/{organization_id}/metadata",
            get_with(get_metadata, |op| {
                op.id("GetOrganizationMetadata")
                    .tag("Organizations")
                    .summary("Get organization metadata")
                    .description("Get organization metadata")
                    .security_requirement("JWT")
                    .response::<200, Json<Option<serde_json::Value>>>()
                    })
                    .route_layer(from_fn_with_state(requirement(Action::Read), permission_middleware::<OrganizationResource>))
                    .route_layer(from_fn(authenticate::<RequiredAdminUser>)),
        )
        .api_route(
            "/{organization_id}/metadata",
            patch_with(patch_metadata, |op| {
                op.id("PatchOrganizationMetadata")
                    .tag("Organizations")
                    .summary("Shallow-merge organization metadata")
                    .description(
                        "Merge a JSON object into organization.metadata at the top level using jsonb concatenation",
                    )
                    .security_requirement("JWT")
                    .response::<200, Json<OrganizationDto>>()
            })
            .route_layer(from_fn_with_state(requirement(Action::Update), permission_middleware::<OrganizationResource>))
            .route_layer(from_fn(authenticate::<RequiredAdminUser>)),
        )
        .api_route(
            "/{organization_id}",
            delete_with(delete, |op| {
                op.id("DeleteOrganization")
                    .tag("Organizations")
                    .summary("Delete an organization")
                    .description("Delete an organization")
                    .security_requirement("JWT")
                    .response::<200, Json<OrganizationDto>>()
                    })
                    .route_layer(from_fn_with_state(requirement(Action::Delete), permission_middleware::<OrganizationResource>))
                    .route_layer(from_fn(authenticate::<RequiredAdminUser>)),
        )
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use serde_json::json;
    use sqlx::PgPool;

    use super::*;
    use crate::models::model_test_helpers::setup_default_app_and_session;
    use crate::models::organization::OrganizationType;

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_an_organization(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;

        let new_organization = CreateOrganization {
            name: "test_organization".to_string(),
            description: "test_desc".to_string(),
            mission: "test_mission".to_string(),
            org_type: OrganizationType::NonProfit,
            ..Default::default()
        };

        let body = serde_json::to_vec(&new_organization)?;
        let (status, response, _) = session.post(&app, "/organizations", body.into()).await?;

        assert!(
            status.is_success(),
            "error response status: {status}, body: {response}"
        );

        let organization: OrganizationDto = serde_json::from_value(response)?;
        assert_eq!(
            organization.org_type,
            OrganizationType::NonProfit,
            "incorrect org_type"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_get_an_organization_by_id(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;

        let (_, response, _) = session.create_random_organization(&app).await?;
        let organization: OrganizationDto = serde_json::from_value(response)?;

        let (status, response, _) = session
            .get(&app, &format!("/organizations/{}", organization.id))
            .await?;
        let organization: LocalizedOrganizationDto = serde_json::from_value(response)?;

        assert!(status.is_success(), "error response status");
        assert_eq!(
            organization.name,
            "test_organization".to_string(),
            "incorrect organization name"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_organizations(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;

        let _ = session.create_random_organization(&app).await?;
        let _ = session.create_random_organization(&app).await?;
        let _ = session.create_random_organization(&app).await?;

        let (status, response, _) = session.get(&app, "/organizations").await?;
        let organizations: PaginatedResults<LocalizedOrganizationDto> =
            serde_json::from_value(response)?;

        assert!(status.is_success(), "error response status");
        assert_eq!(organizations.total, 3, "incorrect number of organizations");
        assert_eq!(
            organizations.records[0].name,
            "test_organization".to_string(),
            "incorrect organization json"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_return_ordered_list_of_organizations(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;

        let _ = session
            .create_organization(
                &app,
                json!({
                "name": "bar",
                "description": "1",
                "mission": "test_mission",
                "org_type": "non_profit",
                }),
            )
            .await?;
        let _ = session
            .create_organization(
                &app,
                json!({
                "name": "foo",
                "description": "2",
                "mission": "test_mission",
                "org_type": "non_profit",
                }),
            )
            .await?;
        let _ = session
            .create_organization(
                &app,
                json!({
                "name": "baz",
                "description": "3",
                "mission": "test_mission",
                "org_type": "non_profit",
                }),
            )
            .await?;

        let (_, response, _) = session.get(&app, "/organizations?created_at=desc").await?;
        let organizations: PaginatedResults<LocalizedOrganizationDto> =
            serde_json::from_value(response)?;
        assert_eq!(
            organizations.records[0].name,
            "baz".to_string(),
            "incorrect first organization [created_at=desc]"
        );
        assert_eq!(
            organizations.records[2].name,
            "bar".to_string(),
            "incorrect last organization [created_at=desc]"
        );

        let (_, response, _) = session.get(&app, "/organizations?name=asc").await?;
        let organizations: PaginatedResults<LocalizedOrganizationDto> =
            serde_json::from_value(response)?;
        assert_eq!(
            organizations.records[0].name,
            "bar".to_string(),
            "incorrect first organization [name=asc]"
        );
        assert_eq!(
            organizations.records[2].name,
            "foo".to_string(),
            "incorrect last organization [name=asc]"
        );

        let (_, response, _) = session.get(&app, "/organizations?name=desc").await?;
        let organizations: PaginatedResults<LocalizedOrganizationDto> =
            serde_json::from_value(response)?;
        assert_eq!(
            organizations.records[0].name,
            "foo".to_string(),
            "incorrect first organization [name=desc]"
        );
        assert_eq!(
            organizations.records[2].name,
            "bar".to_string(),
            "incorrect last organization [name=desc]"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_update_an_organization(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let (_, response, _) = session.create_random_organization(&app).await?;
        let organization: OrganizationDto = serde_json::from_value(response)?;

        let update = PartialOrganization {
            org_type: Some(OrganizationType::Other),
            ..Default::default()
        };
        let body = serde_json::to_vec(&update)?;
        let (status, response, _) = session
            .put(
                &app,
                &format!("/organizations/{}", organization.id),
                body.into(),
            )
            .await?;
        let organization: OrganizationDto = serde_json::from_value(response)?;

        assert!(status.is_success(), "error response status");
        assert_eq!(
            organization.org_type,
            OrganizationType::Other,
            "incorrect org_type"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_delete_an_organization(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;

        let (_, response, _) = session.create_random_organization(&app).await?;
        let organization: OrganizationDto = serde_json::from_value(response)?;

        let _ = session
            .delete(&app, &format!("/organizations/{}", organization.id))
            .await?;

        let (_, response, _) = session
            .get(&app, &format!("/organizations/{}", organization.id))
            .await?;

        assert_eq!(
            response.get("err").and_then(|v| v.as_str()).unwrap(),
            "Organization not found",
            "incorrect error message"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn administrators_manage_the_members_and_admins_groups(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use axum::body::Body;

        use crate::models::model_test_helpers::get_random_user_id;
        use crate::test_helpers::UserSession;

        let (app, mut creator) = setup_default_app_and_session(&pool).await?;
        let organization_id =
            crate::models::model_test_helpers::get_random_organization_id(&app, &mut creator)
                .await?;
        let group_url = |group: &str, user_id: Uuid| {
            format!("/organizations/{organization_id}/groups/{group}/members/{user_id}")
        };
        let team_url = format!("/organizations/{organization_id}/team");
        let organization_url = format!("/organizations/{organization_id}");

        let mut colleague = UserSession::new_guest();
        let colleague_id = get_random_user_id(&app, &mut colleague).await?;
        let mut newcomer = UserSession::new_guest();
        let newcomer_id = get_random_user_id(&app, &mut newcomer).await?;

        for session in [&mut colleague, &mut newcomer] {
            let (status, _, _) = session.get(&app, &organization_url).await?;
            assert_eq!(status, StatusCode::FORBIDDEN);
        }

        let (status, _, _) = colleague
            .put(&app, &group_url("members", newcomer_id), Body::empty())
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _, _) = creator
            .put(&app, &group_url("members", colleague_id), Body::empty())
            .await?;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = colleague.get(&app, &organization_url).await?;
        assert_eq!(status, StatusCode::OK, "members can view the organization");
        let (status, _, _) = colleague.get(&app, &team_url).await?;
        assert_eq!(status, StatusCode::FORBIDDEN, "members cannot see the team");
        let (status, _, _) = colleague
            .put(&app, &group_url("members", newcomer_id), Body::empty())
            .await?;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "members cannot manage groups"
        );

        let (status, _, _) = creator
            .put(&app, &group_url("admins", colleague_id), Body::empty())
            .await?;
        assert_eq!(status, StatusCode::OK);
        let (_, team, _) = creator.get(&app, &team_url).await?;
        let colleague_groups = team["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|member| member["id"] == json!(colleague_id))
            .map(|member| member["groups"].clone());
        assert_eq!(colleague_groups, Some(json!(["members", "admins"])));

        let (status, _, _) = colleague
            .put(&app, &group_url("members", newcomer_id), Body::empty())
            .await?;
        assert_eq!(status, StatusCode::OK, "administrators can add users");
        let (status, _, _) = newcomer.get(&app, &organization_url).await?;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = newcomer.get(&app, &team_url).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _, _) = colleague
            .delete(&app, &group_url("admins", colleague_id))
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN, "cannot change own groups");

        let (status, _, _) = creator
            .delete(&app, &group_url("admins", colleague_id))
            .await?;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = colleague.get(&app, &organization_url).await?;
        assert_eq!(status, StatusCode::OK, "demoted admins stay members");
        let (status, _, _) = colleague.get(&app, &team_url).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _, _) = creator
            .delete(&app, &group_url("members", newcomer_id))
            .await?;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = newcomer.get(&app, &organization_url).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (_, team, _) = creator.get(&app, &team_url).await?;
        assert!(
            team["members"]
                .as_array()
                .unwrap()
                .iter()
                .all(|member| member["id"] != json!(newcomer_id))
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn removing_a_member_from_the_members_group_also_removes_admin_rights(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use axum::body::Body;

        use crate::models::model_test_helpers::get_random_user_id;
        use crate::test_helpers::UserSession;

        let (app, mut creator) = setup_default_app_and_session(&pool).await?;
        let organization_id =
            crate::models::model_test_helpers::get_random_organization_id(&app, &mut creator)
                .await?;
        let mut colleague = UserSession::new_guest();
        let colleague_id = get_random_user_id(&app, &mut colleague).await?;
        let url = |group: &str| {
            format!("/organizations/{organization_id}/groups/{group}/members/{colleague_id}")
        };
        let (status, _, _) = creator.put(&app, &url("admins"), Body::empty()).await?;
        assert_eq!(status, StatusCode::OK);

        let (status, _, _) = creator.delete(&app, &url("members")).await?;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = colleague
            .get(&app, &format!("/organizations/{organization_id}/team"))
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN);
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn existing_users_are_emailed_when_added_to_an_organization(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use std::sync::Mutex;

        use axum::body::Body;

        use crate::mailer::{MockComhairleMailer, SentEmail};
        use crate::models::model_test_helpers::{
            get_random_organization_id, setup_app_and_session_with_state,
        };
        use crate::test_helpers::{TEST_PASSWORD, UserSession, test_state};

        let sent: Arc<Mutex<Vec<SentEmail>>> = Arc::default();
        let state = Arc::new(
            test_state()
                .db(pool)
                .mailer(Arc::new(MockComhairleMailer::recording(sent.clone())))
                .call()?,
        );
        let (app, mut creator) = setup_app_and_session_with_state(state).await?;
        let organization_id = get_random_organization_id(&app, &mut creator).await?;
        let mut colleague = UserSession::new("colleague", TEST_PASSWORD, "colleague@example.com");
        colleague.signup(&app).await?;
        let colleague_id = colleague.id.ok_or("missing colleague id")?;
        let url = |group: &str| {
            format!("/organizations/{organization_id}/groups/{group}/members/{colleague_id}")
        };
        let added_emails = || {
            sent.lock()
                .unwrap()
                .iter()
                .filter(|email| email.template == "organization_team_onboarding.html")
                .map(|email| {
                    (
                        email.to.clone(),
                        email.subject.clone(),
                        email.context.clone(),
                    )
                })
                .collect::<Vec<_>>()
        };

        let (status, _, _) = creator.put(&app, &url("members"), Body::empty()).await?;
        assert_eq!(status, StatusCode::OK);
        let emails = added_emails();
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].0, "colleague@example.com");
        assert!(emails[0].1.starts_with("You have been added to "));
        assert!(emails[0].2.contains("member"));

        creator.put(&app, &url("members"), Body::empty()).await?;
        assert_eq!(added_emails().len(), 1, "already a member, so no email");

        let (status, _, _) = creator.put(&app, &url("admins"), Body::empty()).await?;
        assert_eq!(status, StatusCode::OK);
        let emails = added_emails();
        assert_eq!(emails.len(), 2, "promotion to administrator is an addition");
        assert!(emails[1].2.contains("administrator"));
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn new_organization_users_receive_one_combined_email(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use std::sync::Mutex;

        use axum::body::Body;

        use crate::mailer::{MockComhairleMailer, SentEmail};
        use crate::models::model_test_helpers::{
            get_random_organization_id, setup_app_and_session_with_state,
        };
        use crate::test_helpers::test_state;

        let sent: Arc<Mutex<Vec<SentEmail>>> = Arc::default();
        let state = Arc::new(
            test_state()
                .db(pool)
                .mailer(Arc::new(MockComhairleMailer::recording(sent.clone())))
                .call()?,
        );
        let (app, mut creator) = setup_app_and_session_with_state(state).await?;
        let organization_id = get_random_organization_id(&app, &mut creator).await?;
        let target_email = "new-member@example.com";
        let request = serde_json::json!({
            "email": target_email,
            "group": "members",
            "allow_create_user": true
        });

        let (status, response, _) = creator
            .post(
                &app,
                &format!("/organizations/{organization_id}/members"),
                Body::from(request.to_string()),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(response["emailed"], true);

        let emails = sent
            .lock()
            .unwrap()
            .iter()
            .filter(|sent_email| sent_email.to == target_email)
            .map(|sent_email| {
                (
                    sent_email.template.clone(),
                    sent_email.subject.clone(),
                    sent_email.context.clone(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(emails.len(), 1);
        assert_eq!(emails[0].0, "organization_user_account_created.html");
        assert!(emails[0].1.contains("Comhairle account"));
        assert!(emails[0].2.contains("organization_name"));
        assert!(emails[0].2.contains("set_password_link"));
        assert!(!emails[0].2.contains("organization_team_onboarding.html"));
        Ok(())
    }
}
