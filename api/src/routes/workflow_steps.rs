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
use crate::tools::{ToolExIm, ToolExportContext, ToolImportContext, ToolSetup};

const MAX_EXPORTED_STEP_BYTES: usize = 500 * 1024 * 1024 - 64 * 1024;

fn validate_export_size(size: usize) -> Result<(), ComhairleError> {
    if size > MAX_EXPORTED_STEP_BYTES {
        return Err(ComhairleError::BadRequest(
            "Step export exceeds the import size limit".into(),
        ));
    }
    Ok(())
}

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

async fn require_workflow_conversation(
    db: &sqlx::PgPool,
    workflow_id: Uuid,
    conversation_id: Uuid,
) -> Result<(), ComhairleError> {
    let scope = workflow_step::translation_scope_for_workflow(db, workflow_id).await?;
    if scope != TranslationScope::Conversation(conversation_id) {
        return Err(ComhairleError::ResourceNotFound("Workflow".into()));
    }
    Ok(())
}

/// Export a workflow step to JSON
#[instrument(err(Debug), skip(state))]
async fn export_workflow_step(
    State(state): State<Arc<ComhairleState>>,
    SourcePathCtx {
        conversation_id,
        event_id: _,
    }: SourcePathCtx,
    WorkflowStepPathCtx {
        workflow_id,
        workflow_step_id,
    }: WorkflowStepPathCtx,
) -> Result<Response, ComhairleError> {
    require_workflow_conversation(&state.db, workflow_id, conversation_id).await?;
    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;
    let workflow_step = workflow_step::get_localised_by_id(
        &state.db,
        &workflow_step_id,
        &conversation.primary_locale,
    )
    .await?;
    if workflow_step.workflow_id != workflow_id {
        return Err(ComhairleError::ResourceNotFound("Workflow Step".into()));
    }

    let tool_config = workflow_step
        .tool_config
        .unwrap_or(workflow_step.preview_tool_config);
    let tool_export_context = ToolExportContext { workflow_step_id };
    let tool_config_export = tool_config
        .export_tool(&tool_export_context, &state)
        .await?;

    let content_disposition = HeaderValue::from_str(&format!(
        "attachment; filename=\"workflow-step-{}.json\"",
        workflow_step.name.replace(char::is_whitespace, "-"),
    ))?;

    let export_step = ExImWorkflowStep {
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
    validate_export_size(bytes.len())?;
    let response = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/json")
        .header(CONTENT_DISPOSITION, content_disposition)
        .body(Body::from(bytes))?;

    Ok(response)
}

/// Import a workflow step from JSON
#[instrument(err(Debug), skip(state, form_data))]
async fn import_workflow_step(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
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

    let export: ExImWorkflowStep = serde_json::from_slice(&bytes)?;
    drop(bytes);

    require_workflow_conversation(&state.db, workflow_id, conversation_id).await?;
    let conversation = conversation::get_by_id(&state.db, &conversation_id).await?;
    if matches!(&export.preview_tool_config, ToolExIm::Learn(_))
        && export.primary_locale != conversation.primary_locale
    {
        return Err(ComhairleError::BadRequest(format!(
            "The Step's primary locale ({}) does not match the destination ({})",
            export.primary_locale, conversation.primary_locale
        )));
    }
    let mut transaction = state.db.begin().await?;
    let result: Result<_, ComhairleError> = async {
        let tool_import_context = ToolImportContext {
            workflow_id,
            user_id: user.id,
        };
        let tool_config = export
            .preview_tool_config
            .import_tool(&tool_import_context, &state)
            .await?;
        sqlx::query("SELECT id FROM workflow WHERE id = $1 FOR UPDATE")
            .bind(workflow_id)
            .fetch_one(&mut *transaction)
            .await?;
        let last_order: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(step_order), 0) FROM workflow_step WHERE workflow_id = $1",
        )
        .bind(workflow_id)
        .fetch_one(&mut *transaction)
        .await?;

        let new_step = CreateWorkflowStep {
            name: export.name,
            description: export.description,
            tool_config,
            step_order: last_order
                .checked_add(1)
                .ok_or_else(|| ComhairleError::BadRequest("Workflow has too many Steps".into()))?,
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
        Ok(workflow_step)
    }
    .await;

    match result {
        Ok(step) => {
            transaction.commit().await?;
            Ok((StatusCode::CREATED, Json(step.into())))
        }
        Err(error) => {
            if let Err(rollback_error) = transaction.rollback().await {
                tracing::error!(%rollback_error, "Failed to roll back Step import");
            }
            Err(error)
        }
    }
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
                    .description("Export a workflow step to JSON. Learn exports contain primary-locale content and referenced Media Library files, and must fit within the import size limit.")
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
                        "This endpoint requires multipart/form-data. Generated API clients may not support file uploads; use FormData and a raw HTTP request. Learn imports require matching primary locales. Reusing media requires Conversation update access; creating missing Media Library files also requires system administrator access.",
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
    use uuid::Uuid;

    use crate::bulk_storage_service::{MockBulkStorageService, UploadResult};
    use crate::config::BulkStorageServiceConfig;
    use crate::models::media::{self, CreateMedia, Media, MediaContentType};
    use crate::models::model_test_helpers::{
        get_random_conversation_id, get_random_workflow_id, setup_default_app_and_session,
    };
    use crate::routes::events::dto::EventDto;
    use crate::routes::workflow_steps::dto::{LocalizedWorkflowStepDto, WorkflowStepDto};
    use crate::routes::workflows::dto::WorkflowDto;
    use crate::setup_server;
    use crate::test_helpers::{
        MultipartBodyBuilder, UserSession, extract, learn_tool_config, polis_tool_config,
        test_config, test_state, thinking_space_tool_config,
    };

    #[test]
    fn export_size_reserves_multipart_overhead() {
        assert!(super::validate_export_size(super::MAX_EXPORTED_STEP_BYTES).is_ok());
        assert!(super::validate_export_size(super::MAX_EXPORTED_STEP_BYTES + 1).is_err());
    }

    /// Sets the `COMHAIRLE_LOCALE` cookie on the session so subsequent
    /// requests resolve translations for `locale` instead of the default `en`.
    fn set_locale(session: &mut UserSession, locale: &str) {
        session.cookies.get_or_insert_with(HashMap::new).insert(
            "COMHAIRLE_LOCALE".to_string(),
            format!("COMHAIRLE_LOCALE={locale}"),
        );
    }

    async fn create_learn_test_media(
        pool: &PgPool,
        owner_id: &Uuid,
        file: &str,
        content_type: MediaContentType,
        store: &str,
    ) -> Result<Media, crate::error::ComhairleError> {
        media::create(
            pool,
            &CreateMedia {
                store_name: store.to_owned(),
                storage_key: file.to_owned(),
                filename: file.to_owned(),
                name: format!("Library {file}"),
                alt: format!("Alt for {file}"),
                size: 3,
                content_type,
            },
            owner_id,
        )
        .await
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn learn_step_round_trips_primary_pages_and_media(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use crate::models::translations::{self, TextFormat, TranslationScope};

        let mut source_config = test_config()?;
        source_config.bulk_storage_service = Some(BulkStorageServiceConfig {
            store_name: "source".into(),
        });
        let mut source_storage = MockBulkStorageService::new();
        source_storage
            .expect_get_file()
            .withf(|key| key == "picture.png")
            .once()
            .returning(|_| Box::pin(async { Ok(vec![1, 2, 3]) }));
        source_storage
            .expect_get_file()
            .withf(|key| key == "clip.mp4")
            .once()
            .returning(|_| Box::pin(async { Ok(vec![4, 5, 6]) }));
        let source_state = test_state()
            .db(pool.clone())
            .config(source_config)
            .bulk_storage_service(Arc::new(source_storage))
            .call()?;
        let source_app = setup_server(Arc::new(source_state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&source_app).await?;
        let owner_id = session.id.unwrap();
        let source_conversation = get_random_conversation_id(&source_app, &mut session).await?;
        let source_workflow =
            get_random_workflow_id(&source_app, &mut session, &source_conversation).await?;
        let image = create_learn_test_media(
            &pool,
            &owner_id,
            "picture.png",
            MediaContentType::Png,
            "source",
        )
        .await?;
        let video = create_learn_test_media(
            &pool,
            &owner_id,
            "clip.mp4",
            MediaContentType::Mp4,
            "source",
        )
        .await?;
        let first = json!({
            "type": "doc",
            "content": [
                {"type": "blockquote", "content": [
                    {"type": "image", "attrs": {"src": image.url(), "alt": "In-page alt", "width": 50}}
                ]},
                {"type": "image", "attrs": {"src": "https://example.test/linked.png"}},
                {"type": "paragraph", "content": [{"type": "text", "text": image.url()}]},
                {"type": "sourceDocument", "attrs": {"documentId": "source-document"}}
            ]
        });
        let second = json!({
            "type": "doc",
            "content": [
                {"type": "iframe", "attrs": {"src": video.url(), "title": "Legacy video"}},
                {"type": "image", "attrs": {"src": image.url()}},
                {"type": "sourceDocument", "attrs": {"documentId": "translated-document"}}
            ]
        });
        let mut conn = pool.acquire().await?;
        let text = translations::new_translation(
            &mut conn,
            TranslationScope::Conversation(source_conversation),
            "en",
            &second.to_string(),
            TextFormat::Rich,
        )
        .await?;
        drop(conn);
        let (status, step, _) = session
            .create_workflow_step(
                &source_app,
                &source_conversation.to_string(),
                &source_workflow.to_string(),
                json!({
                    "name": "Learn step", "step_order": 1, "activation_rule": "manual",
                    "description": "A portable lesson", "is_offline": false, "required": true,
                    "tool_setup": {"type": "learn", "pages": [
                        [
                            {"lang": "fr", "type": "markdown", "content": "Not exported"},
                            {"lang": "en", "type": "markdown", "content": first.to_string()}
                        ],
                        {"text_content_id": text.id},
                        [{"lang": "en", "type": "markdown",
                          "content": format!("![Picture]({})", image.url())}]
                    ]}
                }),
            )
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{step}");
        let original: WorkflowStepDto = serde_json::from_value(step)?;
        set_locale(&mut session, "fr");
        let export_url = format!(
            "/conversation/{source_conversation}/workflow/{source_workflow}/workflow_step/{}/export",
            original.id
        );
        let (status, export, _) = session.get(&source_app, &export_url).await?;
        assert_eq!(status, StatusCode::OK, "{export}");
        assert_eq!(export["primary_locale"], "en");
        let tool = &export["preview_tool_config"];
        let mut exported_first = first.clone();
        exported_first["content"].as_array_mut().unwrap().pop();
        let mut exported_second = second.clone();
        exported_second["content"].as_array_mut().unwrap().pop();
        assert_eq!(
            tool["pages"],
            json!([
                exported_first.to_string(),
                exported_second.to_string(),
                format!("![Picture]({})", image.url())
            ])
        );
        let original_step = crate::models::workflow_step::get_by_id(&pool, &original.id).await?;
        let original_pages = serde_json::to_value(original_step.preview_tool_config)?;
        assert_eq!(original_pages["pages"][0][1]["content"], first.to_string());
        let original_translation =
            translations::get_text_content_with_translations(&pool, vec![text.id]).await?;
        assert_eq!(
            original_translation[&text.id].text_translations[0].content,
            second.to_string()
        );
        assert_eq!(tool["media"].as_object().unwrap().len(), 2);
        assert_eq!(tool["media"][image.url()]["data"], "AQID");
        assert_eq!(tool["media"][video.url()]["data"], "BAUG");

        let mut target_config = test_config()?;
        target_config.bulk_storage_service = Some(BulkStorageServiceConfig {
            store_name: "target".into(),
        });
        let mut target_storage = MockBulkStorageService::new();
        target_storage
            .expect_get_file()
            .withf(|key| key == "renamed.png")
            .times(2)
            .returning(|_| Box::pin(async { Ok(vec![1, 2, 3]) }));
        target_storage
            .expect_get_file()
            .withf(|key| key == "clip.mp4")
            .times(2)
            .returning(|_| Box::pin(async { Ok(vec![6, 5, 4]) }));
        target_storage
            .expect_upload_file()
            .withf(|key, data, metadata| {
                key.ends_with(".mp4")
                    && data == &[4, 5, 6]
                    && metadata.content_type == "video/mp4"
                    && metadata.is_public
            })
            .times(2)
            .returning(|_, _, _| Box::pin(async { Ok(UploadResult { url: String::new() }) }));
        target_storage
            .expect_delete_file()
            .withf(|key| key.starts_with("imported-media/"))
            .once()
            .returning(|_| Box::pin(async { Ok(()) }));
        let target_state = test_state()
            .db(pool.clone())
            .config(target_config)
            .bulk_storage_service(Arc::new(target_storage))
            .call()?;
        let target_app = setup_server(Arc::new(target_state)).await?;
        let (_, target, _) = session
            .create_conversation(
                &target_app,
                json!({
                    "title": "Destination", "short_description": "", "description": "",
                    "image_url": "https://example.test/cover.png", "tags": [],
                    "is_public": true, "is_live": false, "is_invite_only": false,
                    "primary_locale": "en", "supported_languages": ["fr", "en"]
                }),
            )
            .await?;
        let target_conversation: Uuid = extract("id", &target);
        let target_workflow =
            get_random_workflow_id(&target_app, &mut session, &target_conversation).await?;
        let matching = create_learn_test_media(
            &pool,
            &owner_id,
            "renamed.png",
            MediaContentType::Png,
            "target",
        )
        .await?;
        sqlx::query("UPDATE media SET size = 99 WHERE id = $1")
            .bind(matching.id)
            .execute(&pool)
            .await?;
        let different = create_learn_test_media(
            &pool,
            &owner_id,
            "clip.mp4",
            MediaContentType::Mp4,
            "target",
        )
        .await?;
        // A different MIME type of the same size must not be a checksum candidate.
        create_learn_test_media(
            &pool,
            &owner_id,
            "wrong-type.webm",
            MediaContentType::Webm,
            "target",
        )
        .await?;

        let import_url = format!(
            "/conversation/{target_conversation}/workflow/{target_workflow}/workflow_step/import"
        );
        let boundary = "import-boundary";
        let multipart = |file: &serde_json::Value| {
            MultipartBodyBuilder::new(boundary.to_string())
                .add_file("step.json", Some("application/json"), &file.to_string())
                .build()
                .into()
        };
        let mut wrong_locale = export.clone();
        wrong_locale["primary_locale"] = json!("fr");
        let (status, error, _) = session
            .post_multipart(&target_app, &import_url, boundary, multipart(&wrong_locale))
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");

        let mut corrupted = export.clone();
        corrupted["preview_tool_config"]["media"][image.url()]["data"] = json!("AAAA");
        let (status, error, _) = session
            .post_multipart(&target_app, &import_url, boundary, multipart(&corrupted))
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        assert!(
            crate::models::workflow_step::list(&pool, &target_workflow)
                .await?
                .is_empty()
        );

        sqlx::query(
            "ALTER TABLE workflow_step ADD CONSTRAINT fail_import_test CHECK (false) NOT VALID",
        )
        .execute(&pool)
        .await?;
        let (status, error, _) = session
            .post_multipart(&target_app, &import_url, boundary, multipart(&export))
            .await?;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{error}");
        sqlx::query("ALTER TABLE workflow_step DROP CONSTRAINT fail_import_test")
            .execute(&pool)
            .await?;
        let stored: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM media WHERE store_name = 'target'")
                .fetch_one(&pool)
                .await?;
        assert_eq!(stored, 3, "failed import must roll back its media row");

        let (status, imported, _) = session
            .post_multipart(&target_app, &import_url, boundary, multipart(&export))
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{imported}");
        let imported: WorkflowStepDto = serde_json::from_value(imported)?;
        assert_ne!(original.id, imported.id);
        let persisted = crate::models::workflow_step::get_by_id(&pool, &imported.id).await?;
        let pages = serde_json::to_value(persisted.preview_tool_config)?["pages"].clone();
        assert_eq!(pages.as_array().unwrap().len(), 3);
        for page in pages.as_array().unwrap() {
            assert_eq!(page.as_array().unwrap().len(), 1);
            assert_eq!(page[0]["lang"], "en");
        }
        let actual_first: serde_json::Value =
            serde_json::from_str(pages[0][0]["content"].as_str().unwrap())?;
        let actual_second: serde_json::Value =
            serde_json::from_str(pages[1][0]["content"].as_str().unwrap())?;
        let mut expected_first = exported_first;
        expected_first["content"][0]["content"][0]["attrs"]["src"] = json!(matching.url());
        assert_eq!(actual_first, expected_first);
        let new_video_url = actual_second["content"][0]["attrs"]["src"]
            .as_str()
            .unwrap();
        assert_ne!(new_video_url, different.url());
        let key = new_video_url
            .strip_prefix("https://target.s3.amazonaws.com/")
            .unwrap();
        let new_video = media::find_by_storage_key(&pool, "target", key)
            .await?
            .unwrap();
        assert_eq!(new_video.owner_id, owner_id);
        assert_eq!(new_video.name, video.name);
        assert_eq!(new_video.alt, video.alt);
        assert_eq!(new_video.content_type, MediaContentType::Mp4);
        let mut expected_second = exported_second;
        expected_second["content"][0]["attrs"]["src"] = json!(new_video.url());
        expected_second["content"][1]["attrs"]["src"] = json!(matching.url());
        assert_eq!(actual_second, expected_second);
        assert_eq!(
            pages[2][0]["content"],
            format!("![Picture]({})", matching.url())
        );
        Ok(())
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
}
