use std::sync::Arc;

use chrono::{DateTime, Utc};
use comhairle_macros::{DbJsonBEnum, Translatable};
use partially::Partial;
use schemars::JsonSchema;
use sea_query::{Expr, JoinType, Order, PostgresQueryBuilder, Query, enum_def};
use sea_query_binder::SqlxBinder;
use serde::{Deserialize, Serialize};
use sqlx::prelude::FromRow;
use sqlx::{PgConnection, PgPool};
use tracing::{instrument, warn};
use uuid::Uuid;

use crate::ComhairleState;
use crate::error::ComhairleError;
use crate::models::translations::{
    ResolveWithTranslations, TextContentId, TextFormat, TranslationScope,
    get_text_content_with_translations, new_translation,
};
use crate::models::user_progress::{self, ProgressStatus, UserProgressIden};
use crate::models::users::UserIden;
use crate::models::{SqlxResultExt, demographics, moderation_policy};
use crate::tools::{ToolConfig, ToolConfigSanitize, ToolSetup};

#[derive(Serialize, Deserialize, Debug, Clone, JsonSchema, DbJsonBEnum, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ActivationRule {
    Manual,
}

#[derive(Partial, Debug, Deserialize, Serialize, FromRow, Clone, JsonSchema, Translatable)]
#[enum_def(table_name = "workflow_step")]
#[partially(derive(Deserialize, Debug, JsonSchema, Default))]
pub struct WorkflowStep {
    #[partially(omit)]
    pub id: Uuid,
    #[partially(omit)]
    pub workflow_id: Uuid,
    pub name: TextContentId,
    pub step_order: i32,
    pub activation_rule: ActivationRule,
    pub description: TextContentId,
    pub is_offline: bool,
    pub required: bool,
    pub can_revisit: bool,
    #[partially(transparent)]
    pub tool_config: Option<ToolConfig>,
    pub preview_tool_config: ToolConfig,
    pub request_user_share_permission: bool,
    #[partially(transparent)]
    pub data_protocol: Option<TextContentId>,
    #[partially(omit)]
    pub created_at: DateTime<Utc>,
    #[partially(omit)]
    pub updated_at: DateTime<Utc>,
}

/// Helper trait to simplify working with workflow_step tool_configs across
/// methods and endpoints that return differing types of workflow_steps.
pub trait WithToolConfig {
    fn tool_config(&self) -> Option<&ToolConfig>;
    fn preview_tool_config(&self) -> &ToolConfig;
}

impl WithToolConfig for WorkflowStep {
    fn tool_config(&self) -> Option<&ToolConfig> {
        self.tool_config.as_ref()
    }
    fn preview_tool_config(&self) -> &ToolConfig {
        &self.preview_tool_config
    }
}

impl WithToolConfig for LocalizedWorkflowStep {
    fn tool_config(&self) -> Option<&ToolConfig> {
        self.tool_config.as_ref()
    }
    fn preview_tool_config(&self) -> &ToolConfig {
        &self.preview_tool_config
    }
}

impl WithToolConfig for WorkflowStepWithTranslations {
    fn tool_config(&self) -> Option<&ToolConfig> {
        self.tool_config.as_ref()
    }
    fn preview_tool_config(&self) -> &ToolConfig {
        &self.preview_tool_config
    }
}

impl WithToolConfig for LocalizedWorkflowStepWithProgress {
    fn tool_config(&self) -> Option<&ToolConfig> {
        self.step.tool_config.as_ref()
    }
    fn preview_tool_config(&self) -> &ToolConfig {
        &self.step.preview_tool_config
    }
}

const DEFAULT_COLUMNS: [WorkflowStepIden; 15] = [
    WorkflowStepIden::Id,
    WorkflowStepIden::Name,
    WorkflowStepIden::WorkflowId,
    WorkflowStepIden::StepOrder,
    WorkflowStepIden::ActivationRule,
    WorkflowStepIden::Description,
    WorkflowStepIden::IsOffline,
    WorkflowStepIden::CanRevisit,
    WorkflowStepIden::ToolConfig,
    WorkflowStepIden::PreviewToolConfig,
    WorkflowStepIden::Required,
    WorkflowStepIden::RequestUserSharePermission,
    WorkflowStepIden::DataProtocol,
    WorkflowStepIden::CreatedAt,
    WorkflowStepIden::UpdatedAt,
];

/// Will renormalize the step orders as part of a wider transaction
/// So for example [ 3, 4 , 5, 30] will become [1,2,3,4]
#[instrument(err(Debug), skip(pool))]
async fn reset_orders(pool: &mut PgConnection, workflow_id: &Uuid) -> Result<(), ComhairleError> {
    sqlx::query(
        "
            UPDATE workflow_step  SET step_order = new_step_order FROM (
                SELECT id, row_number()  OVER (PARTITION BY workflow_id order by step_order) as new_step_order
                from workflow_step 
                where workflow_id= $1 
            ) as ranked
            where workflow_step.id =ranked.id and workflow_id = $1 
        ",
    )
    .bind(workflow_id)
    .execute(pool)
    .await?;

    Ok(())
}

/// The conversation-level locale settings that drive statement translation:
/// the conversation's `primary_locale` and its `supported_languages`.
#[instrument(err(Debug), skip(state))]
async fn conversation_locales(
    state: &Arc<ComhairleState>,
    workflow_id: &Uuid,
) -> Result<(String, Vec<String>), ComhairleError> {
    let workflow = crate::models::workflow::get_by_id(&state.db, workflow_id).await?;
    let conversation_id = workflow.conversation_id.ok_or(ComhairleError::BadRequest(
        "workflow is not attached to a conversation".into(),
    ))?;
    let conversation = crate::models::conversation::get_by_id(&state.db, &conversation_id).await?;
    Ok((
        conversation.primary_locale,
        conversation.supported_languages,
    ))
}

/// Create the live version of this workflow step
#[instrument(err(Debug), skip(state))]
pub async fn launch(
    state: &Arc<ComhairleState>,
    workflow_step_id: &Uuid,
) -> Result<(), ComhairleError> {
    let workflow_step = get_by_id(&state.db, workflow_step_id).await?;
    // Use the new trait method for cloning the tool
    let new_live_config = workflow_step.preview_tool_config.clone_tool(state).await?;

    update(
        &state.db,
        workflow_step_id,
        &workflow_step.workflow_id,
        &PartialWorkflowStep {
            tool_config: Some(new_live_config.clone()),
            ..Default::default()
        },
    )
    .await?;
    let (primary_locale, supported_languages) =
        conversation_locales(state, &workflow_step.workflow_id).await?;

    // When a Polis poll goes live, clear the preview poll's aux rows (comhairle's
    // per-statement moderation and theme metadata) and seed the
    // table from the new live poll so moderation/theming has rows to work with
    // immediately.
    if let ToolConfig::Polis(config) = &new_live_config {
        crate::models::polis_statement_aux::delete_for_step_except_poll(
            &state.db,
            workflow_step_id,
            &config.poll_id,
        )
        .await?;
        crate::tools::polis::sync_statement_aux_inner(
            state,
            workflow_step_id,
            config,
            &primary_locale,
            &supported_languages,
        )
        .await?;
    }

    Ok(())
}

/// Shift if
#[instrument(err(Debug), skip(transaction))]
async fn shift_steps_if_in_conflict(
    transaction: &mut PgConnection,
    workflow_id: &Uuid,
    target_step_order: i32,
    shift_up: bool,
) -> Result<(), ComhairleError> {
    let (existing_step_sql, existing_step_values) = Query::select()
        .expr(Expr::cust("COUNT(*)::INT as count"))
        .from(WorkflowStepIden::Table)
        .and_where(Expr::col(WorkflowStepIden::WorkflowId).eq(*workflow_id))
        .and_where(Expr::col(WorkflowStepIden::StepOrder).eq(target_step_order))
        .build_sqlx(PostgresQueryBuilder);

    let count: i32 = sqlx::query_scalar_with(&existing_step_sql, existing_step_values)
        .fetch_one(&mut *transaction)
        .await?;

    if count == 1 {
        // Shift all workflow steps on this workflow
        // that have less than or equal order to this one
        // by -1

        // This is required so we can update the
        // order numbers all at once. Otherwise
        // the constraint gets hit and we error
        sqlx::query("SET CONSTRAINTS ALL DEFERRED")
            .execute(&mut *transaction)
            .await?;

        let order_select = match shift_up {
            true => Expr::col(WorkflowStepIden::StepOrder).gte(target_step_order),
            false => Expr::col(WorkflowStepIden::StepOrder).lte(target_step_order),
        };

        let shift_value = match shift_up {
            true => Expr::col(WorkflowStepIden::StepOrder).add(1),
            false => Expr::col(WorkflowStepIden::StepOrder).sub(1),
        };

        let (shift_sql, shift_values) = Query::update()
            .table(WorkflowStepIden::Table)
            .value(WorkflowStepIden::StepOrder, shift_value)
            .and_where(Expr::col(WorkflowStepIden::WorkflowId).eq(*workflow_id))
            .and_where(order_select)
            .build_sqlx(PostgresQueryBuilder);

        sqlx::query_with(&shift_sql, shift_values)
            .execute(&mut *transaction)
            .await?;
    }
    Ok(())
}

impl PartialWorkflowStep {
    pub fn to_values(&self) -> Vec<(WorkflowStepIden, sea_query::SimpleExpr)> {
        let mut values = vec![];
        if let Some(value) = &self.name {
            values.push((WorkflowStepIden::Name, value.into()))
        };
        if let Some(value) = &self.description {
            values.push((WorkflowStepIden::Description, value.into()))
        };
        if let Some(value) = &self.activation_rule {
            values.push((WorkflowStepIden::ActivationRule, value.into()))
        };
        if let Some(value) = &self.can_revisit {
            values.push((WorkflowStepIden::CanRevisit, (*value).into()))
        };
        if let Some(value) = &self.tool_config {
            values.push((WorkflowStepIden::ToolConfig, value.into()))
        };
        if let Some(value) = &self.preview_tool_config {
            values.push((WorkflowStepIden::PreviewToolConfig, value.into()))
        };
        if let Some(value) = self.step_order {
            values.push((WorkflowStepIden::StepOrder, value.into()))
        };
        if let Some(value) = self.is_offline {
            values.push((WorkflowStepIden::IsOffline, value.into()))
        };
        if let Some(value) = self.required {
            values.push((WorkflowStepIden::Required, value.into()))
        };
        if let Some(value) = self.request_user_share_permission {
            values.push((WorkflowStepIden::RequestUserSharePermission, value.into()))
        };
        if let Some(value) = &self.data_protocol {
            values.push((WorkflowStepIden::DataProtocol, (*value).into()))
        };
        values
    }
}
impl LocalizedWorkflowStep {
    pub fn sanatize(&mut self) {
        self.preview_tool_config = self.preview_tool_config.sanitize();
        self.tool_config = self.tool_config.clone().map(|s| s.sanitize());
    }
}
impl WorkflowStep {
    pub fn sanatize(&mut self) {
        self.preview_tool_config = self.preview_tool_config.sanitize();
        self.tool_config = self.tool_config.clone().map(|s| s.sanitize());
    }
}

/// Get a workflow_step by ID (original struct, not localized)
#[instrument(err(Debug), skip(db))]
pub async fn get_by_id(db: &PgPool, id: &Uuid) -> Result<WorkflowStep, ComhairleError> {
    let (sql, values) = Query::select()
        .columns(DEFAULT_COLUMNS)
        .from(WorkflowStepIden::Table)
        .and_where(Expr::col(WorkflowStepIden::Id).eq(id.to_owned()))
        .build_sqlx(PostgresQueryBuilder);

    let workflow_step = sqlx::query_as_with::<_, WorkflowStep, _>(&sql, values)
        .fetch_one(db)
        .await
        .resolve_db_err("Workflow Step")?;

    Ok(workflow_step)
}

/// Get a workflow_step by ID (localized)
#[instrument(err(Debug), skip(db))]
pub async fn get_localised_by_id(
    db: &PgPool,
    id: &Uuid,
    locale: &str,
) -> Result<LocalizedWorkflowStep, ComhairleError> {
    let select_query = Query::select()
        .columns(DEFAULT_COLUMNS.map(|col| (WorkflowStepIden::Table, col)))
        .from(WorkflowStepIden::Table)
        .and_where(Expr::col((WorkflowStepIden::Table, WorkflowStepIden::Id)).eq(id.to_owned()))
        .to_owned();

    let (sql, values) = LocalizedWorkflowStep::query_to_localisation(select_query, locale)
        .build_sqlx(PostgresQueryBuilder);

    let workflow_step = sqlx::query_as_with::<_, LocalizedWorkflowStep, _>(&sql, values)
        .fetch_one(db)
        .await
        .resolve_db_err("Workflow Step")?;

    Ok(workflow_step)
}

/// Delete a workflow_step by ID, returning the deleted step
/// If the workflow step is live, returns an error and does not delete the step
#[instrument(err(Debug), skip(state))]
pub async fn delete(
    state: &Arc<ComhairleState>,
    id: &Uuid,
) -> Result<WorkflowStep, ComhairleError> {
    let workflow_step = get_by_id(&state.db, id).await?;

    if let Some(tool_config) = workflow_step.tool_config.as_ref() {
        tool_config.delete(state, id).await?;
    }

    if workflow_step
        .tool_config
        .as_ref()
        .map(|tool_config| tool_config != &workflow_step.preview_tool_config)
        .unwrap_or(true)
    {
        workflow_step.preview_tool_config.delete(state, id).await?;
    }

    let mut transaction = state.db.begin().await?;

    // Delete and return the workflow_step
    let (delete_sql, delete_values) = Query::delete()
        .from_table(WorkflowStepIden::Table)
        .and_where(Expr::col(WorkflowStepIden::Id).eq(id.to_owned()))
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let deleted_step = sqlx::query_as_with::<_, WorkflowStep, _>(&delete_sql, delete_values)
        .fetch_one(&mut *transaction)
        .await
        .resolve_db_err("Workflow Step")?;

    reset_orders(&mut transaction, &deleted_step.workflow_id).await?;

    transaction.commit().await?;
    Ok(deleted_step)
}

#[instrument(err(Debug), skip(db))]
pub async fn update(
    db: &PgPool,
    workflow_step_id: &Uuid,
    workflow_id: &Uuid,
    update: &PartialWorkflowStep,
) -> Result<WorkflowStep, ComhairleError> {
    let values = update.to_values();

    if values.is_empty() {
        return Err(ComhairleError::NoValidUpdates);
    }

    let mut transaction = db.begin().await?;

    // Held until the step is saved, so a policy delete can't land between check and write.
    let policy_ids = [
        update.tool_config.as_ref(),
        update.preview_tool_config.as_ref(),
    ]
    .into_iter()
    .flatten()
    .filter_map(ToolConfig::moderation_policy_id);
    for policy_id in policy_ids {
        moderation_policy::lock_for_step(&mut transaction, *workflow_step_id, policy_id).await?;
    }

    // If we are being asked to update the step_order
    // shift the existing number up one to accomodate
    // the new position of the step
    if let Some(target_order) = update.step_order {
        shift_steps_if_in_conflict(&mut transaction, workflow_id, target_order, false).await?;
    }

    // Check to see if there is already a
    // workflow set at this order no

    let (sql, values) = Query::update()
        .table(WorkflowStepIden::Table)
        .values(values)
        .and_where(Expr::col(WorkflowStepIden::Id).eq(workflow_step_id.to_owned()))
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let workflow = sqlx::query_as_with::<_, WorkflowStep, _>(&sql, values)
        .fetch_one(&mut *transaction)
        .await?;

    // Reset the orders to plug the gap if needed

    if update.step_order.is_some() {
        reset_orders(&mut transaction, workflow_id).await?
    }

    transaction.commit().await?;
    Ok(workflow)
}

#[instrument(err(Debug), skip(db))]
pub async fn list(db: &PgPool, workflow_id: &Uuid) -> Result<Vec<WorkflowStep>, ComhairleError> {
    let query = Query::select()
        .from(WorkflowStepIden::Table)
        .columns(DEFAULT_COLUMNS)
        .and_where(Expr::col(WorkflowStepIden::WorkflowId).eq(*workflow_id))
        .order_by(WorkflowStepIden::StepOrder, Order::Asc)
        .to_owned();

    let (sql, values) = query.build_sqlx(PostgresQueryBuilder);

    let workflow_steps = sqlx::query_as_with::<_, WorkflowStep, _>(&sql, values)
        .fetch_all(db)
        .await?;

    Ok(workflow_steps)
}

#[instrument(err(Debug), skip(db))]
pub async fn list_localized(
    db: &PgPool,
    workflow_id: &Uuid,
    locale: &str,
) -> Result<Vec<LocalizedWorkflowStep>, ComhairleError> {
    let query = Query::select()
        .from(WorkflowStepIden::Table)
        .columns(DEFAULT_COLUMNS.map(|col| (WorkflowStepIden::Table, col)))
        .and_where(
            Expr::col((WorkflowStepIden::Table, WorkflowStepIden::WorkflowId)).eq(*workflow_id),
        )
        .order_by(
            (WorkflowStepIden::Table, WorkflowStepIden::StepOrder),
            Order::Asc,
        )
        .to_owned();

    let (sql, values) = LocalizedWorkflowStep::query_to_localisation(query, locale)
        .build_sqlx(PostgresQueryBuilder);

    let workflow_steps = sqlx::query_as_with::<_, LocalizedWorkflowStep, _>(&sql, values)
        .fetch_all(db)
        .await?;

    Ok(workflow_steps)
}

#[derive(Serialize, Deserialize, JsonSchema, Debug, FromRow)]
pub struct LocalizedWorkflowStepWithProgress {
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub step: LocalizedWorkflowStep,
    pub status: ProgressStatus,
}

#[instrument(err(Debug), skip(db))]
pub async fn list_localized_with_progress(
    db: &PgPool,
    workflow_id: &Uuid,
    locale: &str,
    user_id: &Uuid,
) -> Result<Vec<LocalizedWorkflowStepWithProgress>, ComhairleError> {
    let query = Query::select()
        .from(WorkflowStepIden::Table)
        .columns(DEFAULT_COLUMNS.map(|col| (WorkflowStepIden::Table, col)))
        .column((UserProgressIden::Table, UserProgressIden::Status))
        .join(
            JoinType::InnerJoin,
            UserProgressIden::Table,
            Expr::col((WorkflowStepIden::Table, WorkflowStepIden::Id))
                .equals((UserProgressIden::Table, UserProgressIden::WorkflowStepId)),
        )
        .join(
            JoinType::InnerJoin,
            UserIden::Table,
            Expr::col((UserIden::Table, UserIden::Id))
                .equals((UserProgressIden::Table, UserProgressIden::UserId)),
        )
        .and_where(
            Expr::col((WorkflowStepIden::Table, WorkflowStepIden::WorkflowId)).eq(*workflow_id),
        )
        .and_where(Expr::col((UserIden::Table, UserIden::Id)).eq(*user_id))
        .order_by(
            (WorkflowStepIden::Table, WorkflowStepIden::StepOrder),
            Order::Asc,
        )
        .to_owned();

    let (sql, values) = LocalizedWorkflowStep::query_to_localisation(query, locale)
        .build_sqlx(PostgresQueryBuilder);

    let workflow_steps = sqlx::query_as_with(&sql, values).fetch_all(db).await?;

    Ok(workflow_steps)
}

#[instrument(err(Debug), skip(db))]
pub async fn list_with_translations(
    db: &PgPool,
    workflow_id: &Uuid,
    locale: &str,
) -> Result<Vec<WorkflowStepWithTranslations>, ComhairleError> {
    let workflow_steps = list(db, workflow_id).await?;

    let mut text_content_ids = Vec::with_capacity(workflow_steps.len() * 2);
    for step in &workflow_steps {
        text_content_ids.push(step.name);
        text_content_ids.push(step.description);
        if let Some(data_protocol) = step.data_protocol {
            text_content_ids.push(data_protocol);
        }
    }

    let translations_map = get_text_content_with_translations(db, text_content_ids).await?;

    let steps_with_translations = workflow_steps
        .into_iter()
        .map(|step| {
            let name = step
                .name
                .resolve_with_translations(&translations_map, locale);
            let description = step
                .description
                .resolve_with_translations(&translations_map, locale);
            let data_protocol = step
                .data_protocol
                .resolve_with_translations(&translations_map, locale);

            WorkflowStepWithTranslations {
                id: step.id,
                workflow_id: step.workflow_id,
                name: name.localized,
                step_order: step.step_order,
                activation_rule: step.activation_rule,
                description: description.localized,
                is_offline: step.is_offline,
                required: step.required,
                can_revisit: step.can_revisit,
                tool_config: step.tool_config,
                preview_tool_config: step.preview_tool_config,
                request_user_share_permission: step.request_user_share_permission,
                data_protocol: data_protocol.as_ref().map(|d| d.localized.clone()),
                created_at: step.created_at,
                updated_at: step.updated_at,
                translations: WorkflowStepTranslations {
                    name: Translation {
                        text_content: name.translations.text_content,
                        text_translations: name.translations.text_translations,
                    },
                    description: Translation {
                        text_content: description.translations.text_content,
                        text_translations: description.translations.text_translations,
                    },
                    data_protocol: data_protocol.map(|d| Translation {
                        text_content: d.translations.text_content,
                        text_translations: d.translations.text_translations,
                    }),
                },
            }
        })
        .collect();

    Ok(steps_with_translations)
}

pub async fn setup_tool(
    setup: &ToolSetup,
    state: &Arc<ComhairleState>,
    db: &mut PgConnection,
    scope: TranslationScope,
    locale: &str,
) -> Result<ToolConfig, ComhairleError> {
    // Use the new trait method for setup
    setup.setup(state, db, scope, locale).await.map_err(|err| {
        warn!("Tool setup error {err:#?}");
        err
    })
}

#[derive(Debug)]
pub struct CreateWorkflowStep {
    pub name: String,
    pub description: String,
    pub tool_config: ToolConfig,
    pub step_order: i32,
    pub activation_rule: ActivationRule,
    pub is_offline: bool,
    pub required: bool,
    pub can_revisit: Option<bool>,
    pub request_user_share_permission: Option<bool>,
    pub data_protocol: Option<String>,
}

impl CreateWorkflowStep {
    pub fn columns(&self) -> Vec<WorkflowStepIden> {
        let mut columns = vec![
            WorkflowStepIden::StepOrder,
            WorkflowStepIden::ActivationRule,
            WorkflowStepIden::IsOffline,
            WorkflowStepIden::Required,
        ];

        if self.can_revisit.is_some() {
            columns.push(WorkflowStepIden::CanRevisit);
        }
        if self.request_user_share_permission.is_some() {
            columns.push(WorkflowStepIden::RequestUserSharePermission);
        }

        columns
    }

    pub fn try_values(&self) -> Result<Vec<sea_query::SimpleExpr>, ComhairleError> {
        let activation_rule = serde_json::to_value(self.activation_rule.clone())?.into();
        let mut values = vec![
            self.step_order.into(),
            activation_rule,
            self.is_offline.into(),
            self.required.into(),
        ];

        if let Some(value) = self.can_revisit {
            values.push(value.into());
        }
        if let Some(value) = self.request_user_share_permission {
            values.push(value.into());
        }

        Ok(values)
    }
}

#[instrument(err(Debug), skip(state))]
pub async fn create(
    state: &Arc<ComhairleState>,
    new_workflow_step: &CreateWorkflowStep,
    workflow_id: Uuid,
    primary_locale: &str,
    is_live: bool,
    organization_id: Option<Uuid>,
) -> Result<WorkflowStep, ComhairleError> {
    let mut transaction = state.db.begin().await?;
    let workflow_step = create_in_transaction(
        state,
        &mut transaction,
        new_workflow_step,
        workflow_id,
        primary_locale,
        is_live,
        organization_id,
    )
    .await?;
    transaction.commit().await?;
    Ok(workflow_step)
}

pub async fn create_in_transaction(
    state: &Arc<ComhairleState>,
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    new_workflow_step: &CreateWorkflowStep,
    workflow_id: Uuid,
    primary_locale: &str,
    is_live: bool,
    organization_id: Option<Uuid>,
) -> Result<WorkflowStep, ComhairleError> {
    let translation_scope = translation_scope_for_workflow(&state.db, workflow_id).await?;

    // Lock the workflow row in the transaction to prevent concurrent modifications while creating a new workflow step.
    sqlx::query("SELECT id FROM workflow WHERE id = $1 FOR UPDATE")
        .bind(workflow_id)
        .fetch_one(&mut **transaction)
        .await?;

    // Generate Translations
    let name_translation = new_translation(
        transaction,
        translation_scope,
        primary_locale,
        &new_workflow_step.name,
        TextFormat::Plain,
    )
    .await?;

    let description_translation = new_translation(
        transaction,
        translation_scope,
        primary_locale,
        &new_workflow_step.description,
        TextFormat::Rich,
    )
    .await?;

    let mut columns = new_workflow_step.columns();
    let mut values = new_workflow_step.try_values()?;

    columns.push(WorkflowStepIden::Name);
    values.push(name_translation.id.into());

    columns.push(WorkflowStepIden::Description);
    values.push(description_translation.id.into());

    let mut conn = state.db.acquire().await?;
    demographics::steps::validate_tool_config(
        &mut conn,
        organization_id,
        &new_workflow_step.tool_config,
    )
    .await?;
    drop(conn);

    columns.push(WorkflowStepIden::WorkflowId);
    values.push(workflow_id.into());

    columns.push(WorkflowStepIden::PreviewToolConfig);
    values.push(serde_json::to_value(&new_workflow_step.tool_config)?.into());

    if let Some(data_protocol) = &new_workflow_step.data_protocol {
        let dp_translation = new_translation(
            transaction,
            translation_scope,
            primary_locale,
            data_protocol,
            TextFormat::Rich,
        )
        .await?;
        columns.push(WorkflowStepIden::DataProtocol);
        values.push(dp_translation.id.into());
    }

    if is_live {
        let live_tool_config = demographics::steps::freeze_tool_config(
            &state.db,
            new_workflow_step.tool_config.clone(),
        )
        .await?;
        columns.push(WorkflowStepIden::ToolConfig);
        values.push(serde_json::to_value(&live_tool_config)?.into());
    }

    // Check to see if there is already a
    // workflow set at this order no and if there
    // is make space for the new one
    shift_steps_if_in_conflict(
        transaction,
        &workflow_id,
        new_workflow_step.step_order,
        true,
    )
    .await?;

    // Query to then insert the workflow step in the gap
    let (sql, values) = Query::insert()
        .into_table(WorkflowStepIden::Table)
        .columns(columns)
        .values(values)?
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let workflow_step_result = sqlx::query_as_with::<_, WorkflowStep, _>(&sql, values)
        .fetch_one(&mut **transaction)
        .await?;

    // Backfill user_progress for users already registered on this workflow,
    // so adding a step after registration doesn't leave them without rows
    // and unable to advance.
    user_progress::create_for_workflow_participants(
        transaction,
        &workflow_step_result.id,
        &workflow_id,
    )
    .await?;

    Ok(workflow_step_result)
}

pub async fn translation_scope_for_workflow(
    db: &PgPool,
    workflow_id: Uuid,
) -> Result<TranslationScope, ComhairleError> {
    let workflow = crate::models::workflow::get_by_id(db, &workflow_id).await?;
    let conversation_id = match workflow.conversation_id {
        Some(conversation_id) => conversation_id,
        None => {
            let event_id = workflow.event_id.ok_or_else(|| {
                ComhairleError::BadRequest("Workflow has no resource owner".into())
            })?;
            crate::models::event::get_by_id(db, &event_id)
                .await?
                .conversation_id
        }
    };
    Ok(TranslationScope::Conversation(conversation_id))
}

/// How many steps does this workflow have?
///
/// Used by the seal to tell "finished every step" apart from "there are no steps", which
/// otherwise look identical to `get_current_active_step_for_user`.
#[instrument(err(Debug), skip(db))]
pub async fn count_for_workflow(db: &PgPool, workflow_id: &Uuid) -> Result<i64, ComhairleError> {
    let (sql, values) = Query::select()
        .expr(Expr::col((WorkflowStepIden::Table, WorkflowStepIden::Id)).count())
        .from(WorkflowStepIden::Table)
        .and_where(
            Expr::col((WorkflowStepIden::Table, WorkflowStepIden::WorkflowId)).eq(*workflow_id),
        )
        .build_sqlx(PostgresQueryBuilder);

    let (count,): (i64,) = sqlx::query_as_with(&sql, values).fetch_one(db).await?;

    Ok(count)
}

#[instrument(err(Debug), skip(db))]
pub async fn get_current_active_step_for_user(
    db: &PgPool,
    user_id: &Uuid,
    workflow_id: &Uuid,
) -> Result<Option<WorkflowStep>, ComhairleError> {
    let (sql, values) = Query::select()
        .columns(DEFAULT_COLUMNS.map(|col| (WorkflowStepIden::Table, col)))
        .from(WorkflowStepIden::Table)
        .left_join(
            UserProgressIden::Table,
            Expr::col((WorkflowStepIden::Table, WorkflowStepIden::Id))
                .equals((UserProgressIden::Table, UserProgressIden::WorkflowStepId))
                .and(Expr::col((UserProgressIden::Table, UserProgressIden::UserId)).eq(*user_id)),
        )
        .and_where(
            Expr::col((WorkflowStepIden::Table, WorkflowStepIden::WorkflowId)).eq(*workflow_id),
        )
        .and_where(
            Expr::col((UserProgressIden::Table, UserProgressIden::Status))
                .ne(ProgressStatus::Done)
                .or(Expr::col((UserProgressIden::Table, UserProgressIden::Status)).is_null()),
        )
        .order_by(
            (WorkflowStepIden::Table, WorkflowStepIden::StepOrder),
            sea_query::Order::Asc,
        )
        .limit(1)
        .build_sqlx(PostgresQueryBuilder);

    let result = sqlx::query_as_with::<_, WorkflowStep, _>(&sql, values)
        .fetch_optional(db)
        .await?;

    Ok(result)
}

#[instrument(err(Debug), skip(db))]
pub async fn get_current_active_step_for_user_localised(
    db: &PgPool,
    user_id: &Uuid,
    workflow_id: &Uuid,
) -> Result<Option<LocalizedWorkflowStep>, ComhairleError> {
    let query = Query::select()
        .columns(DEFAULT_COLUMNS.map(|col| (WorkflowStepIden::Table, col)))
        .from(WorkflowStepIden::Table)
        .left_join(
            UserProgressIden::Table,
            Expr::col((WorkflowStepIden::Table, WorkflowStepIden::Id))
                .equals((UserProgressIden::Table, UserProgressIden::WorkflowStepId))
                .and(Expr::col((UserProgressIden::Table, UserProgressIden::UserId)).eq(*user_id)),
        )
        .and_where(
            Expr::col((WorkflowStepIden::Table, WorkflowStepIden::WorkflowId)).eq(*workflow_id),
        )
        .and_where(
            Expr::col((UserProgressIden::Table, UserProgressIden::Status))
                .ne(ProgressStatus::Done)
                .or(Expr::col((UserProgressIden::Table, UserProgressIden::Status)).is_null()),
        )
        .order_by(
            (WorkflowStepIden::Table, WorkflowStepIden::StepOrder),
            sea_query::Order::Asc,
        )
        .limit(1)
        .to_owned();

    let (sql, values) =
        LocalizedWorkflowStep::query_to_localisation(query, "en").build_sqlx(PostgresQueryBuilder);

    let result = sqlx::query_as_with::<_, LocalizedWorkflowStep, _>(&sql, values)
        .fetch_optional(db)
        .await?;

    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;
    use crate::models::conversation::{self, PartialConversation};
    use crate::models::model_test_helpers::{
        get_random_conversation_id, setup_default_app_and_session,
    };
    use crate::models::translations::{
        get_text_translation_by_content_and_locale, new_translation,
    };
    use crate::models::user_progress::UpdateUserProgress;
    use crate::models::{self, workflow};
    use crate::routes::auth::SignupRequest;
    use crate::routes::workflow_steps::dto::WorkflowStepDto;
    use crate::routes::workflows::dto::WorkflowDto;
    use crate::setup_server;
    use crate::test_helpers::{UserSession, test_state};
    use crate::tools::heyform::HeyFormToolConfig;

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_new_step_for_conversation(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let state = Arc::new(test_state().db(pool).call()?);
        let app = setup_server(Arc::clone(&state)).await?;

        let mut session = UserSession::new_admin();
        session.signup(&app).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;

        let (_, workflow_res, _) = session
            .create_random_workflow(&app, &conversation_id.to_string())
            .await?;
        let workflow: WorkflowDto = serde_json::from_value(workflow_res)?;

        let tool_config = ToolConfig::HeyForm(HeyFormToolConfig {
            survey_id: "123".to_string(),
            survey_url: "/test-survey".to_string(),
            admin_user: "admin_user".to_string(),
            admin_password: "admin_pw".to_string(),
            workspace_id: "123".to_string(),
            project_id: "123".to_string(),
            server_url: "http://test.com".to_string(),
        });

        let payload = CreateWorkflowStep {
            name: "test heyform step".to_string(),
            description: "test heyform step".to_string(),
            tool_config,
            step_order: 1,
            activation_rule: ActivationRule::Manual,
            is_offline: false,
            required: true,
            can_revisit: Some(true),
            request_user_share_permission: Some(true),
            data_protocol: None,
        };

        let step = create(
            &Arc::clone(&state),
            &payload,
            workflow.id,
            "en",
            false,
            None,
        )
        .await?;
        let name = get_text_translation_by_content_and_locale(&state.db, &step.name, "en").await?;

        assert!(
            matches!(step.preview_tool_config, ToolConfig::HeyForm(_)),
            "wrong tool_config type"
        );
        assert_eq!(name.content, "test heyform step", "incorrect name");
        assert!(step.can_revisit, "incorrect can_revisit");
        assert!(
            step.request_user_share_permission,
            "incorrect request_user_share_permission"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_step_for_live_conversation(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;

        let _conversation = conversation::update(
            &pool,
            &conversation_id,
            &PartialConversation {
                is_live: Some(true),
                ..Default::default()
            },
        )
        .await?;

        let (_, workflow_res, _) = session
            .create_random_workflow(&app, &conversation_id.to_string())
            .await?;
        let workflow: WorkflowDto = serde_json::from_value(workflow_res)?;
        let steps_res = session
            .create_random_workflow_steps(
                &app,
                &conversation_id.to_string(),
                &workflow.id.to_string(),
                1,
            )
            .await?;
        let step: WorkflowStepDto = serde_json::from_value(steps_res.first().unwrap().to_owned())?;

        assert!(step.tool_config.is_some(), "missing tool_config");
        assert_eq!(
            step.preview_tool_config,
            step.tool_config.unwrap(),
            "tool_config's don't match"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_update_can_revisit_field(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, workflow_res, _) = session
            .create_random_workflow(&app, &conversation_id.to_string())
            .await?;
        let workflow: WorkflowDto = serde_json::from_value(workflow_res)?;
        let steps_res = session
            .create_random_workflow_steps(
                &app,
                &conversation_id.to_string(),
                &workflow.id.to_string(),
                1,
            )
            .await?;
        let step: WorkflowStepDto = serde_json::from_value(steps_res.first().unwrap().to_owned())?;

        assert!(!step.can_revisit, "incorrect can_revisit before update");

        let step = update(
            &pool,
            &step.id,
            &workflow.id,
            &PartialWorkflowStep {
                can_revisit: Some(true),
                ..Default::default()
            },
        )
        .await?;

        assert!(step.can_revisit, "incorrect can_revisit after update");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_update_data_protocol_field(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, workflow_res, _) = session
            .create_random_workflow(&app, &conversation_id.to_string())
            .await?;
        let workflow: WorkflowDto = serde_json::from_value(workflow_res)?;
        let steps_res = session
            .create_random_workflow_steps(
                &app,
                &conversation_id.to_string(),
                &workflow.id.to_string(),
                1,
            )
            .await?;
        let step: WorkflowStepDto = serde_json::from_value(steps_res.first().unwrap().to_owned())?;

        assert!(
            step.data_protocol.is_none(),
            "new steps should fall back to the tool default"
        );

        let text = new_translation(
            &mut *pool.acquire().await?,
            TranslationScope::Conversation(conversation_id),
            "en",
            "<p>Your votes are anonymous.</p>",
            TextFormat::Rich,
        )
        .await?;
        let step = update(
            &pool,
            &step.id,
            &workflow.id,
            &PartialWorkflowStep {
                data_protocol: Some(text.id),
                ..Default::default()
            },
        )
        .await?;

        assert_eq!(step.data_protocol, Some(text.id), "data_protocol not saved");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_localized_steps(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, workflow_res, _) = session
            .create_random_workflow(&app, &conversation_id.to_string())
            .await?;
        let workflow: WorkflowDto = serde_json::from_value(workflow_res)?;
        let _ = session
            .create_random_workflow_steps(
                &app,
                &conversation_id.to_string(),
                &workflow.id.to_string(),
                5,
            )
            .await?;

        let steps = list_localized(&pool, &workflow.id, "en").await?;

        assert_eq!(steps.len(), 5, "incorrect number of steps");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_backfill_user_progress_for_existing_participants_when_step_added(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, workflow_res, _) = session
            .create_random_workflow(&app, &conversation_id.to_string())
            .await?;
        let workflow: WorkflowDto = serde_json::from_value(workflow_res)?;

        // Create a step, register the user, then add another step — the
        // newly added step should produce a user_progress row for the
        // already-registered user.
        let _ = session
            .create_random_workflow_steps(
                &app,
                &conversation_id.to_string(),
                &workflow.id.to_string(),
                1,
            )
            .await?;

        let user = models::users::create_user(
            &SignupRequest {
                username: "backfill_user".to_string(),
                password: "test_pw".to_string(),
                avatar_url: None,
                email: "backfill_email".to_string(),
            },
            &pool,
        )
        .await?;
        workflow::register_user(&pool, &workflow.id, &user).await?;

        let initial_progress =
            models::user_progress::list_for_user_on_workflow(&pool, &user.id, &workflow.id).await?;
        assert_eq!(
            initial_progress.len(),
            1,
            "expected one progress row after register"
        );

        let new_steps_res = session
            .create_random_workflow_steps(
                &app,
                &conversation_id.to_string(),
                &workflow.id.to_string(),
                1,
            )
            .await?;
        let new_step: WorkflowStepDto =
            serde_json::from_value(new_steps_res.first().unwrap().to_owned())?;

        let progress_after =
            models::user_progress::list_for_user_on_workflow(&pool, &user.id, &workflow.id).await?;
        assert_eq!(
            progress_after.len(),
            2,
            "new step should have produced a progress row for the registered user"
        );
        let backfilled = progress_after
            .iter()
            .find(|p| p.workflow_step_id == new_step.id)
            .expect("progress row for newly added step is missing");
        assert_eq!(
            backfilled.status,
            ProgressStatus::NotStarted,
            "backfilled progress should be NotStarted"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_localized_steps_with_user_progress(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let (_, workflow_res, _) = session
            .create_random_workflow(&app, &conversation_id.to_string())
            .await?;
        let workflow: WorkflowDto = serde_json::from_value(workflow_res)?;
        let steps = session
            .create_random_workflow_steps(
                &app,
                &conversation_id.to_string(),
                &workflow.id.to_string(),
                5,
            )
            .await?;
        let first_step: WorkflowStepDto = serde_json::from_value(steps.first().unwrap().clone())?;
        let second_step: WorkflowStepDto = serde_json::from_value(steps.get(1).unwrap().clone())?;
        let user = models::users::create_user(
            &SignupRequest {
                username: "test_user".to_string(),
                password: "test_pw".to_string(),
                avatar_url: None,
                email: "test_email".to_string(),
            },
            &pool,
        )
        .await?;
        workflow::register_user(&pool, &workflow.id, &user).await?;

        let params = UpdateUserProgress {
            status: Some(ProgressStatus::Done),
            ..Default::default()
        };
        models::user_progress::update(&pool, &user.id, &first_step.id, &params).await?;
        let params = UpdateUserProgress {
            status: Some(ProgressStatus::InProgress),
            ..Default::default()
        };
        models::user_progress::update(&pool, &user.id, &second_step.id, &params).await?;

        let steps = list_localized_with_progress(&pool, &workflow.id, "en", &user.id).await?;
        assert_eq!(
            steps[0].status,
            ProgressStatus::Done,
            "incorrect first step progess status"
        );
        assert_eq!(
            steps[1].status,
            ProgressStatus::InProgress,
            "incorrect second step progess status"
        );
        assert_eq!(
            steps[2].status,
            ProgressStatus::NotStarted,
            "incorrect third step progess status"
        );
        assert_eq!(
            steps[3].status,
            ProgressStatus::NotStarted,
            "incorrect fourth step progess status"
        );
        assert_eq!(
            steps[4].status,
            ProgressStatus::NotStarted,
            "incorrect fifth step progess status"
        );

        Ok(())
    }
}
