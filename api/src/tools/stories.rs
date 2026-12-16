use std::sync::Arc;

use aide::axum::ApiRouter;
use aide::axum::routing::{get_with, post_with};
use async_trait::async_trait;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{ToolConfigSanitize, ToolImpl};
use crate::ComhairleState;
use crate::error::ComhairleError;
use crate::tools::{ToolExportContext, ToolImportContext};

#[derive(Debug, Default, JsonSchema, Serialize, Deserialize, Clone, PartialEq)]
pub struct StoriesToolConfig {
    pub max_time: i32,
    pub to_see: i32,
}

#[derive(PartialEq, Debug, Default, JsonSchema, Serialize, Deserialize, Clone)]
pub struct StoriesReport;

#[derive(Debug, Default, JsonSchema, Serialize, Deserialize, Clone)]
pub struct StoriesToolSetup {
    pub max_time: i32,
    pub to_see: i32,
}

async fn stories_setup(config: &StoriesToolSetup) -> Result<StoriesToolConfig, ComhairleError> {
    Ok(StoriesToolConfig {
        max_time: config.max_time,
        to_see: config.to_see,
    })
}

impl ToolConfigSanitize for StoriesToolConfig {
    fn sanitize(&self) -> Self {
        self.clone()
    }
}

#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone)]
pub struct StoriesExIm;

/// Zero-sized marker type for Stories tool implementation
pub struct StoriesTool;

#[async_trait]
impl ToolImpl for StoriesTool {
    type Config = StoriesToolConfig;
    type Setup = StoriesToolSetup;
    type Report = StoriesReport;
    type ExportImport = StoriesExIm;

    async fn setup(
        setup: &Self::Setup,
        _state: &Arc<ComhairleState>,
        _db: &mut sqlx::PgConnection,
        _scope: crate::models::translations::TranslationScope,
        _locale: &str,
    ) -> Result<Self::Config, ComhairleError> {
        stories_setup(setup).await
    }

    async fn clone_tool(
        config: &Self::Config,
        _state: &Arc<ComhairleState>,
    ) -> Result<Self::Config, ComhairleError> {
        // Stories tool is cloneable as-is (no external state)
        Ok(config.clone())
    }

    fn sanitize(config: Self::Config) -> Self::Config {
        config.sanitize()
    }

    async fn export_tool(
        _config: &Self::Config,
        _context: &ToolExportContext,
        _state: &Arc<ComhairleState>,
    ) -> Result<Self::ExportImport, ComhairleError> {
        Err(ComhairleError::NotImplemented(
            "Not implemented for this tool".to_string(),
        ))
    }

    async fn import_tool(
        _config: &Self::ExportImport,
        _context: &ToolImportContext,
        _state: &Arc<ComhairleState>,
    ) -> Result<Self::Config, ComhairleError> {
        Err(ComhairleError::NotImplemented(
            "Not implemented for this tool".to_string(),
        ))
    }

    fn routes() -> ApiRouter<Arc<ComhairleState>> {
        routes()
    }
}

/// Helper function to create routes (kept for backwards compatibility)
pub fn routes() -> ApiRouter<Arc<ComhairleState>> {
    stories_routes()
}

#[derive(Serialize, Deserialize, Debug, JsonSchema)]
pub struct Story {
    pub id: Uuid,
    pub video_id: Uuid,
    pub user_id: Uuid,
    pub transcript_id: Option<Uuid>,
    pub workflow_step_id: Uuid,
}

async fn get_stories(
    State(_state): State<Arc<ComhairleState>>,
    Path(_workflow_step_id): Path<Uuid>,
) -> Result<(StatusCode, Json<Vec<Story>>), ComhairleError> {
    Ok((StatusCode::OK, Json(vec![])))
}

async fn save_story(
    State(_state): State<Arc<ComhairleState>>,
    Path(_workflow_step_id): Path<Uuid>,
) -> Result<(StatusCode, Json<Vec<Story>>), ComhairleError> {
    Ok((StatusCode::OK, Json(vec![])))
}

async fn get_story(
    State(_state): State<Arc<ComhairleState>>,
    Path(_workflow_step_id): Path<Uuid>,
) -> Result<(StatusCode, Json<Vec<Story>>), ComhairleError> {
    Ok((StatusCode::OK, Json(vec![])))
}

fn stories_routes() -> ApiRouter<Arc<ComhairleState>> {
    ApiRouter::new()
        .api_route(
            "/stories/workflow_step/{workflow_step_id}",
            get_with(get_stories, |op| {
                op.id("GetStories")
                    .tag("Tools")
                    .summary(
                        "Returns stories for the current workflow step if it is a stories endpoint",
                    )
                    .description(
                        "Returns stories for the current workflow step if it is a stories endpoint",
                    )
                    .response::<201, Json<Vec<Story>>>()
            }),
        )
        .api_route(
            "/stories/workflow_step/{workflow_step_id}",
            post_with(save_story, |op| {
                op.id("SaveStory")
                    .tag("Tools")
                    .summary("Record a user story for the current user and workflow step")
                    .description("Record a user story for the current user and workflow step")
            }),
        )
        .api_route(
            "/stories/{story_id}",
            get_with(get_story, |op| {
                op.id("GetStory")
                    .tag("Tools")
                    .summary("Get a story by id")
                    .description("Returns a story by id")
                    .response::<201, Json<Story>>()
            }),
        )
}
