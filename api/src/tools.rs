use std::sync::Arc;

use aide::axum::ApiRouter;
use async_trait::async_trait;
use comhairle_macros::{DbJsonBEnum, TranslatableJson};
use enum_dispatch::enum_dispatch;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ComhairleState;
use crate::error::ComhairleError;
use crate::models::translations::{TextContentId, TranslationScope};
use crate::tools::thinking_space::{
    ThinkingSpaceReport, ThinkingSpaceToolConfig, ThinkingSpaceToolSetup,
};

pub mod demographics;
pub mod elicitation_bot;
pub mod heyform;
pub mod id;
pub mod learn;
pub mod polis;
pub mod prioritization;
pub mod public_report_data;
pub mod stories;
pub mod thinking_space;

use demographics::{
    DemographicFormTool, DemographicFormToolConfig, DemographicFormToolSetup,
    DemographicQuestionTool, DemographicQuestionToolConfig, DemographicQuestionToolSetup,
    DemographicReport,
};
use elicitation_bot::{ElicitationBotReport, ElicitationBotToolConfig, ElicitationBotToolSetup};
use heyform::{HeyFormReport, HeyFormToolConfig, HeyFormToolSetup};
use learn::{LearnReport, LearnToolConfig, LearnToolSetup};
use polis::{PolisReport, PolisToolConfig, PolisToolSetup, PublicPolisConfig};
use prioritization::{PrioritizationReport, PrioritizationToolConfig, PrioritizationToolSetup};
use stories::{StoriesReport, StoriesToolConfig, StoriesToolSetup};

/// Core trait that all tools must implement.
///
/// Note: This trait is NOT object-safe due to associated types,
/// but we use enums with enum_dispatch for dynamic dispatch instead.
#[async_trait]
pub trait ToolImpl: Send + Sync + 'static {
    /// Tool-specific configuration type stored in database
    type Config: Clone + Serialize + DeserializeOwned + JsonSchema + Send + Sync + 'static;

    /// Tool-specific setup/creation parameters
    type Setup: Clone + Serialize + DeserializeOwned + JsonSchema + Send + Sync + 'static;

    /// Tool-specific report structure
    type Report: Serialize + DeserializeOwned + JsonSchema + Send + Sync + 'static;

    /// What a tool needs to recreate itself on import. Holds the content an admin built
    /// (e.g. survey questions) rather than references to remote resources, so an
    /// import creates new resources instead of sharing the original's.
    type ExportImport: Clone + Serialize + DeserializeOwned + JsonSchema + Send + Sync + 'static;

    /// Create and configure a new tool instance
    async fn setup(
        setup: &Self::Setup,
        state: &Arc<ComhairleState>,
        db: &mut sqlx::PgConnection,
        scope: TranslationScope,
        locale: &str,
    ) -> Result<Self::Config, ComhairleError>;

    /// Sync data from tool to common data pool
    async fn sync_data(
        config: &Self::Config,
        state: &Arc<ComhairleState>,
    ) -> Result<(), ComhairleError> {
        // Default: no-op
        let _ = (config, state);
        Ok(())
    }

    /// Clone tool to create new instance with same settings (used for launch)
    async fn clone_tool(
        config: &Self::Config,
        state: &Arc<ComhairleState>,
    ) -> Result<Self::Config, ComhairleError>;

    /// Delete tool and clean up resources
    async fn delete(
        config: &Self::Config,
        state: &Arc<ComhairleState>,
        workflow_step_id: &Uuid,
    ) -> Result<(), ComhairleError> {
        // Default: no-op
        let _ = (config, state, workflow_step_id);
        Ok(())
    }

    /// Register HTTP routes for this tool
    fn routes() -> ApiRouter<Arc<ComhairleState>> {
        // Default: no routes
        ApiRouter::new()
    }

    /// Register background workers/tasks
    async fn register_workers(
        config: &Self::Config,
        state: &Arc<ComhairleState>,
    ) -> Result<(), ComhairleError> {
        // Default: no workers
        let _ = (config, state);
        Ok(())
    }

    /// Build the portable form of this tool for export. May read from the remote
    /// service, but must not create anything; new resources are created on import.
    async fn export_tool(
        config: &Self::Config,
        state: &Arc<ComhairleState>,
    ) -> Result<Self::ExportImport, ComhairleError>;

    /// Build new config an associated resources from export form of this tool.
    async fn import_tool(
        config: &Self::ExportImport,
        state: &Arc<ComhairleState>,
        context: &mut ToolImportContext<'_>,
    ) -> Result<Self::Config, ComhairleError>;

    /// Sanitize config by removing sensitive data
    fn sanitize(config: Self::Config) -> Self::Config;
}

/// Target conversation and transaction for creating imported content.
pub struct ToolImportContext<'a> {
    pub conversation_id: Uuid,
    pub primary_locale: &'a str,
    pub db: &'a mut sqlx::PgConnection,
}

/// Trait for sync operations that can be dispatched via enum_dispatch
#[enum_dispatch]
pub trait ToolConfigSanitize {
    fn sanitize(&self) -> Self;
}

#[derive(
    Clone, Deserialize, Serialize, Debug, JsonSchema, DbJsonBEnum, PartialEq, TranslatableJson,
)]
#[serde(rename_all = "lowercase", tag = "type")]
#[enum_dispatch(ToolConfigSanitize)]
pub enum ToolConfig {
    Polis(PolisToolConfig),
    Learn(LearnToolConfig),
    HeyForm(HeyFormToolConfig),
    Stories(StoriesToolConfig),
    ElicitationBot(ElicitationBotToolConfig),
    #[translatable]
    Prioritization(PrioritizationToolConfig),
    #[translatable]
    ThinkingSpace(ThinkingSpaceToolConfig),
    DemographicQuestion(DemographicQuestionToolConfig),
    DemographicForm(DemographicFormToolConfig),
}

/// What anyone may see of a step's tool before joining. A tool that has something worth
/// showing gets its own struct; the rest show only their `type`.
#[derive(Serialize, Deserialize, Debug, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase", tag = "type")]
pub enum PublicToolConfig {
    Polis(PublicPolisConfig),
    Learn,
    HeyForm,
    Stories,
    ElicitationBot,
    Prioritization,
    ThinkingSpace,
    DemographicQuestion,
    DemographicForm,
}

impl PublicToolConfig {
    /// The tool comes from `preview`, which every step has. Its details come only from
    /// `live`: the preview config names the draft poll, which must not leak before launch.
    pub fn new(preview: &ToolConfig, live: Option<&ToolConfig>) -> Self {
        match preview {
            ToolConfig::Polis(_) => match live {
                Some(ToolConfig::Polis(config)) => Self::Polis(config.into()),
                _ => Self::Polis(PublicPolisConfig::default()),
            },
            ToolConfig::Learn(_) => Self::Learn,
            ToolConfig::HeyForm(_) => Self::HeyForm,
            ToolConfig::Stories(_) => Self::Stories,
            ToolConfig::ElicitationBot(_) => Self::ElicitationBot,
            ToolConfig::Prioritization(_) => Self::Prioritization,
            ToolConfig::ThinkingSpace(_) => Self::ThinkingSpace,
            ToolConfig::DemographicQuestion(_) => Self::DemographicQuestion,
            ToolConfig::DemographicForm(_) => Self::DemographicForm,
        }
    }
}

impl ToolConfig {
    /// The moderation policy the step points at. Only Polis moderates statements today.
    pub fn moderation_policy_id(&self) -> Option<Uuid> {
        match self {
            ToolConfig::Polis(config) => config.moderation_policy_id,
            _ => None,
        }
    }

    /// Sync data from tool to common data pool
    pub async fn sync_data(&self, state: &Arc<ComhairleState>) -> Result<(), ComhairleError> {
        match self {
            ToolConfig::Polis(config) => polis::PolisTool::sync_data(config, state).await,
            ToolConfig::Learn(config) => learn::LearnTool::sync_data(config, state).await,
            ToolConfig::HeyForm(config) => heyform::HeyFormTool::sync_data(config, state).await,
            ToolConfig::Stories(config) => stories::StoriesTool::sync_data(config, state).await,
            ToolConfig::ElicitationBot(config) => {
                elicitation_bot::ElicitationBotTool::sync_data(config, state).await
            }
            ToolConfig::Prioritization(config) => {
                prioritization::PrioritizationTool::sync_data(config, state).await
            }
            ToolConfig::ThinkingSpace(config) => {
                thinking_space::ThinkingSpaceTool::sync_data(config, state).await
            }
            ToolConfig::DemographicQuestion(config) => {
                DemographicQuestionTool::sync_data(config, state).await
            }
            ToolConfig::DemographicForm(config) => {
                DemographicFormTool::sync_data(config, state).await
            }
        }
    }

    /// Clone tool to create new instance (used for launch)
    pub async fn clone_tool(&self, state: &Arc<ComhairleState>) -> Result<Self, ComhairleError> {
        match self {
            ToolConfig::Polis(config) => Ok(ToolConfig::Polis(
                polis::PolisTool::clone_tool(config, state).await?,
            )),
            ToolConfig::Learn(config) => Ok(ToolConfig::Learn(
                learn::LearnTool::clone_tool(config, state).await?,
            )),
            ToolConfig::HeyForm(config) => Ok(ToolConfig::HeyForm(
                heyform::HeyFormTool::clone_tool(config, state).await?,
            )),
            ToolConfig::Stories(config) => Ok(ToolConfig::Stories(
                stories::StoriesTool::clone_tool(config, state).await?,
            )),
            ToolConfig::ElicitationBot(config) => Ok(ToolConfig::ElicitationBot(
                elicitation_bot::ElicitationBotTool::clone_tool(config, state).await?,
            )),
            ToolConfig::Prioritization(config) => Ok(ToolConfig::Prioritization(
                prioritization::PrioritizationTool::clone_tool(config, state).await?,
            )),
            ToolConfig::ThinkingSpace(config) => Ok(ToolConfig::ThinkingSpace(
                thinking_space::ThinkingSpaceTool::clone_tool(config, state).await?,
            )),
            ToolConfig::DemographicQuestion(config) => Ok(ToolConfig::DemographicQuestion(
                DemographicQuestionTool::clone_tool(config, state).await?,
            )),
            ToolConfig::DemographicForm(config) => Ok(ToolConfig::DemographicForm(
                DemographicFormTool::clone_tool(config, state).await?,
            )),
        }
    }

    /// Delete tool and clean up resources
    pub async fn delete(
        &self,
        state: &Arc<ComhairleState>,
        workflow_step_id: &Uuid,
    ) -> Result<(), ComhairleError> {
        match self {
            ToolConfig::Polis(config) => {
                polis::PolisTool::delete(config, state, workflow_step_id).await
            }
            ToolConfig::Learn(config) => {
                learn::LearnTool::delete(config, state, workflow_step_id).await
            }
            ToolConfig::HeyForm(config) => {
                heyform::HeyFormTool::delete(config, state, workflow_step_id).await
            }
            ToolConfig::Stories(config) => {
                stories::StoriesTool::delete(config, state, workflow_step_id).await
            }
            ToolConfig::ElicitationBot(config) => {
                elicitation_bot::ElicitationBotTool::delete(config, state, workflow_step_id).await
            }
            ToolConfig::Prioritization(config) => {
                prioritization::PrioritizationTool::delete(config, state, workflow_step_id).await
            }
            ToolConfig::ThinkingSpace(config) => {
                thinking_space::ThinkingSpaceTool::delete(config, state, workflow_step_id).await
            }
            ToolConfig::DemographicQuestion(config) => {
                DemographicQuestionTool::delete(config, state, workflow_step_id).await
            }
            ToolConfig::DemographicForm(config) => {
                DemographicFormTool::delete(config, state, workflow_step_id).await
            }
        }
    }

    /// Register background workers for this tool config
    pub async fn register_workers(
        &self,
        state: &Arc<ComhairleState>,
    ) -> Result<(), ComhairleError> {
        match self {
            ToolConfig::Polis(config) => polis::PolisTool::register_workers(config, state).await,
            ToolConfig::Learn(config) => learn::LearnTool::register_workers(config, state).await,
            ToolConfig::HeyForm(config) => {
                heyform::HeyFormTool::register_workers(config, state).await
            }
            ToolConfig::Stories(config) => {
                stories::StoriesTool::register_workers(config, state).await
            }
            ToolConfig::ElicitationBot(config) => {
                elicitation_bot::ElicitationBotTool::register_workers(config, state).await
            }
            ToolConfig::Prioritization(config) => {
                prioritization::PrioritizationTool::register_workers(config, state).await
            }
            ToolConfig::ThinkingSpace(config) => {
                thinking_space::ThinkingSpaceTool::register_workers(config, state).await
            }
            ToolConfig::DemographicQuestion(config) => {
                DemographicQuestionTool::register_workers(config, state).await
            }
            ToolConfig::DemographicForm(config) => {
                DemographicFormTool::register_workers(config, state).await
            }
        }
    }

    pub async fn export_tool(
        &self,
        state: &Arc<ComhairleState>,
    ) -> Result<ToolExIm, ComhairleError> {
        match self {
            ToolConfig::Polis(config) => Ok(ToolExIm::Polis(
                polis::PolisTool::export_tool(config, state).await?,
            )),
            ToolConfig::Learn(config) => Ok(ToolExIm::Learn(
                learn::LearnTool::export_tool(config, state).await?,
            )),
            ToolConfig::HeyForm(config) => Ok(ToolExIm::HeyForm(
                heyform::HeyFormTool::export_tool(config, state).await?,
            )),
            ToolConfig::Stories(config) => Ok(ToolExIm::Stories(
                stories::StoriesTool::export_tool(config, state).await?,
            )),
            ToolConfig::ElicitationBot(config) => Ok(ToolExIm::ElicitationBot(
                elicitation_bot::ElicitationBotTool::export_tool(config, state).await?,
            )),
            ToolConfig::Prioritization(config) => Ok(ToolExIm::Prioritization(
                prioritization::PrioritizationTool::export_tool(config, state).await?,
            )),
            ToolConfig::ThinkingSpace(config) => Ok(ToolExIm::ThinkingSpace(
                thinking_space::ThinkingSpaceTool::export_tool(config, state).await?,
            )),
            ToolConfig::DemographicQuestion(config) => Ok(ToolExIm::DemographicQuestion(
                demographics::DemographicQuestionTool::export_tool(config, state).await?,
            )),
            ToolConfig::DemographicForm(config) => Ok(ToolExIm::DemographicForm(
                demographics::DemographicFormTool::export_tool(config, state).await?,
            )),
        }
    }
}

#[derive(Clone, Deserialize, Serialize, Debug, JsonSchema)]
#[serde(rename_all = "lowercase", tag = "type")]
pub enum ToolSetup {
    Polis(PolisToolSetup),
    Learn(LearnToolSetup),
    HeyForm(HeyFormToolSetup),
    Stories(StoriesToolSetup),
    ElicitationBot(ElicitationBotToolSetup),
    Prioritization(PrioritizationToolSetup),
    ThinkingSpace(ThinkingSpaceToolSetup),
    DemographicQuestion(DemographicQuestionToolSetup),
    DemographicForm(DemographicFormToolSetup),
}

impl ToolSetup {
    /// Setup a new tool from setup configuration
    pub async fn setup(
        &self,
        state: &Arc<ComhairleState>,
        db: &mut sqlx::PgConnection,
        scope: TranslationScope,
        locale: &str,
    ) -> Result<ToolConfig, ComhairleError> {
        match self {
            ToolSetup::Polis(setup) => Ok(ToolConfig::Polis(
                polis::PolisTool::setup(setup, state, db, scope, locale).await?,
            )),
            ToolSetup::Learn(setup) => Ok(ToolConfig::Learn(
                learn::LearnTool::setup(setup, state, db, scope, locale).await?,
            )),
            ToolSetup::HeyForm(setup) => Ok(ToolConfig::HeyForm(
                heyform::HeyFormTool::setup(setup, state, db, scope, locale).await?,
            )),
            ToolSetup::Stories(setup) => Ok(ToolConfig::Stories(
                stories::StoriesTool::setup(setup, state, db, scope, locale).await?,
            )),
            ToolSetup::ElicitationBot(setup) => Ok(ToolConfig::ElicitationBot(
                elicitation_bot::ElicitationBotTool::setup(setup, state, db, scope, locale).await?,
            )),
            ToolSetup::Prioritization(setup) => Ok(ToolConfig::Prioritization(
                prioritization::PrioritizationTool::setup(setup, state, db, scope, locale).await?,
            )),
            ToolSetup::ThinkingSpace(setup) => Ok(ToolConfig::ThinkingSpace(
                thinking_space::ThinkingSpaceTool::setup(setup, state, db, scope, locale).await?,
            )),
            ToolSetup::DemographicQuestion(setup) => Ok(ToolConfig::DemographicQuestion(
                DemographicQuestionTool::setup(setup, state, db, scope, locale).await?,
            )),
            ToolSetup::DemographicForm(setup) => Ok(ToolConfig::DemographicForm(
                DemographicFormTool::setup(setup, state, db, scope, locale).await?,
            )),
        }
    }
}

/// Register all tool routes
pub fn router() -> ApiRouter<Arc<ComhairleState>> {
    ApiRouter::new()
        .merge(polis::PolisTool::routes())
        .merge(learn::LearnTool::routes())
        .merge(heyform::HeyFormTool::routes())
        .merge(stories::StoriesTool::routes())
        .merge(elicitation_bot::ElicitationBotTool::routes())
        .merge(prioritization::PrioritizationTool::routes())
        .merge(thinking_space::ThinkingSpaceTool::routes())
        .merge(DemographicQuestionTool::routes())
        .merge(DemographicFormTool::routes())
}

#[derive(PartialEq, Debug, Deserialize, Serialize, Clone, JsonSchema)]
pub enum ReportConfig {
    Polis(PolisReport),
    HeyForm(HeyFormReport),
    Learn(LearnReport),
    Stories(StoriesReport),
    ElicitationBot(ElicitationBotReport),
    Prioritization(PrioritizationReport),
    ThinkingSpace(ThinkingSpaceReport),
    DemographicQuestion(DemographicReport),
    DemographicForm(DemographicReport),
}

/// Exported data for any tool, with one variant per tool's `ExportImport` type.
/// Tagged by `type` like `ToolConfig`, so an import can tell which tool to recreate.
#[derive(Clone, Deserialize, Serialize, Debug, JsonSchema)]
#[serde(rename_all = "lowercase", tag = "type")]
pub enum ToolExIm {
    Polis(<polis::PolisTool as ToolImpl>::ExportImport),
    HeyForm(<heyform::HeyFormTool as ToolImpl>::ExportImport),
    Learn(<learn::LearnTool as ToolImpl>::ExportImport),
    Stories(<stories::StoriesTool as ToolImpl>::ExportImport),
    ElicitationBot(<elicitation_bot::ElicitationBotTool as ToolImpl>::ExportImport),
    Prioritization(<prioritization::PrioritizationTool as ToolImpl>::ExportImport),
    ThinkingSpace(<thinking_space::ThinkingSpaceTool as ToolImpl>::ExportImport),
    DemographicQuestion(<demographics::DemographicQuestionTool as ToolImpl>::ExportImport),
    DemographicForm(<demographics::DemographicFormTool as ToolImpl>::ExportImport),
}

impl ToolExIm {
    pub async fn import_tool(
        &self,
        state: &Arc<ComhairleState>,
        context: &mut ToolImportContext<'_>,
    ) -> Result<ToolConfig, ComhairleError> {
        match self {
            ToolExIm::Polis(export) => polis::PolisTool::import_tool(export, state, context)
                .await
                .map(ToolConfig::Polis),
            ToolExIm::Learn(export) => learn::LearnTool::import_tool(export, state, context)
                .await
                .map(ToolConfig::Learn),
            ToolExIm::HeyForm(export) => heyform::HeyFormTool::import_tool(export, state, context)
                .await
                .map(ToolConfig::HeyForm),
            ToolExIm::Stories(export) => stories::StoriesTool::import_tool(export, state, context)
                .await
                .map(ToolConfig::Stories),
            ToolExIm::ElicitationBot(export) => {
                elicitation_bot::ElicitationBotTool::import_tool(export, state, context)
                    .await
                    .map(ToolConfig::ElicitationBot)
            }
            ToolExIm::Prioritization(export) => {
                prioritization::PrioritizationTool::import_tool(export, state, context)
                    .await
                    .map(ToolConfig::Prioritization)
            }
            ToolExIm::ThinkingSpace(export) => {
                thinking_space::ThinkingSpaceTool::import_tool(export, state, context)
                    .await
                    .map(ToolConfig::ThinkingSpace)
            }
            ToolExIm::DemographicQuestion(export) => {
                demographics::DemographicQuestionTool::import_tool(export, state, context)
                    .await
                    .map(ToolConfig::DemographicQuestion)
            }
            ToolExIm::DemographicForm(export) => {
                demographics::DemographicFormTool::import_tool(export, state, context)
                    .await
                    .map(ToolConfig::DemographicForm)
            }
        }
    }
}
