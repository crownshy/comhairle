use std::sync::Arc;

use aide::axum::ApiRouter;
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ToolConfigSanitize, ToolImpl};
use crate::ComhairleState;
use crate::error::ComhairleError;
use crate::models::translations::TextContentId;

#[derive(Clone, Deserialize, Serialize, Debug, JsonSchema, PartialEq)]
pub struct LearnPage {
    pub text_content_id: TextContentId,
}

#[derive(Clone, Deserialize, Serialize, Debug, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase", tag = "type", content = "content")]
pub enum PageContent {
    Markdown(String),
}

#[derive(Clone, Deserialize, Serialize, Debug, JsonSchema, PartialEq)]
pub struct LocalizedPage {
    pub lang: String,
    #[serde(flatten)]
    pub content: PageContent,
    #[serde(default = "default_requires_validation")]
    pub requires_validation: bool,
}

fn default_requires_validation() -> bool {
    true
}

pub type Page = Vec<LocalizedPage>;

#[derive(Clone, Deserialize, Serialize, Debug, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum LearnPageEntry {
    TextContent(LearnPage),
    Legacy(Page),
}

#[derive(Clone, Deserialize, Serialize, Debug, JsonSchema, PartialEq)]
pub struct LearnToolConfig {
    pub pages: Vec<LearnPageEntry>,
}

impl ToolConfigSanitize for LearnToolConfig {
    fn sanitize(&self) -> Self {
        self.clone()
    }
}

#[derive(PartialEq, Clone, Serialize, Deserialize, Debug, JsonSchema)]
pub struct LearnReport;

#[derive(Clone, Deserialize, Serialize, Debug, JsonSchema)]
pub struct LearnToolSetup {
    pub pages: Vec<LearnPageEntry>,
}

async fn learn_setup(setup_config: &LearnToolSetup) -> Result<LearnToolConfig, ComhairleError> {
    Ok(LearnToolConfig {
        pages: setup_config.pages.clone(),
    })
}

#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone)]
pub struct LearnExIm;

/// Zero-sized marker type for Learn tool implementation
pub struct LearnTool;

#[async_trait]
impl ToolImpl for LearnTool {
    type Config = LearnToolConfig;
    type Setup = LearnToolSetup;
    type Report = LearnReport;
    type ExportImport = LearnExIm;

    async fn setup(
        setup: &Self::Setup,
        _state: &Arc<ComhairleState>,
        _db: &mut sqlx::PgConnection,
        _scope: crate::models::translations::TranslationScope,
        _locale: &str,
    ) -> Result<Self::Config, ComhairleError> {
        learn_setup(setup).await
    }

    async fn clone_tool(
        config: &Self::Config,
        _state: &Arc<ComhairleState>,
    ) -> Result<Self::Config, ComhairleError> {
        // Learn tool is cloneable as-is (static content)
        Ok(config.clone())
    }

    fn sanitize(config: Self::Config) -> Self::Config {
        config.sanitize()
    }

    async fn export_tool(
        _config: &Self::Config,
        _state: &Arc<ComhairleState>,
    ) -> Result<Self::ExportImport, ComhairleError> {
        Err(ComhairleError::NotImplemented(
            "Not implemented for this tool".to_string(),
        ))
    }

    async fn import_tool(
        _config: &Self::ExportImport,
        _state: &Arc<ComhairleState>,
        _context: &mut super::ToolImportContext<'_>,
    ) -> Result<Self::Config, ComhairleError> {
        Err(ComhairleError::NotImplemented(
            "Not implemented for this tool".to_string(),
        ))
    }

    fn routes() -> ApiRouter<Arc<ComhairleState>> {
        // Learn tool has no routes
        ApiRouter::new()
    }
}
