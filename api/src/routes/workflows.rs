use std::collections::HashMap;
use std::fmt::Display;
use std::sync::Arc;

use aide::OperationIo;
use aide::axum::ApiRouter;
use aide::axum::routing::{delete_with, get_with, post_with, put_with};
use axum::Json;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::middleware::from_fn_with_state;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::Deserialize;
use tracing::instrument;
use uuid::Uuid;

use crate::ComhairleState;
use crate::error::ComhairleError;
use crate::middleware::permissions::{PermissionRequirement, authorize as permission_middleware};
use crate::models::conversation::{self, PartialConversation};
use crate::models::demographics::types::WorkflowDemographics;
use crate::models::demographics::{self};
use crate::models::permissions::ConversationResource;
use crate::models::permissions::conversation::Action;
use crate::models::user_activity::{self, StepStartsByHour};
use crate::models::user_participation::{self, UserParticipation};
use crate::models::user_progress;
use crate::models::workflow::{self, CreateWorkflow, PartialWorkflow, WorkflowStats};
use crate::models::workflow_step::{self, WorkflowStep};
use crate::routes::auth::RequiredUser;
use crate::routes::translations::LocaleExtractor;
use crate::routes::workflows::dto::{UserParticipationDto, WorkflowDto};

pub mod dto;

/// Path extractor for route handlers nested under both:
/// - `/conversations/:conversation_id/...`
/// - `/conversations/:conversation_id/events/:event_id/...`
///
/// Workflow and workflow step handlers can be mounted under either route, so this
/// extractor normalises path parameter extraction into a single type — always
/// providing `conversation_id` and optionally providing `event_id` when the
/// handler is invoked from the event-scoped route.
///
/// # Errors
///
/// Returns [`ComhairleError::BadRequest`] if `conversation_id` is absent from
/// the path, which should only occur if this extractor is used on a route that
/// does not include the `:conversation_id` segment.
#[derive(Debug, Clone, OperationIo)]
pub struct SourcePathCtx {
    pub conversation_id: Uuid,
    pub event_id: Option<Uuid>,
}

impl FromRequestParts<Arc<ComhairleState>> for SourcePathCtx {
    type Rejection = ComhairleError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<ComhairleState>,
    ) -> Result<Self, Self::Rejection> {
        let Path(params) = Path::<HashMap<String, Uuid>>::from_request_parts(parts, state).await?;

        let conversation_id = params
            .get("conversation_id")
            .cloned()
            .ok_or_else(|| ComhairleError::BadRequest("Missing conversation_id".into()))?;

        Ok(Self {
            conversation_id,
            event_id: params.get("event_id").cloned(),
        })
    }
}

/// Path extractor that reliably retrieves `:workflow_id` from routes nested
/// under either:
/// - `/conversations/:conversation_id/workflows/:workflow_id/...`
/// - `/conversations/:conversation_id/events/:event_id/workflows/:workflow_id/...`
///
/// Intended to be used alongside [`SourcePathCtx`], which handles the
/// `conversation_id` / `event_id` portion of the same routes.
///
/// # Errors
///
/// Returns [`ComhairleError::BadRequest`] if `workflow_id` is absent from the
/// path, which should only occur if this extractor is used on a route that does
/// not include the `:workflow_id` segment.
#[derive(Debug, Clone, OperationIo)]
pub struct WorkflowPathCtx {
    pub workflow_id: Uuid,
}

impl FromRequestParts<Arc<ComhairleState>> for WorkflowPathCtx {
    type Rejection = ComhairleError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<ComhairleState>,
    ) -> Result<Self, Self::Rejection> {
        let Path(params) = Path::<HashMap<String, Uuid>>::from_request_parts(parts, state).await?;

        let workflow_id = params
            .get("workflow_id")
            .cloned()
            .ok_or_else(|| ComhairleError::BadRequest("Missing workflow_id".into()))?;

        Ok(Self { workflow_id })
    }
}

/// Return the first step in the workflow that is not "done" for the
/// current user
#[instrument(err(Debug), skip(state))]
async fn active_step_for_user(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
) -> Result<(StatusCode, Json<Option<WorkflowStep>>), ComhairleError> {
    let result =
        workflow_step::get_current_active_step_for_user(&state.db, &user.id, &workflow_id).await?;
    Ok((StatusCode::OK, Json(result)))
}

/// Register user on workflow
/// This end point will create a user participation
/// entry and a UserProgress entry for each of the
/// workflow_steps in this workflow
#[instrument(err(Debug), skip(state))]
async fn register_user_for_workflow(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
) -> Result<(StatusCode, Json<UserParticipation>), ComhairleError> {
    let user_participation = workflow::register_user(&state.db, &workflow_id, &user).await?;
    Ok((StatusCode::CREATED, Json(user_participation)))
}

/// Remove a user from a given workflow
#[instrument(err(Debug), skip(state))]
async fn deregister_user_on_workflow(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
) -> Result<(StatusCode, Json<UserParticipation>), ComhairleError> {
    let user_participation = user_participation::delete(&state.db, &user.id, &workflow_id).await?;
    Ok((StatusCode::OK, Json(user_participation)))
}

/// Returns the participation
/// status of a user on a workflow
#[instrument(err(Debug), skip(state))]
async fn get_user_participation(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
) -> Result<(StatusCode, Json<Option<UserParticipationDto>>), ComhairleError> {
    // No participation row means this user has never started the workflow, so there is
    // nothing to seal and no seal to look up. Answering with null rather than a synthetic row
    // keeps the existing contract: the conversation landing page and the invite page both
    // branch on participation being absent.
    let Some(participation) = user_participation::get(&state.db, &user.id, &workflow_id).await?
    else {
        return Ok((StatusCode::OK, Json(None)));
    };

    let sealed = user_progress::is_sealed(&state.db, &user.id, &workflow_id).await?;

    Ok((StatusCode::OK, Json(Some(participation.into_dto(sealed)))))
}

/// Create workflow handler
#[instrument(err(Debug), skip(state))]
async fn create_workflow(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    SourcePathCtx {
        conversation_id,
        event_id,
    }: SourcePathCtx,
    Json(new_workflow): Json<CreateWorkflow>,
) -> Result<(StatusCode, Json<WorkflowDto>), ComhairleError> {
    if event_id.is_some() {
        let workflow = workflow::create(&state.db, &new_workflow, None, event_id, user.id).await?;

        Ok((StatusCode::CREATED, Json(workflow.into())))
    } else {
        let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;
        let workflow = workflow::create(
            &state.db,
            &new_workflow,
            Some(conversation_id),
            None,
            user.id,
        )
        .await?;
        // If the conversation does not have a default workflow
        // set this to be the default workflow
        if conversation.default_workflow_id.is_none() {
            conversation::update(
                &state.db,
                &conversation.id,
                &PartialConversation {
                    default_workflow_id: Some(workflow.id),
                    ..Default::default()
                },
            )
            .await?;
        }

        Ok((StatusCode::CREATED, Json(workflow.into())))
    }
}

#[derive(Deserialize, Debug, JsonSchema)]
struct StartsByHourRequest {
    since: Option<DateTime<Utc>>,
    /// IANA time zone name, e.g. "Europe/London".
    time_zone: Option<String>,
}

fn parse_time_zone(time_zone: Option<&str>) -> Result<chrono_tz::Tz, ComhairleError> {
    match time_zone {
        None => Ok(chrono_tz::Europe::London),
        Some(time_zone) => time_zone
            .parse::<chrono_tz::Tz>()
            .map_err(|_| ComhairleError::BadRequest(format!("Unknown time zone: {time_zone}"))),
    }
}

#[instrument(err(Debug), skip(state))]
async fn step_starts_by_hour(
    State(state): State<Arc<ComhairleState>>,
    Query(params): Query<StartsByHourRequest>,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
) -> Result<(StatusCode, Json<Vec<StepStartsByHour>>), ComhairleError> {
    let time_zone = parse_time_zone(params.time_zone.as_deref())?;
    let starts =
        user_activity::starts_by_hour(&state.db, workflow_id, params.since, time_zone).await?;

    Ok((StatusCode::OK, Json(starts)))
}

#[instrument(err(Debug), skip(state))]
async fn get_workflow_stats(
    State(state): State<Arc<ComhairleState>>,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
) -> Result<(StatusCode, Json<WorkflowStats>), ComhairleError> {
    let stats = workflow::stats(&state.db, workflow_id).await?;
    Ok((StatusCode::OK, Json(stats)))
}

#[instrument(err(Debug), skip(state))]
async fn get_participation_report(
    State(state): State<Arc<ComhairleState>>,
    LocaleExtractor(locale): LocaleExtractor,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
) -> Result<(StatusCode, Json<WorkflowDemographics>), ComhairleError> {
    let report = demographics::report::for_workflow(&state.db, &workflow_id, &locale).await?;
    Ok((StatusCode::OK, Json(report)))
}

/// Update workflow handler
#[instrument(err(Debug), skip(state))]
async fn update_workflow(
    State(state): State<Arc<ComhairleState>>,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
    Json(workflow): Json<PartialWorkflow>,
) -> Result<Json<WorkflowDto>, ComhairleError> {
    let workflow = workflow::update(&state.db, workflow_id, &workflow)
        .await?
        .into();
    Ok(Json(workflow))
}

/// List workflows handler
#[instrument(err(Debug), skip(state))]
async fn list_workflows(
    State(state): State<Arc<ComhairleState>>,
    SourcePathCtx {
        conversation_id,
        event_id,
    }: SourcePathCtx,
) -> Result<(StatusCode, Json<Vec<WorkflowDto>>), ComhairleError> {
    let workflows = workflow::list(&state.db, conversation_id, event_id)
        .await?
        .into_iter()
        .map(Into::into)
        .collect();
    Ok((StatusCode::OK, Json(workflows)))
}

/// Get a specific workflow
#[instrument(err(Debug), skip(state))]
async fn get_workflow(
    State(state): State<Arc<ComhairleState>>,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
) -> Result<(StatusCode, Json<WorkflowDto>), ComhairleError> {
    let workflow = workflow::get_by_id(&state.db, &workflow_id).await?.into();

    Ok((StatusCode::OK, Json(workflow)))
}

/// Delete a specific workflow
#[instrument(err(Debug), skip(state))]
async fn delete_workflow(
    State(state): State<Arc<ComhairleState>>,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
) -> Result<(StatusCode, Json<WorkflowDto>), ComhairleError> {
    let workflow = workflow::delete(&state, &workflow_id).await?.into();
    Ok((StatusCode::OK, Json(workflow)))
}

pub enum WorkflowRouterContext {
    Conversation,
    Event,
}

impl Display for WorkflowRouterContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorkflowRouterContext::Conversation => write!(f, "Conversation"),
            WorkflowRouterContext::Event => write!(f, "Event"),
        }
    }
}

pub fn router(ctx: WorkflowRouterContext) -> ApiRouter<Arc<ComhairleState>> {
    let router = ApiRouter::new()
        .api_route(
            "/",
            post_with(create_workflow, |op| {
                op.id(&format!("Create{ctx}Workflow"))
                    .tag("Workflow")
                    .security_requirement("JWT")
                    .summary("Create a new workflow on the conversation")
                    .response::<201, Json<WorkflowDto>>()
            })
            .route_layer(from_fn_with_state(
                PermissionRequirement::<ConversationResource>::new(Action::Update),
                permission_middleware::<ConversationResource>,
            )),
        )
        .api_route(
            "/",
            get_with(list_workflows, |op| {
                op.id(&format!("List{ctx}Workflows"))
                    .tag("Workflow")
                    .summary("List all workflows on this converastion")
                    .response::<200, Json<Vec<WorkflowDto>>>()
            }),
        )
        .api_route(
            "/{workflow_id}",
            get_with(get_workflow, |op| {
                op.id(&format!("Get{ctx}Workflow"))
                    .tag("Workflow")
                    .summary("Get the specified workflow")
                    .response::<200, Json<WorkflowDto>>()
            }),
        )
        .api_route(
            "/{workflow_id}",
            put_with(update_workflow, |op| {
                op.id(&format!("Update{ctx}Workflow"))
                    .tag("Workflow")
                    .security_requirement("JWT")
                    .summary("Update the workflow")
                    .response::<201, Json<WorkflowDto>>()
            })
            .route_layer(from_fn_with_state(
                PermissionRequirement::<ConversationResource>::new(Action::Update),
                permission_middleware::<ConversationResource>,
            )),
        )
        .api_route(
            "/{workflow_id}",
            delete_with(delete_workflow, |op| {
                op.id(&format!("Delete{ctx}Workflow"))
                    .tag("Workflow")
                    .security_requirement("JWT")
                    .summary("Delete the workflow and it's associated workflow steps")
                    .response::<201, Json<WorkflowDto>>()
            })
            .route_layer(from_fn_with_state(
                PermissionRequirement::<ConversationResource>::new(Action::Update),
                permission_middleware::<ConversationResource>,
            )),
        )
        .api_route(
            "/{workflow_id}/starts_by_hour",
            get_with(step_starts_by_hour, |op| {
                op.id(&format!("Count{ctx}StepStartsByHour"))
                    .summary("Step starts by hour")
                    .description("A count of workflow step starts organised by weekday + hour")
                    .security_requirement("JWT")
                    .response::<200, Json<Vec<StepStartsByHour>>>()
            })
            .route_layer(from_fn_with_state(
                PermissionRequirement::<ConversationResource>::new(Action::Read),
                permission_middleware::<ConversationResource>,
            )),
        );

    match ctx {
        WorkflowRouterContext::Conversation => router
            .api_route(
                "/{workflow_id}/next",
                get_with(active_step_for_user, |op| {
                    op.id(&format!("Next{ctx}WorkflowStepForUser"))
                        .tag("Workflow")
                        .security_requirement("JWT")
                        .summary("Gets the next undone workflow step for the current user")
                        .response::<201, Json<Option<WorkflowStep>>>()
                }),
            )
            .api_route(
                "/{workflow_id}/stats",
                get_with(get_workflow_stats, |op| {
                    op.id(&format!("Get{ctx}WorkflowStats"))
                        .tag("Workflow")
                        .summary("Gets participation stats for a workflow")
                        .response::<201, Json<WorkflowStats>>()
                }),
            )
            .api_route(
                "/{workflow_id}/participation_report",
                get_with(get_participation_report, |op| {
                    op.id(&format!("Get{ctx}WorkflowParticipationReport"))
                        .tag("Workflow")
                        .summary("Gets demographic report for workflow participants")
                        .response::<200, Json<WorkflowDemographics>>()
                }),
            )
            .api_route(
                "/{workflow_id}/register",
                post_with(register_user_for_workflow, |op| {
                    op.id(&format!("RegisterUserFor{ctx}Workflow"))
                        .tag("Workflow")
                        .security_requirement("JWT")
                        .summary("Register the currently logged in user for this workflow")
                        .response::<201, Json<UserParticipation>>()
                }),
            )
            .api_route(
                "/{workflow_id}/leave",
                delete_with(deregister_user_on_workflow, |op| {
                    op.id(&format!("UnregisterUserFor{ctx}Workflow"))
                        .tag("Workflow")
                        .security_requirement("JWT")
                        .summary("Unregisters the current user on this workflow")
                        .response::<200, Json<UserParticipation>>()
                }),
            )
            .api_route(
                "/{workflow_id}/participation",
                get_with(get_user_participation, |op| {
                    op.id(&format!("GetUser{ctx}Participation"))
                        .tag("Workflow")
                        .security_requirement("JWT")
                        .summary("Returns the status of the current user on this workflow")
                        .response::<200, Json<Option<UserParticipationDto>>>()
                }),
            ),
        _ => router,
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::StatusCode;
    use serde_json::json;
    use sqlx::PgPool;

    use super::*;
    use crate::models::model_test_helpers::{
        get_random_conversation_id, setup_default_app_and_session,
    };
    use crate::models::users;
    use crate::models::workflow::WorkflowStats;
    use crate::routes::events::dto::EventDto;
    use crate::routes::workflows::dto::WorkflowDto;
    use crate::setup_server;
    use crate::test_helpers::{UserSession, extract, test_state};

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_create_a_workflow_on_a_conversatin(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;

        let id = conversation.get("id").to_owned().unwrap().to_owned();
        let id: String = serde_json::from_value(id).unwrap();

        let (status, workflow, _) = session
            .post(
                &app,
                &format!("/conversation/{id}/workflow"),
                json!({
                    "name": "simple workflow",
                    "description": "A super simple workflow",
                    "is_active" : true,
                    "is_public" : true,
                    "auto_login" :false
                })
                .to_string()
                .into(),
            )
            .await?;
        let workflow: WorkflowDto = serde_json::from_value(workflow).unwrap();

        assert_eq!(status, StatusCode::CREATED, "should have been created");

        assert_eq!(
            workflow.conversation_id.unwrap().to_string(),
            id,
            "Should be assigned to the correct conversation"
        );
        assert!(workflow.event_id.is_none(), "incorrect value for event_id");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_create_a_workflow_for_an_event(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, event, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(event)?;

        let (_, workflow, _) = session
            .post(
                &app,
                &format!(
                    "/conversation/{}/events/{}/workflows",
                    conversation_id, event.id
                ),
                json!({
                    "name": "simple workflow",
                    "description": "A super simple workflow",
                    "is_active" : true,
                    "is_public" : true,
                    "auto_login" :false
                })
                .to_string()
                .into(),
            )
            .await?;

        let workflow: WorkflowDto = serde_json::from_value(workflow)?;

        assert_eq!(workflow.event_id.unwrap(), event.id, "incorrect event_id");
        assert!(
            workflow.conversation_id.is_none(),
            "incorrect value for conversation_id"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_list_workflows_on_a_conversation(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;
        let (_, conversation2, _) = session.create_random_conversation(&app).await?;

        let id: String = extract("id", &conversation);
        let id2: String = extract("id", &conversation2);

        let (_, workflow1, _) = session.create_random_workflow(&app, &id).await?;
        let (_, workflow2, _) = session.create_random_workflow(&app, &id).await?;
        let (_, workflow3, _) = session.create_random_workflow(&app, &id2).await?;

        let (status, workflows, _) = session
            .get(&app, &format!("/conversation/{id}/workflow"))
            .await?;

        let workflows: Vec<serde_json::Value> = serde_json::from_value(workflows).unwrap();

        assert_eq!(status, StatusCode::OK, "Should get OK status");

        assert_eq!(
            workflows.len(),
            2,
            "Should get the correct number of workflows back"
        );

        let ids: Vec<String> = workflows.iter().map(|a| extract("id", a)).collect();
        let workflow1_id = extract("id", &workflow1);
        let workflow2_id = extract("id", &workflow2);
        let workflow3_id = extract("id", &workflow3);
        assert!(
            ids.contains(&workflow1_id),
            "Should contain the first workflow"
        );
        assert!(
            ids.contains(&workflow2_id),
            "Should contain the second workflow"
        );
        assert!(
            !ids.contains(&workflow3_id),
            "Should not contain the third workflow"
        );
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_retrive_a_workflow(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;
        let (_, conversation, _) = session.create_random_conversation(&app).await?;
        let (_, conversation2, _) = session.create_random_conversation(&app).await?;

        let id: String = extract("id", &conversation);
        let id2: String = extract("id", &conversation2);

        session.create_random_workflow(&app, &id).await?;
        let (_, workflow2, _) = session.create_random_workflow(&app, &id).await?;
        session.create_random_workflow(&app, &id2).await?;

        let workflow2_id: String = extract("id", &workflow2);

        let (status, workflow, _) = session
            .get(&app, &format!("/conversation/{id}/workflow/{workflow2_id}"))
            .await?;

        assert_eq!(status, StatusCode::OK, "Should get OK status");

        let back_id: String = extract("id", &workflow);

        assert_eq!(
            back_id, workflow2_id,
            "Should get the correct workflow back"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_list_workflows_for_an_event(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, event, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(event)?;
        let _ = session
            .create_random_event_workflow(&app, &conversation_id.to_string(), &event.id.to_string())
            .await?;
        let _ = session
            .create_random_event_workflow(&app, &conversation_id.to_string(), &event.id.to_string())
            .await?;
        let _ = session
            .create_random_event_workflow(&app, &conversation_id.to_string(), &event.id.to_string())
            .await?;

        let (_, workflow, _) = session
            .get(
                &app,
                &format!(
                    "/conversation/{}/events/{}/workflows",
                    conversation_id, event.id
                ),
            )
            .await?;
        let workflows: Vec<WorkflowDto> = serde_json::from_value(workflow)?;

        assert_eq!(workflows.len(), 3, "incorrect number of workflows");
        assert!(
            workflows[0].event_id.is_some(),
            "incorrect value for event_id"
        );
        assert!(
            workflows[0].conversation_id.is_none(),
            "incorrect value for event_id"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_get_a_workflow_for_an_event(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, event, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(event)?;
        let (_, new_workflow, _) = session
            .create_random_event_workflow(&app, &conversation_id.to_string(), &event.id.to_string())
            .await?;
        let new_workflow: WorkflowDto = serde_json::from_value(new_workflow)?;

        let (_, workflow, _) = session
            .get(
                &app,
                &format!(
                    "/conversation/{}/events/{}/workflows/{}",
                    conversation_id, event.id, new_workflow.id
                ),
            )
            .await?;
        let workflow: WorkflowDto = serde_json::from_value(workflow)?;

        assert_eq!(workflow.id, new_workflow.id, "ids do not match");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_delete_a_workflow(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;
        let (_, conversation2, _) = session.create_random_conversation(&app).await?;

        let id: String = extract("id", &conversation);
        let id2: String = extract("id", &conversation2);

        session.create_random_workflow(&app, &id).await?;

        let (_, workflow2, _) = session.create_random_workflow(&app, &id).await?;

        session.create_random_workflow(&app, &id2).await?;

        let workflow2_id: String = extract("id", &workflow2);

        let url = format!("/conversation/{id}/workflow/{workflow2_id}");

        let (status, _, _) = session.delete(&app, &url).await?;

        assert_eq!(status, StatusCode::OK, "Should get OK status");

        let (status, _, _) = session.get(&app, &url).await?;

        assert_eq!(status, StatusCode::NOT_FOUND, "It should be gone");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_delete_an_event_workflow(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, event, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(event)?;
        let (_, new_workflow, _) = session
            .create_random_event_workflow(&app, &conversation_id.to_string(), &event.id.to_string())
            .await?;
        let new_workflow: WorkflowDto = serde_json::from_value(new_workflow)?;

        let _ = session
            .delete(
                &app,
                &format!(
                    "/conversation/{}/events/{}/workflows/{}",
                    conversation_id, event.id, new_workflow.id
                ),
            )
            .await?;

        let (_, value, _) = session
            .get(
                &app,
                &format!(
                    "/conversation/{}/events/{}/workflows/{}",
                    conversation_id, event.id, new_workflow.id
                ),
            )
            .await?;

        assert_eq!(
            value.get("err").and_then(|v| v.as_str()).unwrap(),
            "Workflow not found",
            "incorrect error json"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_update_a_workflow(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;
        let (_, conversation2, _) = session.create_random_conversation(&app).await?;

        let id: String = extract("id", &conversation);
        let id2: String = extract("id", &conversation2);

        session.create_random_workflow(&app, &id).await?;

        let (_, workflow2, _) = session.create_random_workflow(&app, &id).await?;

        session.create_random_workflow(&app, &id2).await?;

        let workflow2_id: String = extract("id", &workflow2);

        let url = format!("/conversation/{id}/workflow/{workflow2_id}");

        let (status, _, _) = session
            .put(
                &app,
                &url,
                json!({
                    "name": "new_name"
                })
                .to_string()
                .into(),
            )
            .await?;

        assert_eq!(status, StatusCode::OK, "Should get OK status");

        let (status, workflow, _) = session.get(&app, &url).await?;

        assert_eq!(status, StatusCode::OK, "It should still be there");
        let name: String = extract("name", &workflow);
        assert_eq!(name, "new_name", "Should have an updated name");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_update_an_event_workflow(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, event, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(event)?;
        let (_, new_workflow, _) = session
            .create_random_event_workflow(&app, &conversation_id.to_string(), &event.id.to_string())
            .await?;
        let new_workflow: WorkflowDto = serde_json::from_value(new_workflow)?;

        assert!(new_workflow.is_public, "is_public before update");
        assert!(new_workflow.is_active, "is_active before update");

        let (_, value, _) = session
            .put(
                &app,
                &format!(
                    "/conversation/{}/events/{}/workflows/{}",
                    conversation_id, event.id, new_workflow.id
                ),
                json!({
                    "is_active": false,
                    "is_public": false
                })
                .to_string()
                .into(),
            )
            .await?;
        let workflow: WorkflowDto = serde_json::from_value(value)?;

        assert!(!workflow.is_public, "is_public after update");
        assert!(!workflow.is_active, "is_active after update");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_get_the_correct_stats_for_a_workflow(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;

        let id: String = extract("id", &conversation);

        let (_, workflow, _) = session.create_random_workflow(&app, &id).await?;

        let workflow_id: String = extract("id", &workflow);

        let steps = session
            .create_random_workflow_steps(&app, &id, &workflow_id, 10)
            .await?;

        for i in 0..10 {
            let mut session = UserSession::new(
                &format!("test_user_{i}"),
                crate::test_helpers::TEST_PASSWORD,
                &format!("test.user_{i}@gmail.com"),
            );
            session.signup(&app).await?;

            let url = format!("/conversation/{id}/workflow/{workflow_id}/register");
            session.post(&app, &url, Body::empty()).await?;

            for j in 0..i {
                let workflow_step_id: String = extract("id", steps.get(j).unwrap());
                let url = format!(
                    "/conversation/{id}/workflow/{workflow_id}/progress/{workflow_step_id}"
                );

                session
                    .put(&app, &url, json!({ "status": "done" }).to_string().into())
                    .await?;
            }
        }

        let url = format!("/conversation/{id}/workflow/{workflow_id}/stats");

        let (code, stats, _) = session.get(&app, &url).await?;
        let stats: WorkflowStats = serde_json::from_value(stats)?;
        assert_eq!(code, StatusCode::OK, "should get response");
        assert_eq!(
            stats.total_users, 10,
            "should get correct count of participatnts"
        );
        let step_stats = stats.step_stats;

        for (index, stats) in step_stats.iter().enumerate() {
            let count = stats.completed;
            assert_eq!(
                index as i32,
                9 - count,
                "should get the correct count for each step"
            );
        }

        Ok(())
    }

    #[test]
    fn should_default_time_zone_to_london() {
        assert_eq!(parse_time_zone(None).unwrap(), chrono_tz::Europe::London);
    }

    #[test]
    fn should_parse_an_iana_time_zone() {
        assert_eq!(
            parse_time_zone(Some("America/New_York")).unwrap(),
            chrono_tz::America::New_York
        );
    }

    #[test]
    fn should_reject_unknown_and_posix_time_zones() {
        for value in ["Not/Zone", "UTC+3", ""] {
            assert!(
                matches!(
                    parse_time_zone(Some(value)),
                    Err(ComhairleError::BadRequest(_))
                ),
                "{value:} should be rejected"
            );
        }
    }

    struct StepStartsSetup {
        app: crate::App,
        admin: UserSession,
        conversation_id: String,
        workflow_id: String,
        step_id: uuid::Uuid,
    }

    async fn step_starts_setup(pool: &PgPool) -> Result<StepStartsSetup, Box<dyn Error>> {
        let app = setup_server(Arc::new(test_state().db(pool.clone()).call()?)).await?;
        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;

        let (_, conversation, _) = admin.create_random_conversation(&app).await?;
        let conversation_id: String = extract("id", &conversation);
        let (_, workflow, _) = admin.create_random_workflow(&app, &conversation_id).await?;
        let workflow_id: String = extract("id", &workflow);
        let steps = admin
            .create_random_workflow_steps(&app, &conversation_id, &workflow_id, 1)
            .await?;
        let step_id: uuid::Uuid = extract("id", &steps[0]);

        Ok(StepStartsSetup {
            app,
            admin,
            conversation_id,
            workflow_id,
            step_id,
        })
    }

    /// Opens the step for a new participant, then backdates to `started_at`.
    async fn start_at(
        pool: &PgPool,
        step_id: uuid::Uuid,
        started_at: &str,
    ) -> Result<(), Box<dyn Error>> {
        let participant = users::create_guest_user(pool).await?;
        let mut conn = pool.acquire().await?;
        let activity = user_activity::start(&mut conn, participant.id, step_id).await?;
        sqlx::query("UPDATE user_activity SET started_at = $1 WHERE id = $2")
            .bind(started_at.parse::<DateTime<Utc>>()?)
            .bind(activity.id)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    fn starts_url(setup: &StepStartsSetup, query: &str) -> String {
        format!(
            "/conversation/{}/workflow/{}/starts_by_hour{query}",
            setup.conversation_id, setup.workflow_id
        )
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_count_step_starts_by_hour_in_london_by_default(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut setup = step_starts_setup(&pool).await?;
        start_at(&pool, setup.step_id, "2026-07-05T23:30:00Z").await?;

        let (status, body, _) = setup.admin.get(&setup.app, &starts_url(&setup, "")).await?;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, json!([{ "weekday": 1, "hour": 0, "count": 1 }]));

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_count_step_starts_in_the_requested_time_zone(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut setup = step_starts_setup(&pool).await?;
        start_at(&pool, setup.step_id, "2026-07-05T23:30:00Z").await?;

        let (_, utc, _) = setup
            .admin
            .get(&setup.app, &starts_url(&setup, "?time_zone=UTC"))
            .await?;
        let (_, new_york, _) = setup
            .admin
            .get(
                &setup.app,
                &starts_url(&setup, "?time_zone=America%2FNew_York"),
            )
            .await?;

        assert_eq!(utc, json!([{ "weekday": 7, "hour": 23, "count": 1 }]));
        assert_eq!(new_york, json!([{ "weekday": 7, "hour": 19, "count": 1 }]));

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_only_count_step_starts_since_query_time(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut setup = step_starts_setup(&pool).await?;
        start_at(&pool, setup.step_id, "2026-07-01T09:00:00Z").await?;
        start_at(&pool, setup.step_id, "2026-07-07T09:00:00Z").await?;

        let (_, body, _) = setup
            .admin
            .get(
                &setup.app,
                &starts_url(&setup, "?since=2026-07-06T00:00:00Z&time_zone=UTC"),
            )
            .await?;

        assert_eq!(body, json!([{ "weekday": 2, "hour": 9, "count": 1 }]));

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_forbid_a_participant_from_counting_step_starts(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let setup = step_starts_setup(&pool).await?;
        let mut participant = UserSession::new(
            "participant",
            crate::test_helpers::TEST_PASSWORD,
            "participant@example.com",
        );
        participant.signup(&setup.app).await?;

        let (status, _, _) = participant.get(&setup.app, &starts_url(&setup, "")).await?;

        assert_eq!(status, StatusCode::FORBIDDEN);

        Ok(())
    }
}
