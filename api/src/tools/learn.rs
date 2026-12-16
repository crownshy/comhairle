use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use aide::axum::ApiRouter;
use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{ToolConfigSanitize, ToolImpl};
use crate::ComhairleState;
use crate::error::ComhairleError;
use crate::models::conversation::Conversation;
use crate::models::translations::TextContentId;
use crate::tools::{ToolExportContext, ToolImportContext};

mod media;

use self::media::LearnMediaExIm;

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
pub struct LearnExIm {
    /// Ordered primary-locale pages. Rich text source-document badges are omitted.
    pages: Vec<String>,
    /// Media library files keyed by their source URL in the rich text.
    media: BTreeMap<String, LearnMediaExIm>,
}

fn rich_document(page: &str) -> Option<Value> {
    let document = serde_json::from_str::<Value>(page).ok()?;
    (document["type"] == "doc").then_some(document)
}

fn remove_source_documents(node: &mut Value) -> bool {
    let needs_block = matches!(
        node["type"].as_str(),
        Some("doc" | "blockquote" | "listItem" | "tableCell" | "tableHeader")
    );
    let Some(children) = node.get_mut("content").and_then(Value::as_array_mut) else {
        return false;
    };
    let previous_len = children.len();
    children.retain(|child| child["type"] != "sourceDocument");
    let mut changed = children.len() != previous_len;
    for child in children.iter_mut() {
        changed |= remove_source_documents(child);
    }
    if changed && children.is_empty() && needs_block {
        children.push(serde_json::json!({"type": "paragraph"}));
    }
    changed
}

fn markdown_sources(page: &str) -> impl Iterator<Item = regex::Match<'_>> {
    static URLS: OnceLock<regex::Regex> = OnceLock::new();
    URLS.get_or_init(|| {
        #[allow(clippy::expect_used, reason = "Manually validated regex compiles")]
        regex::Regex::new(concat!(
            r#"(?im)!\[[^\]\n]*\]\(\s*<?(?P<image>https?://(?:[^\s<>()]|\([^()\s]*\))+)>?(?:\s+["'][^"']*["'])?\s*\)"#,
            r#"|<(?:img|audio|video|source|iframe)\b[^>]*?\bsrc\s*=\s*["'](?P<html>https?://[^"']+)["']"#,
            r#"|^\s{0,3}\[[^\]\n]+\]:\s*<?(?P<reference>https?://[^\s<>]+)>?"#
        )).expect("Failed to compile regex")
    })
    .captures_iter(page)
    .filter_map(|capture| capture.name("image").or_else(|| capture.name("html")).or_else(|| capture.name("reference")))
}

fn visit_media_sources(node: &mut Value, visit: &mut impl FnMut(&mut String)) {
    if matches!(
        node["type"].as_str(),
        Some("image" | "audio" | "video" | "iframe")
    ) && let Some(Value::String(source)) =
        node.get_mut("attrs").and_then(|attrs| attrs.get_mut("src"))
    {
        visit(source);
    }
    if let Some(Value::Array(children)) = node.get_mut("content") {
        for child in children {
            visit_media_sources(child, visit);
        }
    }
}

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
        config: &Self::Config,
        context: &ToolExportContext,
        state: &Arc<ComhairleState>,
    ) -> Result<Self::ExportImport, ComhairleError> {
        let workflow_step =
            crate::models::workflow_step::get_by_id(&state.db, &context.workflow_step_id).await?;

        let workflow =
            crate::models::workflow::get_by_id(&state.db, &workflow_step.workflow_id).await?;

        let conversation = if let Some(conversation_id) = workflow.conversation_id {
            crate::models::conversation::get_by_id(&state.db, &conversation_id).await?
        } else {
            return Err(ComhairleError::ResourceNotFound(
                "Workflow has no associated conversation".into(),
            ));
        };

        Self::export(config, state, &conversation).await
    }

    async fn import_tool(
        config: &Self::ExportImport,
        context: &ToolImportContext,
        state: &Arc<ComhairleState>,
    ) -> Result<Self::Config, ComhairleError> {
        let workflow = crate::models::workflow::get_by_id(&state.db, &context.workflow_id).await?;

        let conversation = if let Some(conversation_id) = workflow.conversation_id {
            crate::models::conversation::get_by_id(&state.db, &conversation_id).await?
        } else {
            return Err(ComhairleError::ResourceNotFound(
                "Workflow has no associated conversation".into(),
            ));
        };

        let user = crate::models::users::get_user_by_id(&context.user_id, &state.db).await?;

        let mut tx = state.db.begin().await?;
        let mut uploaded = Vec::new();
        let can_upload = crate::routes::auth::is_user_admin(state, &user).await;

        match Self::import(
            config,
            state,
            &conversation.owner_id,
            &conversation.primary_locale,
            &mut tx,
            can_upload,
            &mut uploaded,
        )
        .await
        {
            Ok(result) => Ok(result),
            Err(error) => {
                // Cleanup uploaded media
                if let Err(cleanup_error) =
                    cleanup_imported_media(state, uploaded.as_slice(), true).await
                {
                    return Err(ComhairleError::CorruptedData(format!(
                        "Step import failed ({error}); media cleanup failed ({cleanup_error})"
                    )));
                }
                Err(error)
            }
        }
    }

    fn routes() -> ApiRouter<Arc<ComhairleState>> {
        ApiRouter::new()
    }
}

async fn cleanup_imported_media(
    state: &ComhairleState,
    uploaded: &[String],
    check_committed: bool,
) -> Result<(), ComhairleError> {
    if uploaded.is_empty() {
        return Ok(());
    }
    let storage = state.required_bulk_storage_service()?;
    let mut failures = false;
    for key in uploaded {
        if check_committed {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM media WHERE storage_key = $1)")
                    .bind(key)
                    .fetch_one(&state.db)
                    .await?;
            if exists {
                continue;
            }
        }
        if let Err(error) = storage.delete_file(key).await {
            tracing::error!(%key, %error, "Failed to remove imported media");
            failures = true;
        }
    }
    if failures {
        return Err(ComhairleError::CorruptedData(
            "Could not remove all media from failed Step import; check server logs".into(),
        ));
    }
    Ok(())
}

impl LearnTool {
    pub async fn export(
        config: &LearnToolConfig,
        state: &Arc<ComhairleState>,
        conversation: &Conversation,
    ) -> Result<LearnExIm, ComhairleError> {
        let mut pages = Vec::with_capacity(config.pages.len());
        let mut sources = BTreeSet::new();
        for page in &config.pages {
            if let LearnPageEntry::TextContent(page) = page {
                let text = crate::models::translations::get_text_content_by_id(
                    &state.db,
                    &page.text_content_id,
                )
                .await?;
                if text.conversation_id != Some(conversation.id) {
                    return Err(ComhairleError::CorruptedData(format!(
                        "Learn page {} is not scoped to its conversation",
                        page.text_content_id.as_uuid()
                    )));
                }
            }
            let mut content = crate::routes::documents::resolve_page_raw(
                &state.db,
                page,
                &conversation.primary_locale,
                false,
            )
            .await?
            .ok_or_else(|| {
                ComhairleError::CorruptedData(format!(
                    "Learn page has no content for primary locale {}",
                    conversation.primary_locale
                ))
            })?
            .content;
            if let Some(mut document) = rich_document(&content) {
                let changed = remove_source_documents(&mut document);
                visit_media_sources(&mut document, &mut |source| {
                    sources.insert(source.clone());
                });
                if changed {
                    content = document.to_string();
                }
            } else {
                sources.extend(markdown_sources(&content).map(|found| found.as_str().to_owned()));
            }
            pages.push(content);
        }

        let mut media = BTreeMap::new();
        for source in sources {
            if let Some(file) = LearnMediaExIm::export(state, &source).await? {
                media.insert(source, file);
            }
        }
        Ok(LearnExIm { pages, media })
    }

    pub async fn import(
        config: &LearnExIm,
        state: &Arc<ComhairleState>,
        owner_id: &Uuid,
        locale: &str,
        transaction: &mut sqlx::PgConnection,
        can_upload: bool,
        uploaded: &mut Vec<String>,
    ) -> Result<LearnToolConfig, ComhairleError> {
        let mut referenced = BTreeSet::new();
        for page in &config.pages {
            if let Some(mut document) = rich_document(page) {
                visit_media_sources(&mut document, &mut |source| {
                    referenced.insert(source.clone());
                });
            } else {
                referenced.extend(markdown_sources(page).map(|found| found.as_str().to_owned()));
            }
        }
        for (source, file) in &config.media {
            if !referenced.contains(source) {
                return Err(ComhairleError::BadRequest(format!(
                    "Unreferenced Learn media: {source}"
                )));
            }
            file.validate()?;
        }
        let mut urls = BTreeMap::new();
        for (source, file) in &config.media {
            urls.insert(
                source.as_str(),
                file.import(state, owner_id, transaction, can_upload, uploaded)
                    .await?,
            );
        }

        let pages = config
            .pages
            .iter()
            .map(|page| {
                let mut content = page.clone();
                if let Some(mut document) = rich_document(page) {
                    let mut changed = false;
                    visit_media_sources(&mut document, &mut |source| {
                        if let Some(url) = urls.get(source.as_str()) {
                            source.clone_from(url);
                            changed = true;
                        }
                    });
                    if changed {
                        content = document.to_string();
                    }
                } else {
                    let mut rewritten = String::new();
                    let mut start = 0;
                    for source in markdown_sources(page) {
                        rewritten.push_str(&page[start..source.start()]);
                        rewritten.push_str(
                            urls.get(source.as_str())
                                .map(String::as_str)
                                .unwrap_or(source.as_str()),
                        );
                        start = source.end();
                    }
                    rewritten.push_str(&page[start..]);
                    content = rewritten;
                }
                // The Learn editor and participant view both consume inline pages.
                LearnPageEntry::Legacy(vec![LocalizedPage {
                    lang: locale.to_owned(),
                    content: PageContent::Markdown(content),
                    requires_validation: false,
                }])
            })
            .collect();
        Ok(LearnToolConfig { pages })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BulkStorageServiceConfig;
    use crate::test_helpers::{test_config, test_state};

    #[test]
    fn removes_document_badges_without_changing_other_content() {
        let mut document = serde_json::json!({
            "type": "doc",
            "content": [
                {"type": "paragraph", "content": [
                    {"type": "text", "text": "Keep this ", "marks": [{"type": "bold"}]},
                    {"type": "text", "text": "text"}
                ]},
                {"type": "sourceDocument", "attrs": {"documentId": "document-1"}},
                {"type": "blockquote", "content": [
                    {"type": "sourceDocument", "attrs": {"documentId": "document-2"}}
                ]},
                {"type": "image", "attrs": {"src": "https://example.test/image.png"}}
            ]
        });
        assert!(remove_source_documents(&mut document));
        assert_eq!(
            document,
            serde_json::json!({
                "type": "doc",
                "content": [
                    {"type": "paragraph", "content": [
                        {"type": "text", "text": "Keep this ", "marks": [{"type": "bold"}]},
                        {"type": "text", "text": "text"}
                    ]},
                    {"type": "blockquote", "content": [{"type": "paragraph"}]},
                    {"type": "image", "attrs": {"src": "https://example.test/image.png"}}
                ]
            })
        );
        assert!(!remove_source_documents(&mut document));
        let mut only_badge = serde_json::json!({
            "type": "doc",
            "content": [{"type": "sourceDocument", "attrs": {"documentId": "document-3"}}]
        });
        assert!(remove_source_documents(&mut only_badge));
        assert_eq!(
            only_badge,
            serde_json::json!({"type": "doc", "content": [{"type": "paragraph"}]})
        );
    }

    #[test]
    fn finds_markdown_media_without_rewriting_plain_text_urls() {
        let content = concat!(
            "Plain: https://bucket.s3.amazonaws.com/text.png\n",
            "![alt](https://bucket.s3.amazonaws.com/a(b).png)\n",
            "<video controls src=\"https://bucket.s3.amazonaws.com/clip.mp4\"></video>\n",
            "[photo]: https://bucket.s3.amazonaws.com/photo.png\n",
        );
        assert_eq!(
            markdown_sources(content)
                .map(|item| item.as_str())
                .collect::<Vec<_>>(),
            vec![
                "https://bucket.s3.amazonaws.com/a(b).png",
                "https://bucket.s3.amazonaws.com/clip.mp4",
                "https://bucket.s3.amazonaws.com/photo.png",
            ]
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn missing_media_requires_library_upload_permission(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut settings = test_config()?;
        settings.bulk_storage_service = Some(BulkStorageServiceConfig {
            store_name: "target".into(),
        });
        let state = Arc::new(test_state().db(pool.clone()).config(settings).call()?);
        let export: LearnExIm = serde_json::from_value(serde_json::json!({
            "pages": ["![image](https://source.s3.amazonaws.com/image.png)"],
            "media": {
                "https://source.s3.amazonaws.com/image.png": {
                    "filename": "image.png", "name": "Image", "alt": "",
                    "content_type": "image/png", "data": "AQID",
                    "sha256": "039058c6f2c0cb492c533b0a4d14ef77cc0f78abccced5287d84a1a2011cfb81"
                }
            }
        }))?;
        let mut transaction = pool.begin().await?;
        let mut uploaded = Vec::new();
        let result = LearnTool::import(
            &export,
            &state,
            &Uuid::new_v4(),
            "en",
            &mut transaction,
            false,
            &mut uploaded,
        )
        .await;
        assert!(matches!(result, Err(ComhairleError::UserNotAuthorized)));
        assert!(uploaded.is_empty());
        Ok(())
    }
}
