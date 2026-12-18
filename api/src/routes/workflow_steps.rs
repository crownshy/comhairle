use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use aide::OperationIo;
use aide::axum::ApiRouter;
use aide::axum::routing::{delete_with, get_with, post_with, put_with};
use axum::Json;
use axum::body::Body;
use axum::extract::{FromRequestParts, Multipart, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::response::Response;
use hyper::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tracing::instrument;
use uuid::Uuid;

use super::auth::RequiredUser;
use crate::ComhairleState;
use crate::error::ComhairleError;
use crate::middleware::permissions::{PermissionRequirement, authorize as permission_middleware};
use crate::models::permissions::ConversationResource;
use crate::models::permissions::conversation::Action;
use crate::models::translations::{
    CollectTextContentIds, TextContentId, TranslationScope, get_text_content_with_translations,
    localize_translations,
};
use crate::models::workflow_step::{
    self, ActivationRule, CreateWorkflowStep, PartialWorkflowStep, WithToolConfig, setup_tool,
};
use crate::models::{self, conversation, demographics, user_participation};
use crate::routes::translations::LocaleExtractor;
use crate::routes::workflow_steps::dto::{
    ExImWorkflowStep, LocalizedWorkflowStepDto, LocalizedWorkflowStepWithProgressDto,
    WorkflowStepDto, WorkflowStepWithTranslationsDto,
};
use crate::routes::workflows::{SourcePathCtx, WorkflowPathCtx, WorkflowRouterContext};
use crate::tools::{ToolImportContext, ToolSetup};

#[derive(Deserialize, JsonSchema, Debug, Default)]
#[serde(rename_all = "camelCase")]
struct GetWorkflowStepsQuery {
    #[serde(default)]
    with_translations: bool,
    #[serde(default)]
    with_user_progress: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(untagged)]
pub enum WorkflowStepsListResponse {
    WithTranslations(Vec<WorkflowStepWithTranslationsDto>),
    WithUserProgress(Vec<LocalizedWorkflowStepWithProgressDto>),
    Localized(Vec<LocalizedWorkflowStepDto>),
}

pub mod dto;

/// Path extractor that reliably retrieves `:workflow_id` and `:workflow_step_id` from routes nested
/// under either:
/// - `/conversations/:conversation_id/workflow/:workflow_id/workflow_step/:workflow_step_id/...`
/// - `/conversations/:conversation_id/events/:event_id/workflows/:workflow_id/workflow_steps/:workflow_step_id/...`
///
/// Intended to be used alongside [`SourcePathCtx`], which handles the
/// `conversation_id` / `event_id` portion of the same routes.
///
/// # Errors
///
/// Returns [`ComhairleError::BadRequest`] if `workflow_id` or `workflow_stpe_id` are absent from the
/// path, which should only occur if this extractor is used on a route that does
/// not include the `:workflow_id` segment.
#[derive(Debug, Clone, OperationIo)]
struct WorkflowStepPathCtx {
    workflow_id: Uuid,
    workflow_step_id: Uuid,
}

impl FromRequestParts<Arc<ComhairleState>> for WorkflowStepPathCtx {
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
        let workflow_step_id = params
            .get("workflow_step_id")
            .cloned()
            .ok_or_else(|| ComhairleError::BadRequest("Missing workflow_step_id".into()))?;

        Ok(Self {
            workflow_id,
            workflow_step_id,
        })
    }
}

#[derive(Debug, Deserialize, Serialize, Clone, JsonSchema)]
pub struct CreateWorkflowStepRequest {
    pub name: String,
    pub step_order: i32,
    pub activation_rule: ActivationRule,
    pub description: String,
    pub is_offline: bool,
    pub tool_setup: ToolSetup,
    pub required: bool,
}

/// Create workflow handler
#[instrument(err(Debug), skip(state))]
async fn create_workflow_step(
    State(state): State<Arc<ComhairleState>>,
    SourcePathCtx {
        conversation_id,
        event_id: _,
    }: SourcePathCtx,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
    Json(payload): Json<CreateWorkflowStepRequest>,
) -> Result<(StatusCode, Json<WorkflowStepDto>), ComhairleError> {
    let conversation = models::conversation::get_by_id(&state.db, &conversation_id).await?;

    let mut transaction = state.db.begin().await?;
    let preview_tool_config = setup_tool(
        &payload.tool_setup,
        &state,
        &mut transaction,
        TranslationScope::Conversation(conversation_id),
        &conversation.primary_locale,
    )
    .await?;

    let new_step = CreateWorkflowStep {
        name: payload.name,
        description: payload.description,
        tool_config: preview_tool_config,
        step_order: payload.step_order,
        activation_rule: payload.activation_rule,
        is_offline: payload.is_offline,
        required: payload.required,
        can_revisit: None,
        request_user_share_permission: None,
        data_protocol: None,
    };

    let workflow_step = workflow_step::create_in_transaction(
        &state,
        &mut transaction,
        &new_step,
        workflow_id,
        &conversation.primary_locale,
        conversation.is_live,
        conversation.organization_id,
    )
    .await?;
    transaction.commit().await?;
    let workflow_step = workflow_step.into();
    Ok((StatusCode::CREATED, Json(workflow_step)))
}

/// Checks demographic references in whichever tool configs an update replaces.
async fn validate_update_references(
    state: &Arc<ComhairleState>,
    organization_id: Option<Uuid>,
    update: &PartialWorkflowStep,
) -> Result<(), ComhairleError> {
    let configs = [
        update.tool_config.as_ref(),
        update.preview_tool_config.as_ref(),
    ];
    let mut conn = state.db.acquire().await?;
    for config in configs.into_iter().flatten() {
        demographics::steps::validate_tool_config(&mut conn, organization_id, config).await?;
    }
    Ok(())
}

/// Update workflow handler
#[instrument(err(Debug), skip(state))]
async fn update_workflow_step(
    State(state): State<Arc<ComhairleState>>,
    SourcePathCtx {
        conversation_id,
        event_id: _,
    }: SourcePathCtx,
    WorkflowStepPathCtx {
        workflow_id,
        workflow_step_id,
    }: WorkflowStepPathCtx,
    Json(mut workflow): Json<PartialWorkflowStep>,
) -> Result<(StatusCode, Json<WorkflowStepDto>), ComhairleError> {
    let conversation = models::conversation::get_by_id(&state.db, &conversation_id).await?;
    validate_update_references(&state, conversation.organization_id, &workflow).await?;
    if let Some(live_tool_config) = workflow.tool_config.take() {
        workflow.tool_config =
            Some(demographics::steps::freeze_tool_config(&state.db, live_tool_config).await?);
    }
    let workflow = workflow_step::update(&state.db, &workflow_step_id, &workflow_id, &workflow)
        .await?
        .into();
    Ok((StatusCode::OK, Json(workflow)))
}

fn collect_tool_config_text_content_ids<T: WithToolConfig>(steps: &[T]) -> Vec<TextContentId> {
    let mut ids = HashSet::new();
    for step in steps {
        if let Some(tool_config) = step.tool_config() {
            tool_config.collect_text_content_ids(&mut ids);
        }
        step.preview_tool_config()
            .collect_text_content_ids(&mut ids);
    }
    ids.into_iter().collect()
}

/// List workflows handler
#[instrument(err(Debug), skip(state))]
async fn list_workflows_step(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    SourcePathCtx {
        conversation_id,
        event_id: _,
    }: SourcePathCtx,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
    Query(query): Query<GetWorkflowStepsQuery>,
    LocaleExtractor(locale): LocaleExtractor,
) -> Result<(StatusCode, Json<WorkflowStepsListResponse>), ComhairleError> {
    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;
    let can_read = models::permissions::can_perform_action(
        &state,
        &conversation_id,
        Action::Read,
        &user.id,
        Some(&conversation.owner_id),
    )
    .await?;
    let can_edit = models::permissions::can_perform_action(
        &state,
        &conversation_id,
        Action::Update,
        &user.id,
        Some(&conversation.owner_id),
    )
    .await?;
    if !can_read {
        user_participation::get(&state.db, &user.id, &workflow_id)
            .await
            .map_err(|_| ComhairleError::UserIsNotParticipatingInTheConversation)?;
    }

    let should_return_with_translations = query.with_translations && can_read;

    if should_return_with_translations {
        let steps = workflow_step::list_with_translations(&state.db, &workflow_id, &locale).await?;

        let text_content_ids = collect_tool_config_text_content_ids(&steps);
        let config_translations_map = get_text_content_with_translations(
            &state.db,
            text_content_ids.into_iter().collect::<Vec<_>>(),
        )
        .await?;

        let steps_with_full_translations = steps
            .into_iter()
            .map(|step| step.into_dto(&config_translations_map, &locale))
            .collect();

        Ok((
            StatusCode::OK,
            Json(WorkflowStepsListResponse::WithTranslations(
                steps_with_full_translations,
            )),
        ))
    } else if query.with_user_progress {
        let steps_with_progress =
            workflow_step::list_localized_with_progress(&state.db, &workflow_id, &locale, &user.id)
                .await?;

        let text_content_ids = collect_tool_config_text_content_ids(&steps_with_progress);
        let config_translations_map = localize_translations(
            &state.db,
            &text_content_ids.into_iter().collect::<Vec<_>>(),
            &locale,
        )
        .await?;

        let steps_with_progress = steps_with_progress
            .into_iter()
            .map(|step| step.into_dto(&config_translations_map))
            .collect();

        Ok((
            StatusCode::OK,
            Json(WorkflowStepsListResponse::WithUserProgress(
                steps_with_progress,
            )),
        ))
    } else {
        let mut workflow_steps =
            workflow_step::list_localized(&state.db, &workflow_id, &locale).await?;
        if !can_edit {
            for workflow_step in workflow_steps.iter_mut() {
                workflow_step.sanatize();
            }
        }

        let text_content_ids = collect_tool_config_text_content_ids(&workflow_steps);
        let config_translations_map = localize_translations(
            &state.db,
            &text_content_ids.into_iter().collect::<Vec<_>>(),
            &locale,
        )
        .await?;

        let workflow_steps = workflow_steps
            .into_iter()
            .map(|step| step.into_dto(&config_translations_map))
            .collect();

        Ok((
            StatusCode::OK,
            Json(WorkflowStepsListResponse::Localized(workflow_steps)),
        ))
    }
}

/// Get a specific workflow
#[instrument(err(Debug), skip(state))]
async fn get_workflow_step(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    SourcePathCtx {
        conversation_id,
        event_id: _,
    }: SourcePathCtx,
    WorkflowStepPathCtx {
        workflow_id: _,
        workflow_step_id,
    }: WorkflowStepPathCtx,
    LocaleExtractor(locale): LocaleExtractor,
) -> Result<(StatusCode, Json<LocalizedWorkflowStepDto>), ComhairleError> {
    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;

    let can_edit = models::permissions::can_perform_action(
        &state,
        &conversation_id,
        Action::Update,
        &user.id,
        Some(&conversation.owner_id),
    )
    .await?;

    let mut workflow_step =
        workflow_step::get_localised_by_id(&state.db, &workflow_step_id, &locale).await?;

    if !can_edit {
        workflow_step.sanatize();
    }

    // Resolve translations for tool_config
    let mut text_content_ids = HashSet::new();
    if let Some(config) = &workflow_step.tool_config {
        config.collect_text_content_ids(&mut text_content_ids);
    }
    workflow_step
        .preview_tool_config
        .collect_text_content_ids(&mut text_content_ids);

    let config_translations_map = localize_translations(
        &state.db,
        &text_content_ids.into_iter().collect::<Vec<_>>(),
        &locale,
    )
    .await?;

    let workflow_step = workflow_step.into_dto(&config_translations_map);

    Ok((StatusCode::OK, Json(workflow_step)))
}

/// Delete a specific workflow
#[instrument(err(Debug), skip(state))]
async fn delete_workflow_step(
    State(state): State<Arc<ComhairleState>>,
    WorkflowStepPathCtx {
        workflow_id: _,
        workflow_step_id,
    }: WorkflowStepPathCtx,
) -> Result<(StatusCode, Json<WorkflowStepDto>), ComhairleError> {
    let workflow = workflow_step::delete(&state, &workflow_step_id)
        .await?
        .into();
    Ok((StatusCode::OK, Json(workflow)))
}

/// Export a specific workflow to JSON
#[instrument(err(Debug), skip(state))]
async fn export_workflow_step(
    State(state): State<Arc<ComhairleState>>,
    SourcePathCtx {
        conversation_id,
        event_id: _,
    }: SourcePathCtx,
    WorkflowStepPathCtx {
        workflow_id: _,
        workflow_step_id,
    }: WorkflowStepPathCtx,
) -> Result<Response, ComhairleError> {
    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;
    let workflow_step = workflow_step::get_localised_by_id(
        &state.db,
        &workflow_step_id,
        &conversation.primary_locale,
    )
    .await?;

    let tool_config = workflow_step
        .tool_config
        .unwrap_or(workflow_step.preview_tool_config);
    let tool_config_export = tool_config.export_tool(&state).await?;

    let content_disposition = HeaderValue::from_str(&format!(
        "attachment; filename=\"workflow-step-{}.json\"",
        workflow_step.name.replace(char::is_whitespace, "-"),
    ))?;

    let export_step = ExImWorkflowStep {
        format_version: ExImWorkflowStep::CURRENT_FORMAT_VERSION,
        primary_locale: conversation.primary_locale,
        name: workflow_step.name,
        activation_rule: workflow_step.activation_rule,
        description: workflow_step.description,
        is_offline: workflow_step.is_offline,
        required: workflow_step.required,
        can_revisit: workflow_step.can_revisit,
        preview_tool_config: tool_config_export,
        request_user_share_permission: workflow_step.request_user_share_permission,
        data_protocol: workflow_step.data_protocol,
    };

    let bytes = serde_json::to_vec(&export_step)?;
    let response = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/json")
        .header(CONTENT_DISPOSITION, content_disposition)
        .body(Body::from(bytes))?;

    Ok(response)
}

/// Export a specific workflow to JSON
#[instrument(err(Debug), skip(state))]
async fn import_workflow_step(
    State(state): State<Arc<ComhairleState>>,
    SourcePathCtx {
        conversation_id,
        event_id: _,
    }: SourcePathCtx,
    WorkflowPathCtx { workflow_id }: WorkflowPathCtx,
    mut form_data: Multipart,
) -> Result<(StatusCode, Json<WorkflowStepDto>), ComhairleError> {
    let bytes = match form_data.next_field().await? {
        Some(field) => field.bytes().await?,
        None => return Err(ComhairleError::BadRequest("Missing form field".to_string())),
    };
    if form_data.next_field().await?.is_some() {
        return Err(ComhairleError::BadRequest(
            "Only one file import allowed".to_string(),
        ));
    }

    let export = ExImWorkflowStep::parse(&bytes)?;

    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;
    let existing_steps = workflow_step::list(&state.db, &workflow_id).await?;
    let mut transaction = state.db.begin().await?;
    let tool_config = {
        let mut import_context = ToolImportContext {
            conversation_id,
            primary_locale: &conversation.primary_locale,
            db: &mut transaction,
        };
        export
            .preview_tool_config
            .import_tool(&state, &mut import_context)
            .await?
    };

    let new_step = CreateWorkflowStep {
        name: export.name,
        description: export.description,
        tool_config,
        step_order: existing_steps.len() as i32 + 1,
        activation_rule: export.activation_rule,
        is_offline: export.is_offline,
        required: export.required,
        can_revisit: Some(export.can_revisit),
        request_user_share_permission: Some(export.request_user_share_permission),
        data_protocol: export.data_protocol,
    };

    let workflow_step = workflow_step::create_in_transaction(
        &state,
        &mut transaction,
        &new_step,
        workflow_id,
        &conversation.primary_locale,
        conversation.is_live,
        conversation.organization_id,
    )
    .await?;
    transaction.commit().await?;

    Ok((StatusCode::CREATED, Json(workflow_step.into())))
}

pub fn router(ctx: WorkflowRouterContext) -> ApiRouter<Arc<ComhairleState>> {
    ApiRouter::new()
        .api_route(
            "/",
            post_with(create_workflow_step, |op| {
                op.id(&format!("Create{ctx}WorkflowStep"))
                    .tag("Workflow step")
                    .summary("Create a new workflow step")
                    .security_requirement("JWT")
                    .response::<201, Json<WorkflowStepDto>>()
            })
            .route_layer(from_fn_with_state(
                PermissionRequirement::<ConversationResource>::new(Action::Update),
                permission_middleware::<ConversationResource>,
            )),
        )
        .api_route(
            "/",
            get_with(list_workflows_step, |op| {
                op.id(&format!("List{ctx}WorkflowSteps"))
                    .tag("Workflow step")
                    .summary("List workflow steps.")
                    .description(
                        "
List the workflow steps associated with this workflow.\n
Use query param withTranslations=true to get the translation data for each step.\n
Use query param withUserProgress=true to get the active user's progress status for each step.",
                    )
                    .security_requirement("JWT")
                    .response::<200, Json<WorkflowStepsListResponse>>()
            }),
        )
        .api_route(
            "/{workflow_step_id}",
            get_with(get_workflow_step, |op| {
                op.id(&format!("Get{ctx}WorkflowStep"))
                    .tag("Workflow step")
                    .summary("Get the specified workflow step")
                    .security_requirement("JWT")
                    .response::<200, Json<LocalizedWorkflowStepDto>>()
            }),
        )
        .api_route(
            "/{workflow_step_id}",
            put_with(update_workflow_step, |op| {
                op.id(&format!("Update{ctx}WorkflowStep"))
                    .tag("Workflow step")
                    .summary("Update the specified workflow step")
                    .security_requirement("JWT")
                    .response::<200, Json<WorkflowStepDto>>()
            })
            .route_layer(from_fn_with_state(
                PermissionRequirement::<ConversationResource>::new(Action::Update),
                permission_middleware::<ConversationResource>,
            )),
        )
        .api_route(
            "/{workflow_step_id}",
            delete_with(delete_workflow_step, |op| {
                op.id(&format!("Delete{ctx}WorkflowStep"))
                    .tag("Workflow step")
                    .summary("Delete the specified workflow step")
                    .security_requirement("JWT")
                    .response::<200, Json<WorkflowStepDto>>()
            })
            .route_layer(from_fn_with_state(
                PermissionRequirement::<ConversationResource>::new(Action::Update),
                permission_middleware::<ConversationResource>,
            )),
        )
        .api_route(
            "/{workflow_step_id}/export",
            get_with(export_workflow_step, |op| {
                op.id(&format!("Export{ctx}WorkflowStep"))
                    .tag("Workflow step")
                    .summary("Export a workflow step to JSON")
                    .description("Export a workflow step to JSON")
                    .security_requirement("JWT")
                    .response::<200, Json<ExImWorkflowStep>>()
            })
            .route_layer(from_fn_with_state(
                PermissionRequirement::<ConversationResource>::new(Action::Update),
                permission_middleware::<ConversationResource>,
            )),
        )
        .api_route(
            "/import",
            post_with(import_workflow_step, |op| {
                op.tag("Workflow step")
                    .summary("Import a workflow step from exported JSON file")
                    .description(
                        "This endpoint requires multipart/form-data.\
                        Generated API clients may not support file uploads.\
                        Use FormData and a raw HTTP request.",
                    )
                    .security_requirement("JWT")
                    .response::<201, Json<WorkflowStepDto>>()
            })
            .route_layer(from_fn_with_state(
                PermissionRequirement::<ConversationResource>::new(Action::Update),
                permission_middleware::<ConversationResource>,
            )),
        )
}

#[cfg(test)]
mod tests {

    use std::collections::HashMap;
    use std::error::Error;
    use std::sync::Arc;

    use axum::http::StatusCode;
    use serde_json::json;
    use sqlx::PgPool;

    use crate::models::model_test_helpers::{
        get_random_conversation_id, setup_default_app_and_session,
    };
    use crate::routes::events::dto::EventDto;
    use crate::routes::workflow_steps::dto::{LocalizedWorkflowStepDto, WorkflowStepDto};
    use crate::routes::workflows::dto::WorkflowDto;
    use crate::setup_server;
    use crate::test_helpers::{
        UserSession, extract, learn_tool_config, polis_tool_config, test_state,
        thinking_space_tool_config,
    };

    /// Sets the `COMHAIRLE_LOCALE` cookie on the session so subsequent
    /// requests resolve translations for `locale` instead of the default `en`.
    fn set_locale(session: &mut UserSession, locale: &str) {
        session.cookies.get_or_insert_with(HashMap::new).insert(
            "COMHAIRLE_LOCALE".to_string(),
            format!("COMHAIRLE_LOCALE={locale}"),
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_create_a_workflow_step(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;

        let conversation_id: String = extract("id", &conversation);

        let (_, workflow, _) = session
            .create_random_workflow(&app, &conversation_id)
            .await?;

        let workflow_id: String = extract("id", &workflow);
        let (status, _workflow_step, _) = session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
                json!({
                "name": "Workflow step",
                "step_order": 2,
                "activation_rule" : "manual",
                "description": "A manually retired polis workflow step",
                "is_offline": false,
                "required":true,
                "tool_setup": {
                    "type": "polis",
                    "topic": "topic"
                }})
                .to_string()
                .into(),
            )
            .await?;
        assert_eq!(status, StatusCode::CREATED, "should have been created");
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_create_workflow_step_for_an_event_workflow(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, event, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(event)?;
        let (_, workflow, _) = session
            .create_random_event_workflow(&app, &conversation_id.to_string(), &event.id.to_string())
            .await?;
        let workflow: WorkflowDto = serde_json::from_value(workflow)?;

        let (_, workflow_step, _) = session
            .post(
                &app,
                &format!(
                    "/conversation/{}/events/{}/workflows/{}/workflow_steps",
                    conversation_id, event.id, workflow.id
                ),
                json!({
                "name": "Workflow step",
                "step_order": 2,
                "activation_rule" : "manual",
                "description": "A manually retired polis workflow step",
                "is_offline": false,
                "required":true,
                "tool_setup": {
                    "type": "polis",
                    "topic": "topic"
                }})
                .to_string()
                .into(),
            )
            .await?;
        let workflow_step: WorkflowStepDto = serde_json::from_value(workflow_step)?;

        assert_eq!(
            workflow_step.workflow_id, workflow.id,
            "incorrect workflow_id"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_list_workflow_steps(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;

        let conversation_id: String = extract("id", &conversation);

        let (_, workflow, _) = session
            .create_random_workflow(&app, &conversation_id)
            .await?;

        let workflow_id: String = extract("id", &workflow);

        session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
                json!({
                "name": "Polis Workflow step",
                "step_order": 1,
                "activation_rule" : "manual",
                "description": "A manually retired polis workflow step",
                "is_offline": false,
                "required":true,
                "tool_setup": polis_tool_config()})
                .to_string()
                .into(),
            )
            .await?;

        session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
                json!({
                    "name": "Learn Workflow Step",
                    "step_order": 2,
                    "activation_rule" : "manual",
                    "description": "A manually retired learnworkflow step",
                    "required":true,
                    "is_offline": false,
                    "tool_setup": learn_tool_config()
                })
                .to_string()
                .into(),
            )
            .await?;

        let (status, workflows, _) = session
            .get(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
            )
            .await?;

        assert_eq!(status, StatusCode::OK, "should be fine");

        let workflows: Vec<serde_json::Value> = serde_json::from_value(workflows)?;
        assert_eq!(workflows.len(), 2, "Should have two workflows");

        let workflow_1_return_name: String = extract("name", workflows.first().unwrap());
        let workflow_2_return_name: String = extract("name", workflows.get(1).unwrap());

        assert_eq!(
            "Polis Workflow step", workflow_1_return_name,
            "First workflow step should have the right name"
        );
        assert_eq!(
            "Learn Workflow Step", workflow_2_return_name,
            "Second workflow step should have the right name"
        );
        Ok(())
    }

    /// Covers the round trip that
    /// `workflow_step::list_with_translations` plus the route's separate
    /// tool_config translation batching are jointly responsible for: a step's
    /// own fields (`name`/`description`) *and* a nested tool_config field
    /// (`ThinkingSpaceToolConfig::topic`) must both resolve to a requested
    /// non-primary locale when a translation exists for it.
    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_resolve_step_and_tool_config_translations_for_requested_locale(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let (_, conversation, _) = session
            .create_conversation(
                &app,
                json!({
                    "title": "Translations bench",
                    "short_description": "bench",
                    "description": "bench",
                    "image_url": "https://fakeimg.pl/1000x600",
                    "tags": [],
                    "is_public": true,
                    "is_live": true,
                    "is_invite_only": false,
                    "primary_locale": "en",
                    "supported_languages": ["en", "fr"]
                }),
            )
            .await?;
        let conversation_id: String = extract("id", &conversation);

        let (_, workflow, _) = session
            .create_random_workflow(&app, &conversation_id)
            .await?;
        let workflow_id: String = extract("id", &workflow);

        session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
                json!({
                    "name": "Original name",
                    "step_order": 1,
                    "activation_rule": "manual",
                    "description": "Original description",
                    "is_offline": false,
                    "required": true,
                    "tool_setup": thinking_space_tool_config()
                })
                .to_string()
                .into(),
            )
            .await?;

        let list_url = format!(
            "/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step?withTranslations=true"
        );

        let (status, steps, _) = session.get(&app, &list_url).await?;
        assert_eq!(status, StatusCode::OK, "should list with translations");
        let step = steps.as_array().unwrap().first().unwrap();

        let name_id: String = extract("id", &step["translations"]["name"]["textContent"]);
        let description_id: String =
            extract("id", &step["translations"]["description"]["textContent"]);
        let topic_id: String = extract(
            "id",
            &step["toolConfig"]["topic"]["translations"]["textContent"],
        );

        for (text_content_id, content) in [
            (&name_id, "Nom traduit"),
            (&description_id, "Description traduite"),
            (&topic_id, "Sujet traduit"),
        ] {
            let (status, _, _) = session
                .post(
                    &app,
                    &format!("/translations/{text_content_id}/fr"),
                    json!({ "content": content }).to_string().into(),
                )
                .await?;
            assert_eq!(status, StatusCode::CREATED, "should create fr translation");
        }

        set_locale(&mut session, "fr");

        let (status, steps, _) = session.get(&app, &list_url).await?;
        assert_eq!(status, StatusCode::OK, "should list with fr translations");
        let step = steps.as_array().unwrap().first().unwrap();

        assert_eq!(
            step["name"], "Nom traduit",
            "step name should resolve to the fr translation"
        );
        assert_eq!(
            step["description"], "Description traduite",
            "step description should resolve to the fr translation"
        );
        assert_eq!(
            step["toolConfig"]["topic"]["localized"], "Sujet traduit",
            "tool_config topic should resolve to the fr translation"
        );

        Ok(())
    }

    /// Mirror of the happy-path test above, but no `fr` translation is ever
    /// created for `description` or the tool_config `topic`. Both must fall
    /// back to the primary-locale content rather than coming back empty.
    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_fall_back_to_primary_locale_when_translation_missing(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let (_, conversation, _) = session
            .create_conversation(
                &app,
                json!({
                    "title": "Translations fallback bench",
                    "short_description": "bench",
                    "description": "bench",
                    "image_url": "https://fakeimg.pl/1000x600",
                    "tags": [],
                    "is_public": true,
                    "is_live": true,
                    "is_invite_only": false,
                    "primary_locale": "en",
                    "supported_languages": ["en", "fr"]
                }),
            )
            .await?;
        let conversation_id: String = extract("id", &conversation);

        let (_, workflow, _) = session
            .create_random_workflow(&app, &conversation_id)
            .await?;
        let workflow_id: String = extract("id", &workflow);

        session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
                json!({
                    "name": "Original name",
                    "step_order": 1,
                    "activation_rule": "manual",
                    "description": "Original description",
                    "is_offline": false,
                    "required": true,
                    "tool_setup": thinking_space_tool_config()
                })
                .to_string()
                .into(),
            )
            .await?;

        let list_url = format!(
            "/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step?withTranslations=true"
        );

        let (status, steps, _) = session.get(&app, &list_url).await?;
        assert_eq!(status, StatusCode::OK, "should list with translations");
        let step = steps.as_array().unwrap().first().unwrap();

        let name_id: String = extract("id", &step["translations"]["name"]["textContent"]);

        // Only `name` gets an `fr` translation; description and tool_config
        // topic are deliberately left untranslated.
        let (status, _, _) = session
            .post(
                &app,
                &format!("/translations/{name_id}/fr"),
                json!({ "content": "Nom traduit" }).to_string().into(),
            )
            .await?;
        assert_eq!(status, StatusCode::CREATED, "should create fr translation");

        set_locale(&mut session, "fr");

        let (status, steps, _) = session.get(&app, &list_url).await?;
        assert_eq!(status, StatusCode::OK, "should list with fr translations");
        let step = steps.as_array().unwrap().first().unwrap();

        assert_eq!(
            step["name"], "Nom traduit",
            "step name should resolve to the fr translation"
        );
        assert_eq!(
            step["description"], "Original description",
            "step description should fall back to the primary locale"
        );
        assert_eq!(
            step["toolConfig"]["topic"]["localized"], "test topic",
            "tool_config topic should fall back to the primary locale"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_be_able_to_retreive_workflow_step(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;

        let conversation_id: String = extract("id", &conversation);

        let (_, workflow, _) = session
            .create_random_workflow(&app, &conversation_id)
            .await?;

        let workflow_id: String = extract("id", &workflow);

        session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
                json!({
                "name": "Polis Workflow Step",
                "step_order": 1,
                "activation_rule" : "manual",
                "description": "A manually retired polis workflow step",
                "required":true,
                "is_offline": false,
                "tool_setup": polis_tool_config()})
                .to_string()
                .into(),
            )
            .await?;

        let (_, workflow_step, _) = session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
                json!({
                "name": "Learn Workflow Step",
                "step_order": 2,
                "activation_rule" : "manual",
                "required":true,
                "description": "A manually retired learnworkflow step",
                "is_offline": false,
                "tool_setup": learn_tool_config()})
                .to_string()
                .into(),
            )
            .await?;

        let id: String = extract("id", &workflow_step);

        let (status, workflow, _) = session
            .get(
                &app,
                &format!(
                    "/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step/{id}"
                ),
            )
            .await?;

        assert_eq!(status, StatusCode::OK, "should be fine");

        let workflow_return_name: String = extract("name", &workflow);

        assert_eq!(
            "Learn Workflow Step", workflow_return_name,
            "should get back the right workflow_step"
        );
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn should_get_workflow_step_for_an_event_workflow(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, event, _) = session
            .create_random_event(&app, &conversation_id.to_string())
            .await?;
        let event: EventDto = serde_json::from_value(event)?;
        let (_, workflow, _) = session
            .create_random_event_workflow(&app, &conversation_id.to_string(), &event.id.to_string())
            .await?;
        let workflow: WorkflowDto = serde_json::from_value(workflow)?;
        let (_, new_workflow_step, _) = session
            .create_random_event_workflow_step(
                &app,
                &conversation_id.to_string(),
                &event.id.to_string(),
                &workflow.id.to_string(),
            )
            .await?;
        let new_workflow_step: WorkflowStepDto = serde_json::from_value(new_workflow_step)?;

        let (_, workflow_step, _) = session
            .get(
                &app,
                &format!(
                    "/conversation/{}/events/{}/workflows/{}/workflow_steps/{}",
                    conversation_id, event.id, workflow.id, new_workflow_step.id
                ),
            )
            .await?;
        let workflow_step: LocalizedWorkflowStepDto = serde_json::from_value(workflow_step)?;

        assert_eq!(
            workflow_step.id, new_workflow_step.id,
            "incorrect workflow_id"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn workflow_steps_should_reorder_when_a_step_is_deleted(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, unlaunched_conversation, _) =
            session.create_random_unlaunched_conversation(&app).await?;
        let (_, launched_conversation, _) = session.create_random_conversation(&app).await?;

        for (conversation, expected_status) in [
            (unlaunched_conversation, StatusCode::OK),
            (launched_conversation, StatusCode::OK),
        ] {
            let conversation_id: String = extract("id", &conversation);

            let (_, workflow, _) = session
                .create_random_workflow(&app, &conversation_id)
                .await?;

            let workflow_id: String = extract("id", &workflow);

            let url =
                format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step");

            let mut workflow_steps: Vec<serde_json::Value> = vec![];
            for no in 0..10 {
                let (_, step, _) = session
                    .post(
                        &app,
                        &url,
                        json!({
                        "name": format!("{no}"),
                        "step_order": no+1,
                        "activation_rule" : "manual",
                        "description": "A manually retired polis workflow step",
                        "required":true,
                        "is_offline": false,
                        "tool_setup": learn_tool_config()})
                        .to_string()
                        .into(),
                    )
                    .await
                    .expect("Workflow step to be created");
                workflow_steps.push(step);
            }

            let delete_id: String = extract("id", workflow_steps.get(4).unwrap());

            let (status, _, _) = session
                .delete(
                    &app,
                    &format!(
                        "/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step/{delete_id}"
                    ),
                )
                .await?;

            assert_eq!(
                status, expected_status,
                "should get the correct response for the conversation"
            );

            let (_, steps, _) = session
                .get(
                    &app,
                    &format!(
                        "/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"
                    ),
                )
                .await?;

            let steps: Vec<LocalizedWorkflowStepDto> = serde_json::from_value(steps).unwrap();
            if status.is_success() {
                assert_eq!(steps.len(), 9, "should get the correct number of steps");

                let orders: Vec<i32> = steps.iter().map(|s| s.step_order).collect();
                let names: Vec<String> = steps.iter().map(|s| s.name.clone()).collect();

                assert_eq!(
                    orders,
                    [1, 2, 3, 4, 5, 6, 7, 8, 9],
                    "should get back the correct orders"
                );
                assert_eq!(
                    names,
                    ["0", "1", "2", "3", "5", "6", "7", "8", "9"],
                    "should get back the correct names"
                );
            } else {
                assert_eq!(steps.len(), 10, "should get the correct number of steps");
            }
        }

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn workflow_steps_should_return_in_correct_order(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;

        let conversation_id: String = extract("id", &conversation);

        let (_, workflow, _) = session
            .create_random_workflow(&app, &conversation_id)
            .await?;

        let workflow_id: String = extract("id", &workflow);

        let url = format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step");

        let mut workflow_steps: Vec<serde_json::Value> = vec![];
        for no in (0..10).rev() {
            let (_status, step, _) = session
                .post(
                    &app,
                    &url,
                    json!({
                    "name": format!("{no}"),
                    "step_order": no+1,
                    "activation_rule" : "manual",
                    "required":true,
                    "description": "A manually retired polis workflow step",
                    "is_offline": false,
                    "tool_setup": learn_tool_config()})
                    .to_string()
                    .into(),
                )
                .await
                .expect("Workflow step to be created");
            workflow_steps.push(step);
        }

        let (_, steps, _) = session
            .get(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
            )
            .await?;

        let steps: Vec<LocalizedWorkflowStepDto> = serde_json::from_value(steps).unwrap();

        let orders: Vec<i32> = steps.iter().map(|s| s.step_order).collect();

        assert_eq!(
            orders,
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
            "should get back the correct orders"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn workflow_steps_should_update_their_order_when_a_new_one_is_inserted(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;

        let conversation_id: String = extract("id", &conversation);

        let (_, workflow, _) = session
            .create_random_workflow(&app, &conversation_id)
            .await?;

        let workflow_id: String = extract("id", &workflow);

        session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
                json!({
                "name": "Polis Workflow Step",
                "step_order": 1,
                "activation_rule" : "manual",
                "required":true,
                "description": "A manually retired polis workflow step",
                "is_offline": false,
                "tool_setup": learn_tool_config()})
                .to_string()
                .into(),
            )
            .await?;

        session
            .post(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
                json!({
                "name": "Learn Workflow Step",
                "step_order": 1,
                "activation_rule" : "manual",
                "description": "A manually retired learnworkflow step",
                "is_offline": false,
                "required":true,
                "tool_setup": learn_tool_config()})
                .to_string()
                .into(),
            )
            .await?;

        let (_, workflows, _) = session
            .get(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
            )
            .await?;

        let workflows: Vec<LocalizedWorkflowStepDto> = serde_json::from_value(workflows)?;

        let first_name = workflows.first().unwrap().name.clone();
        let first_order: i32 = workflows.first().unwrap().step_order;
        let seccond_name: String = workflows.get(1).unwrap().name.clone();
        let seccond_order: i32 = workflows.get(1).unwrap().step_order;

        assert_eq!(
            first_name, "Learn Workflow Step",
            "Should correctly get the first step"
        );
        assert_eq!(first_order, 1, "Should correctly get the first step order");

        assert_eq!(
            seccond_name, "Polis Workflow Step",
            "Should correctly get the first step"
        );
        assert_eq!(
            seccond_order, 2,
            "Should correctly get the seccond step order"
        );
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    fn workflow_steps_should_rearange_properly_when_one_is_moved(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let state = test_state().db(pool).call()?;
        let app = setup_server(Arc::new(state)).await?;

        let mut session = UserSession::new_admin();

        session.signup(&app).await?;

        let (_, conversation, _) = session.create_random_conversation(&app).await?;

        let conversation_id: String = extract("id", &conversation);

        let (_, workflow, _) = session
            .create_random_workflow(&app, &conversation_id)
            .await?;

        let workflow_id: String = extract("id", &workflow);

        let url = format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step");

        let mut workflow_steps: Vec<serde_json::Value> = vec![];
        // Create a bunch of steps
        for no in 0..10 {
            let (_, step, _) = session
                .post(
                    &app,
                    &url,
                    json!({
                    "name": format!("{}", no+1),
                    "step_order": no+1,
                    "activation_rule" : "manual",
                    "description": "A manually retired polis workflow step",
                    "required":true,
                    "is_offline": false,
                    "tool_setup": learn_tool_config()})
                    .to_string()
                    .into(),
                )
                .await
                .expect("Workflow step to be created");
            workflow_steps.push(step);
        }

        // Update the fifth step to be the 7th
        let step_to_update = workflow_steps.first().expect("the 4th step to exisit");
        let update_id: String = extract("id", step_to_update);

        let (status, _new_step, _) = session
            .put(
                &app,
                &format!("{url}/{update_id}"),
                json!({
                    "step_order" : 9
                })
                .to_string()
                .into(),
            )
            .await?;

        assert_eq!(status, StatusCode::OK, "Update should have been on");

        // get the steps
        let (_, steps, _) = session
            .get(
                &app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
            )
            .await?;

        let steps: Vec<LocalizedWorkflowStepDto> = serde_json::from_value(steps).unwrap();

        let orders: Vec<i32> = steps.iter().map(|s| s.step_order).collect();

        let names: Vec<String> = steps.iter().map(|s| s.name.clone()).collect();

        assert_eq!(
            orders,
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
            "should get back the correct orders"
        );

        assert_eq!(
            names,
            ["2", "3", "4", "5", "6", "7", "8", "9", "1", "10"],
            "should get back the correct names"
        );
        Ok(())
    }

    mod tool_config_sanitizing {
        use std::error::Error;
        use std::sync::Arc;

        use axum::body::Body;
        use axum::http::StatusCode;
        use serde_json::json;
        use sqlx::PgPool;
        use strum::IntoEnumIterator;
        use uuid::Uuid;

        use crate::models::model_test_helpers::get_random_conversation_id;
        use crate::models::permissions::conversation::Role;
        use crate::models::permissions::{self, ActorId, GrantRoleRequest, PermissionRole};
        use crate::models::workflow_step::{self, ActivationRule, CreateWorkflowStep};
        use crate::routes::workflows::dto::WorkflowDto;
        use crate::test_helpers::{TEST_PASSWORD, UserSession, test_state};
        use crate::tools::{ToolConfig, ToolConfigSanitize};
        use crate::{ComhairleState, setup_server};

        const SECRETS: [&str; 4] = [
            "polis-admin@example.com",
            "polis-secret-pw",
            "heyform-admin@example.com",
            "heyform-secret-pw",
        ];
        const LIST_QUERIES: [&str; 3] = ["", "?withUserProgress=true", "?withTranslations=true"];
        const PUBLIC_LIST_QUERIES: [&str; 2] = ["", "?withUserProgress=true"];

        struct Fixture {
            state: Arc<ComhairleState>,
            app: crate::App,
            owner_id: Uuid,
            conversation_id: Uuid,
            workflow_id: Uuid,
            step_ids: Vec<Uuid>,
        }

        fn polis_with_credentials() -> ToolConfig {
            serde_json::from_value(json!({
                "type": "polis",
                "server_url": "http://polis.test",
                "poll_id": "poll-123",
                "admin_user": "polis-admin@example.com",
                "admin_password": "polis-secret-pw",
            }))
            .expect("valid polis config")
        }

        fn heyform_with_credentials() -> ToolConfig {
            serde_json::from_value(json!({
                "type": "heyform",
                "survey_id": "survey-123",
                "survey_url": "/survey-123",
                "admin_user": "heyform-admin@example.com",
                "admin_password": "heyform-secret-pw",
                "workspace_id": "workspace-123",
                "project_id": "project-123",
                "server_url": "http://heyform.test",
            }))
            .expect("valid heyform config")
        }

        async fn seed(pool: &PgPool) -> Result<Fixture, Box<dyn Error>> {
            let state = Arc::new(test_state().db(pool.clone()).call()?);
            let app = setup_server(state.clone()).await?;
            let mut owner = UserSession::new_admin();
            owner.signup(&app).await?;
            let conversation_id = get_random_conversation_id(&app, &mut owner).await?;
            let (_, workflow, _) = owner
                .create_random_workflow(&app, &conversation_id.to_string())
                .await?;
            let workflow: WorkflowDto = serde_json::from_value(workflow)?;

            let mut step_ids = vec![];
            for (order, tool_config) in [
                (1, polis_with_credentials()),
                (2, heyform_with_credentials()),
            ] {
                let payload = CreateWorkflowStep {
                    name: format!("credentialed step {order}"),
                    description: "credentialed step".into(),
                    tool_config,
                    step_order: order,
                    activation_rule: ActivationRule::Manual,
                    is_offline: false,
                    required: true,
                    can_revisit: Some(true),
                    request_user_share_permission: None,
                    data_protocol: None,
                };
                let step =
                    workflow_step::create(&state, &payload, workflow.id, "en", true, None).await?;
                step_ids.push(step.id);
            }

            Ok(Fixture {
                state,
                app,
                owner_id: owner.id.expect("owner id"),
                conversation_id,
                workflow_id: workflow.id,
                step_ids,
            })
        }

        async fn registered_user(f: &Fixture, name: &str) -> Result<UserSession, Box<dyn Error>> {
            let mut session = UserSession::new(name, TEST_PASSWORD, &format!("{name}@example.com"));
            let (status, _, _) = session.signup(&f.app).await?;
            assert!(status.is_success(), "{name} should sign up, got {status}");
            let url = format!(
                "/conversation/{}/workflow/{}/register",
                f.conversation_id, f.workflow_id
            );
            let (status, _, _) = session.post(&f.app, &url, Body::empty()).await?;
            assert!(status.is_success(), "{name} should register, got {status}");
            Ok(session)
        }

        async fn registered_user_with_role(
            fixture: &Fixture,
            role: Role,
        ) -> Result<UserSession, Box<dyn Error>> {
            let session =
                registered_user(fixture, &format!("role_{role:?}").to_lowercase()).await?;
            permissions::grant_role(
                &fixture.state,
                GrantRoleRequest {
                    actor_id: ActorId::User(session.id.expect("caller id")),
                    permission_triplet: role.triplet(&fixture.conversation_id)?,
                    granted_by: &fixture.owner_id,
                    grant_reason: "tool config sanitizing test",
                },
            )
            .await?;
            Ok(session)
        }

        async fn list_steps(
            fixture: &Fixture,
            session: &mut UserSession,
            query: &str,
        ) -> Result<serde_json::Value, Box<dyn Error>> {
            let url = format!(
                "/conversation/{}/workflow/{}/workflow_step{query}",
                fixture.conversation_id, fixture.workflow_id
            );
            let (status, body, _) = session.get(&fixture.app, &url).await?;
            assert_eq!(status, StatusCode::OK, "list{query}");
            Ok(body)
        }

        async fn get_step(
            fixture: &Fixture,
            session: &mut UserSession,
            step_id: Uuid,
        ) -> Result<serde_json::Value, Box<dyn Error>> {
            let url = format!(
                "/conversation/{}/workflow/{}/workflow_step/{step_id}",
                fixture.conversation_id, fixture.workflow_id
            );
            let (status, body, _) = session.get(&fixture.app, &url).await?;
            assert_eq!(status, StatusCode::OK, "get {step_id}");
            Ok(body)
        }

        fn assert_configs_returned(body: &serde_json::Value, step_ids: &[Uuid], context: &str) {
            let text = body.to_string();
            for id in step_ids {
                assert!(
                    text.contains(&id.to_string()),
                    "{context}: step {id} missing, check would pass vacuously"
                );
            }
            assert!(
                text.contains("poll-123") || text.contains("survey-123"),
                "{context}: no tool config in response, check would pass vacuously"
            );
        }

        fn assert_sanitized(body: &serde_json::Value, step_ids: &[Uuid], context: &str) {
            assert_configs_returned(body, step_ids, context);
            let text = body.to_string();
            for secret in SECRETS {
                assert!(!text.contains(secret), "{context}: leaked {secret}");
            }
        }

        fn assert_has_credentials(body: &serde_json::Value, step_ids: &[Uuid], context: &str) {
            assert_configs_returned(body, step_ids, context);
            let text = body.to_string();
            for secret in SECRETS {
                assert!(
                    text.contains(secret),
                    "{context}: expected {secret} for the admin setup page"
                );
            }
        }

        async fn assert_read_paths_sanitized(
            fixture: &Fixture,
            session: &mut UserSession,
            queries: &[&str],
            who: &str,
        ) -> Result<(), Box<dyn Error>> {
            for query in queries {
                let body = list_steps(fixture, session, query).await?;
                assert_sanitized(&body, &fixture.step_ids, &format!("{who} list{query}"));
            }
            for step_id in fixture.step_ids.clone() {
                let body = get_step(fixture, session, step_id).await?;
                assert_sanitized(&body, &[step_id], &format!("{who} get {step_id}"));
            }
            Ok(())
        }

        #[test]
        fn sanitize_blanks_polis_and_heyform_credentials() {
            for config in [polis_with_credentials(), heyform_with_credentials()] {
                let text = serde_json::to_string(&config.sanitize()).unwrap();
                for secret in SECRETS {
                    assert!(!text.contains(secret), "sanitize left {secret}");
                }
            }
        }

        #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
        async fn participants_never_receive_tool_credentials(
            pool: PgPool,
        ) -> Result<(), Box<dyn Error>> {
            let fixture = seed(&pool).await?;
            let mut participant = registered_user(&fixture, "participant").await?;
            assert_read_paths_sanitized(&fixture, &mut participant, &LIST_QUERIES, "participant")
                .await
        }

        #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
        async fn conversation_roles_receive_credentials_only_with_translations(
            pool: PgPool,
        ) -> Result<(), Box<dyn Error>> {
            let fixture = seed(&pool).await?;
            for role in Role::iter() {
                let mut caller = registered_user_with_role(&fixture, role).await?;
                let who = format!("{role:?}");

                let body = list_steps(&fixture, &mut caller, "?withTranslations=true").await?;
                assert_has_credentials(
                    &body,
                    &fixture.step_ids,
                    &format!("{who} list?withTranslations=true"),
                );

                assert_read_paths_sanitized(&fixture, &mut caller, &PUBLIC_LIST_QUERIES, &who)
                    .await?;
            }
            Ok(())
        }
    }
}
