use std::collections::HashMap;
use std::sync::Arc;

use aide::axum::ApiRouter;
use aide::axum::routing::{delete_with, get_with, post_with, put_with};
use async_trait::async_trait;
use axum::Extension;
use axum::body::{Body, Bytes};
use axum::extract::{FromRequest, FromRequestParts, Json, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware::{Next, from_fn_with_state};
use axum::response::Response;
use schemars::JsonSchema;
use sensemakar_jobs::WikiPollSummaryJob;
use sensemakar_types::{WikiPollData, WikiPollStatement, WikiPollVoteSummary};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::{info, instrument};
use uuid::Uuid;

mod public_report;

use super::{ToolConfig, ToolConfigSanitize, ToolImpl};
use crate::ComhairleState;
use crate::error::ComhairleError;
use crate::models::job::CreateJob;
use crate::models::moderation_policy::{self, PublishedReason};
use crate::models::pagination::{PageOptions, PaginatedResults};
use crate::models::permissions::conversation::Action;
use crate::models::polis_moderation_event::{
    self, ModerationAction, PolisModerationEvent, StatusChange,
};
use crate::models::polis_statement_aux::{
    CreateDerivedStatement, CreatePolisStatementAux, PolisStatementAux,
    PolisStatementAuxFilterOptions, ThemeStatistic, UpdatePolisStatementAux, UpsertFromPolis,
};
use crate::models::polis_statement_translation::PolisStatementTranslation;
use crate::models::wikipoll_conversation_summary::WikiPollConversationSummary;
use crate::models::{self, polis_statement_aux};
use crate::routes::auth::{RequiredAdminUser, RequiredUser};
use crate::wiki_poll_service::polis_service::WikiPollReport;
use crate::wiki_poll_service::{
    ModerationStatus, ReportScope, WikiPoll, WikiPollComment, WikiPollConfigUpdate, WikiPollLogin,
    WikiPollService,
};

#[derive(Deserialize)]
struct PolisWorkflowStepPermissionBody {
    workflow_step_id: Uuid,
}

async fn authorize_polis_workflow_step(
    State(action): State<Action>,
    Extension(state): Extension<Arc<ComhairleState>>,
    request: Request,
    next: Next,
) -> Result<Response, ComhairleError> {
    let (mut parts, body) = request.into_parts();

    let RequiredUser(user) = RequiredUser::from_request_parts(&mut parts, &state).await?;

    let body_bytes = Bytes::from_request(Request::from_parts(parts.clone(), body), &state)
        .await
        .map_err(|error| ComhairleError::BadRequest(error.to_string()))?;

    let target_workflow_step: PolisWorkflowStepPermissionBody = serde_json::from_slice(&body_bytes)
        .map_err(|error| ComhairleError::BadRequest(error.to_string()))?;

    polis_statement_aux::check_can_perform(
        &state,
        &user,
        &target_workflow_step.workflow_step_id,
        action,
    )
    .await?;

    Ok(next
        .run(Request::from_parts(parts, Body::from(body_bytes)))
        .await)
}

async fn authorize_polis_statement(
    State(action): State<Action>,
    Extension(state): Extension<Arc<ComhairleState>>,
    request: Request,
    next: Next,
) -> Result<Response, ComhairleError> {
    let (mut parts, body) = request.into_parts();

    let RequiredUser(user) = RequiredUser::from_request_parts(&mut parts, &state).await?;

    let Path(statement_id) = Path::<Uuid>::from_request_parts(&mut parts, &state).await?;

    let statement = polis_statement_aux::get_by_id(&state.db, &statement_id).await?;

    polis_statement_aux::check_can_perform(&state, &user, &statement.workflow_step_id, action)
        .await?;

    parts.extensions.insert(statement);

    Ok(next.run(Request::from_parts(parts, body)).await)
}

#[derive(Clone, Debug)]
struct AuthorizedPolisStatementBatch {
    workflow_step_id: Uuid,
    rows: Vec<PolisStatementAux>,
}

async fn authorize_polis_statement_batch(
    State(action): State<Action>,
    Extension(state): Extension<Arc<ComhairleState>>,
    request: Request,
    next: Next,
) -> Result<Response, ComhairleError> {
    let (mut parts, body) = request.into_parts();

    let RequiredUser(user) = RequiredUser::from_request_parts(&mut parts, &state).await?;

    let body_bytes = Bytes::from_request(Request::from_parts(parts.clone(), body), &state)
        .await
        .map_err(|error| ComhairleError::BadRequest(error.to_string()))?;

    let target: ModerateStatementAuxBatchRequest = serde_json::from_slice(&body_bytes)
        .map_err(|error| ComhairleError::BadRequest(error.to_string()))?;

    if target.ids.is_empty() {
        return Err(ComhairleError::BadRequest("ids must not be empty".into()));
    }

    let rows = polis_statement_aux::list(
        &state.db,
        None,
        None,
        PolisStatementAuxFilterOptions::by_ids(target.ids.clone()),
    )
    .await?;

    if rows.len() != target.ids.len() {
        return Err(ComhairleError::BadRequest(
            "one or more statement ids do not exist".into(),
        ));
    }

    let workflow_step_id = rows
        .first()
        .ok_or_else(|| ComhairleError::BadRequest("ids must not be empty".into()))?
        .workflow_step_id;

    if rows
        .iter()
        .any(|row| row.workflow_step_id != workflow_step_id)
    {
        return Err(ComhairleError::BadRequest(
            "all statements must belong to the same workflow step".into(),
        ));
    }

    polis_statement_aux::check_can_perform(&state, &user, &workflow_step_id, action).await?;

    parts.extensions.insert(AuthorizedPolisStatementBatch {
        workflow_step_id,
        rows,
    });

    Ok(next
        .run(Request::from_parts(parts, Body::from(body_bytes)))
        .await)
}

#[derive(Clone, Serialize, Deserialize, Debug, JsonSchema, PartialEq)]
pub struct PolisToolConfig {
    pub server_url: String,
    pub poll_id: String,
    pub admin_user: String,
    pub admin_password: String,
    pub required_votes: Option<i32>,
    #[serde(default = "default_true")]
    pub show_remaining_statements: bool,
    /// Off by default so steps set up before first-timer onboarding (ADR-0062)
    /// keep their voting flow unchanged.
    #[serde(default)]
    pub show_onboarding: bool,
    // Mirror of the Polis conversation config. These are written through to
    // Polis via PolisUpdateConfig AND stored here so the Setup tab can pre-fill
    // them (Polis exposes no read path for topic/description/is_active/
    // strict_moderation).
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub is_active: Option<bool>,
    #[serde(default)]
    pub strict_moderation: Option<bool>,
    /// Reasons offered when rejecting a statement. None means the built-in
    /// defaults in models::moderation_policy::DEFAULT_REASONS.
    #[serde(default)]
    pub moderation_policy_id: Option<Uuid>,
    #[serde(default = "default_true")]
    pub notify_moderators: bool,
}

fn default_true() -> bool {
    true
}

impl ToolConfigSanitize for PolisToolConfig {
    fn sanitize(&self) -> Self {
        Self {
            admin_user: "".into(),
            admin_password: "".into(),
            server_url: self.server_url.clone(),
            poll_id: self.poll_id.clone(),
            required_votes: self.required_votes,
            show_remaining_statements: self.show_remaining_statements,
            show_onboarding: self.show_onboarding,
            topic: self.topic.clone(),
            description: self.description.clone(),
            is_active: self.is_active,
            strict_moderation: self.strict_moderation,
            moderation_policy_id: self.moderation_policy_id,
            notify_moderators: self.notify_moderators,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, JsonSchema)]
pub struct PolisToolSetup {
    pub topic: String,
    pub required_votes: Option<i32>,
    #[serde(default = "default_true")]
    pub show_remaining_statements: bool,
}

#[derive(PartialEq, Clone, Serialize, Deserialize, Debug, JsonSchema)]
pub struct PolisReport;

#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone)]
pub struct PolisExIm {
    pub seed_statements: Vec<String>,
    pub topic: Option<String>,
    pub description: Option<String>,
    pub strict_moderation: Option<bool>,
    pub notify_moderators: bool,
    pub required_votes: Option<i32>,
    pub show_remaining_statements: bool,
    pub show_onboarding: bool,
}

/// Zero-sized marker type for Polis tool implementation
pub struct PolisTool;

#[async_trait]
impl ToolImpl for PolisTool {
    type Config = PolisToolConfig;
    type Setup = PolisToolSetup;
    type Report = PolisReport;
    type ExportImport = PolisExIm;

    async fn setup(
        setup: &Self::Setup,
        state: &Arc<ComhairleState>,
        _db: &mut sqlx::PgConnection,
        _scope: crate::models::translations::TranslationScope,
        _locale: &str,
    ) -> Result<Self::Config, ComhairleError> {
        // Delegate to existing setup function
        polis_setup(
            setup,
            &PolisPollSettings::default(),
            &state.config.polis_url,
            &state.wiki_poll_service,
        )
        .await
    }

    async fn clone_tool(
        config: &Self::Config,
        state: &Arc<ComhairleState>,
    ) -> Result<Self::Config, ComhairleError> {
        // Delegate to existing launch function
        launch(config, &state.wiki_poll_service).await
    }

    fn sanitize(config: Self::Config) -> Self::Config {
        config.sanitize()
    }

    async fn delete(
        config: &Self::Config,
        state: &Arc<ComhairleState>,
        _workflow_step_id: &Uuid,
    ) -> Result<(), ComhairleError> {
        let auth_cookies = state
            .wiki_poll_service
            .login(&WikiPollLogin {
                email: config.admin_user.clone(),
                password: config.admin_password.clone(),
            })
            .await?;

        let _poll = state
            .wiki_poll_service
            .delete_poll(&config.poll_id, &auth_cookies)
            .await?;

        Ok(())
    }

    async fn export_tool(
        config: &Self::Config,
        state: &Arc<ComhairleState>,
    ) -> Result<Self::ExportImport, ComhairleError> {
        let seed_statements = get_seed_statements(config, &state.wiki_poll_service).await?;

        Ok(PolisExIm {
            seed_statements,
            topic: config.topic.clone(),
            description: config.description.clone(),
            strict_moderation: config.strict_moderation,
            notify_moderators: config.notify_moderators,
            required_votes: config.required_votes,
            show_remaining_statements: config.show_remaining_statements,
            show_onboarding: config.show_onboarding,
        })
    }

    async fn import_tool(
        config: &Self::ExportImport,
        state: &Arc<ComhairleState>,
        _context: &mut super::ToolImportContext<'_>,
    ) -> Result<Self::Config, ComhairleError> {
        let poll_config = polis_setup(
            &PolisToolSetup {
                topic: String::new(),
                required_votes: config.required_votes,
                show_remaining_statements: config.show_remaining_statements,
            },
            &PolisPollSettings {
                topic: config.topic.clone(),
                description: config.description.clone(),
                strict_moderation: config.strict_moderation.unwrap_or(true),
                notify_moderators: config.notify_moderators,
            },
            &state.config.polis_url,
            &state.wiki_poll_service,
        )
        .await?;

        let poll_config = PolisToolConfig {
            required_votes: config.required_votes,
            show_onboarding: config.show_onboarding,
            ..poll_config
        };
        post_seed_statements(
            &poll_config,
            &config.seed_statements,
            &state.wiki_poll_service,
        )
        .await?;
        Ok(poll_config)
    }

    fn routes() -> ApiRouter<Arc<ComhairleState>> {
        ApiRouter::new()
            .merge(public_report::routes())
            .api_route(
                "/polis/report_data",
                get_with(get_report_data, |op| {
                    op.id("PolisGetReportData")
                        .tag("Tools")
                        .summary("Get Polis report data for a workflow step")
                        .description("Fetches the polis data export for a given workflow step")
                        .response::<200, Json<WikiPollReport>>()
                }),
            )
            .api_route(
                "/polis/vote_count",
                get_with(get_user_vote_count, |op| {
                    op.id("PolisGetUserVoteCount")
                        .tag("Tools")
                        .summary("Get the calling participant's vote count for a step")
                        .description(
                            "Counts the votes the authenticated participant has cast in the \
                             Polis poll for the given workflow step, mapping their comhairle \
                             user id to the Polis participant via xids. Used to seed the \
                             required-votes progress from server data.",
                        )
                        .response::<200, Json<VoteCountResponse>>()
                }),
            )
            .api_route(
                "/polis/moderation_policy",
                get_with(get_published_moderation_policy, |op| {
                    op.id("PolisGetPublishedModerationPolicy")
                        .tag("Tools")
                        .summary("Get the moderation policy participants can read for a step")
                        .description(
                            "Lists the reject reasons (label and description) the step's \
                             moderators pick from, so participants can read the rules before \
                             they write a statement. Reads the draft config when preview is \
                             set or the step isn't launched.",
                        )
                        .response::<200, Json<Vec<PublishedReason>>>()
                }),
            )
            .api_route(
                "/polis/config",
                put_with(update_polis_config, |op| {
                    op.id("PolisUpdateConfig")
                        .tag("Tools")
                        .summary("Update the Polis conversation configuration")
                        .description(
                            "Proxies topic, description, strict_moderation and is_active to the \
                             Polis conversation via the server-side admin session. Only provided \
                             fields are written.",
                        )
                        .response::<200, Json<WikiPoll>>()
                })
                .route_layer(from_fn_with_state(
                    Action::Update,
                    authorize_polis_workflow_step,
                )),
            )
            .api_route(
                "/polis/seed",
                post_with(post_seed, |op| {
                    op.id("PolisPostSeed")
                        .tag("Tools")
                        .summary("Post a seed statement to the Polis conversation")
                        .description(
                            "Posts a moderator-authored seed statement (is_seed) to the active \
                             Polis poll via the server-side admin session. Re-sync to surface it \
                             in the local statement_aux table.",
                        )
                        .response::<201, Json<PostSeedResponse>>()
                })
                .route_layer(from_fn_with_state(
                    Action::Update,
                    authorize_polis_workflow_step,
                )),
            )
            .api_route(
                "/polis/statement_aux",
                post_with(create_statement_aux, |op| {
                    op.id("PolisCreateStatementAux")
                        .tag("Tools")
                        .summary("Create auxiliary data for a Polis statement")
                        .description(
                            "Creates a polis_statement_aux row capturing statement text, \
                             moderation status, themes and the visible statement at \
                             submission time",
                        )
                        .response::<201, Json<PolisStatementAux>>()
                }),
            )
            .api_route(
                "/polis/statement_aux/{id}",
                put_with(update_statement_aux, |op| {
                    op.id("PolisUpdateStatementAux")
                        .tag("Tools")
                        .summary("Update auxiliary data for a Polis statement")
                        .description(
                            "Updates statement_text, moderation_status, themes, \
                             visible_statement_when_submitted, or moderation_reason",
                        )
                        .response::<200, Json<PolisStatementAux>>()
                }),
            )
            .api_route(
                "/polis/statement_aux",
                get_with(list_statement_aux, |op| {
                    op.id("PolisListStatementAux")
                        .tag("Tools")
                        .summary("List polis_statement_aux rows for a poll")
                        .description(
                            "Returns auxiliary statement data filtered by workflow_step_id \
                             and/or polis_conversation_id (at least one is required)",
                        )
                        .response::<200, Json<Vec<PolisStatementAux>>>()
                }),
            )
            .api_route(
                "/polis/statement_aux/sync",
                post_with(sync_statement_aux, |op| {
                    op.id("PolisSyncStatementAux")
                        .tag("Tools")
                        .summary("Sync polis_statement_aux with the live Polis poll")
                        .description(
                            "Fetches comments and xid mappings from Polis and upserts a row \
                             per statement. Existing rows have their statement_text and \
                             is_seed refreshed; moderation_status, moderation_reason, themes, \
                             visible_statement_when_submitted and user_id are preserved. \
                             Requires conversation update or moderation permission.",
                        )
                        .response::<200, Json<SyncStatementAuxResponse>>()
                }),
            )
            .api_route(
                "/polis/statement_aux/localized",
                get_with(localized_statement, |op| {
                    op.id("PolisGetLocalizedStatement")
                        .tag("Tools")
                        .summary("Resolve a Polis statement into a participant's locale")
                        .description(
                            "Returns the statement text to display for a live Polis \
                             statement in the requested locale: the stored translation \
                             when one exists, otherwise the original. Carries \
                             is_translation, original_text and source_locale so the UI \
                             can indicate a translation and reveal the source.",
                        )
                        .response::<200, Json<LocalizedStatement>>()
                }),
            )
            .api_route(
                "/polis/statement_aux/{id}/translations",
                get_with(list_statement_translations, |op| {
                    op.id("PolisListStatementTranslations")
                        .tag("Tools")
                        .summary("List machine translations for a Polis statement")
                        .description(
                            "Returns the stored translations of a statement into the \
                             conversation's supported languages. Each carries ai_generated \
                             and requires_validation flags.",
                        )
                        .response::<200, Json<Vec<PolisStatementTranslation>>>()
                }),
            )
            .api_route(
                "/polis/statement_translation",
                get_with(list_step_statement_translations, |op| {
                    op.id("PolisListStepStatementTranslations")
                        .tag("Tools")
                        .summary("List machine translations for every statement in a step")
                        .description(
                            "Returns the stored translations of all statements in a \
                             workflow step, so the moderation queue can show them in one \
                             request. Each carries ai_generated and requires_validation flags.",
                        )
                        .response::<200, Json<Vec<PolisStatementTranslation>>>()
                }),
            )
            .api_route(
                "/polis/statement_translation/{id}",
                put_with(update_statement_translation, |op| {
                    op.id("PolisUpdateStatementTranslation")
                        .tag("Tools")
                        .summary("Correct a stored Polis statement translation")
                        .description(
                            "Overwrites a translation's content with an admin-provided \
                             correction. Clears ai_generated and requires_validation, \
                             since the text is no longer raw machine output and a human \
                             has just reviewed it.",
                        )
                        .response::<200, Json<PolisStatementTranslation>>()
                }),
            )
            .api_route(
                "/polis/statement_translation/{id}/verify",
                put_with(verify_statement_translation, |op| {
                    op.id("PolisVerifyStatementTranslation")
                        .tag("Tools")
                        .summary("Mark a Polis statement translation as human-verified")
                        .description(
                            "Clears requires_validation without changing the translation's \
                             content, for when an admin reviews a machine translation and \
                             finds it's already correct.",
                        )
                        .response::<200, Json<PolisStatementTranslation>>()
                }),
            )
            .api_route(
                "/polis/statement_aux/theme_stats",
                get_with(theme_stats, |op| {
                    op.id("PolisStatementAuxThemeStats")
                        .tag("Tools")
                        .summary("Statement counts per theme for a poll")
                        .description(
                            "Returns the count of polis_statement_aux rows tagged with each \
                             theme, filtered by workflow_step_id and/or polis_conversation_id \
                             (at least one is required)",
                        )
                        .response::<200, Json<Vec<ThemeStatistic>>>()
                }),
            )
            .api_route(
                "/polis/statement_aux/{id}/themes",
                post_with(add_statement_aux_theme, |op| {
                    op.id("PolisAddStatementAuxTheme")
                        .tag("Tools")
                        .summary("Add a theme to a polis_statement_aux row")
                        .description(
                            "Adds a theme to the statement's themes array. Idempotent: \
                             adding a theme that is already present is a no-op. Caller \
                             must be the owner of the conversation the statement belongs to.",
                        )
                        .response::<200, Json<PolisStatementAux>>()
                })
                .route_layer(from_fn_with_state(
                    Action::Moderate,
                    authorize_polis_statement,
                )),
            )
            .api_route(
                "/polis/statement_aux/{id}/themes",
                delete_with(remove_statement_aux_theme, |op| {
                    op.id("PolisRemoveStatementAuxTheme")
                        .tag("Tools")
                        .summary("Remove a theme from a polis_statement_aux row")
                        .description(
                            "Removes a theme from the statement's themes array. Idempotent: \
                             removing a theme that is not present is a no-op. Caller must be \
                             the owner of the conversation the statement belongs to.",
                        )
                        .response::<200, Json<PolisStatementAux>>()
                })
                .route_layer(from_fn_with_state(
                    Action::Moderate,
                    authorize_polis_statement,
                )),
            )
            .api_route(
                "/polis/statement_aux/{id}/moderate",
                post_with(moderate_statement_aux, |op| {
                    op.id("PolisModerateStatementAux")
                        .tag("Tools")
                        .summary("Moderate a Polis statement")
                        .description(
                            "Forwards a moderation decision (accept/reject) to the Polis \
                             server using the admin account, then updates the \
                             polis_statement_aux row's moderation_status and \
                             moderation_reason",
                        )
                        .response::<200, Json<PolisStatementAux>>()
                })
                .route_layer(from_fn_with_state(
                    Action::Moderate,
                    authorize_polis_statement,
                )),
            )
            .api_route(
                "/polis/statement_aux/moderate_batch",
                post_with(moderate_statement_aux_batch, |op| {
                    op.id("PolisModerateStatementAuxBatch")
                        .tag("Tools")
                        .summary("Moderate multiple Polis statements in one request")
                        .description(
                            "Forwards an accept/reject decision for many polis_statement_aux \
                             rows to Polis using a single admin login, then bulk-updates the \
                             rows that succeeded. All ids must belong to the same workflow \
                             step. Returns the updated rows plus any per-row failures.",
                        )
                        .response::<200, Json<ModerateStatementAuxBatchResponse>>()
                })
                .route_layer(from_fn_with_state(
                    Action::Moderate,
                    authorize_polis_statement_batch,
                )),
            )
            .api_route(
                "/polis/summary",
                post_with(request_summary, |op| {
                    op.id("PolisRequestSummary")
                        .tag("Tools")
                        .summary("Kick off a Polis conversation summary")
                        .description(
                            "Fetches the current Polis report data for a workflow step and \
                             queues a background job that generates a group/consensus/ \
                             disagreement summary with the sensemaking worker. Returns the \
                             id of the job used to track progress (GET /jobs/{job_id}).",
                        )
                        .response::<202, Json<RequestSummaryResponse>>()
                }),
            )
            .api_route(
                "/polis/summary/latest",
                get_with(get_latest_summary, |op| {
                    op.id("PolisGetLatestSummary")
                        .tag("Tools")
                        .summary("Get the most recent Polis summary for a step")
                        .description(
                            "Returns the most recently generated wiki_poll_conversation_summary \
                             row for the given workflow step, or 404 if none exists yet.",
                        )
                        .response::<200, Json<WikiPollConversationSummary>>()
                }),
            )
            .api_route(
                "/polis/summary/history",
                get_with(list_summaries, |op| {
                    op.id("PolisListSummaries")
                        .tag("Tools")
                        .summary("List previous Polis summaries for a step")
                        .description(
                            "Returns past wiki_poll_conversation_summary rows for the given \
                             workflow step, newest first, paginated.",
                        )
                        .response::<200, Json<PaginatedResults<WikiPollConversationSummary>>>()
                }),
            )
            .api_route(
                "/polis/statement_aux/{id}/split",
                post_with(split_statement, |op| {
                    op.id("PolisSplitStatement")
                        .tag("Tools")
                        .summary("Split or reword a Polis statement")
                        .description(
                            "Posts one or more admin-authored replacement statements as \
                             non-seed (is_seed: false), auto-accepts them, rejects the \
                             original statement, and records lineage \
                             (original_statement_id) on each replacement. The replacements \
                             are real, votable statements, never host seeds. Returns the \
                             now-rejected original and the derived replacements.",
                        )
                        .response::<201, Json<SplitStatementResponse>>()
                })
                .route_layer(from_fn_with_state(
                    Action::Moderate,
                    authorize_polis_statement,
                )),
            )
            .api_route(
                "/polis/statement_aux/{id}/undo_split",
                post_with(undo_split_statement, |op| {
                    op.id("PolisUndoSplitStatement")
                        .tag("Tools")
                        .summary("Undo a split or reword")
                        .description(
                            "Rejects every replacement a split posted for this statement and \
                             moves the original back to waiting. Polis can't delete a \
                             statement, so replacements are rejected with the reason \
                             \"Split undone\". Fails if a replacement has itself been split.",
                        )
                        .response::<200, Json<SplitStatementResponse>>()
                })
                .route_layer(from_fn_with_state(
                    Action::Moderate,
                    authorize_polis_statement,
                )),
            )
            .api_route(
                "/polis/moderation_events",
                get_with(list_moderation_events, |op| {
                    op.id("PolisListModerationEvents")
                        .tag("Tools")
                        .summary("List the moderation log for a step")
                        .description(
                            "Every moderation decision on the step's statements, newest \
                             first: who made it, the status before and after, and the \
                             reason. The log is append-only.",
                        )
                        .response::<200, Json<Vec<PolisModerationEvent>>>()
                }),
            )
    }
}

#[derive(Error, Debug)]
pub enum PolisError {
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("Serde error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("Failed to create new admin user")]
    FailedToCreateNewAdminUser(StatusCode),

    #[error("Failed to login")]
    FailedToLogin(StatusCode),

    #[error("Failed to create new poll")]
    FailedToCreateNewPoll(StatusCode),

    #[error("Failed to get comments {0}")]
    FailedToGetComments(StatusCode, String),

    #[error("Failed to get report data {1}")]
    FailedToGetReport(StatusCode, String),

    #[error("Failed to get xids {0}")]
    FailedToGetXIDs(StatusCode, String),

    #[error("Failed to get votes {0}")]
    FailedToGetVotes(String),

    #[error("Failed to update poll {0}")]
    FailedPollUpdate(StatusCode, String),

    #[error("Failed to post seed comment {0}")]
    FailedToPostSeedComment(StatusCode, String),

    #[error("Failed to moderate comment {0}")]
    FailedToModerateComment(StatusCode, String),

    #[error("Failed to proxy route {from} : {to}")]
    ProxyError { from: String, to: String },
}

impl From<&PolisError> for StatusCode {
    fn from(val: &PolisError) -> Self {
        match val {
            PolisError::Http(err) => {
                if let Some(status) = err.status() {
                    status
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                }
            }
            PolisError::FailedToCreateNewAdminUser(status) => *status,
            PolisError::FailedToLogin(status) => *status,
            PolisError::FailedToCreateNewPoll(status) => *status,
            PolisError::FailedToGetComments(status, _) => *status,
            PolisError::FailedToGetReport(status, _) => *status,
            PolisError::FailedToGetXIDs(status, _) => *status,
            PolisError::FailedPollUpdate(status, _) => *status,
            PolisError::FailedToPostSeedComment(status, _) => *status,
            PolisError::FailedToModerateComment(status, _) => *status,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[allow(dead_code, reason = "deprecated")]
struct NewAdminUser {
    pub hname: String,
    pub password: String,
    pub password2: String,
    pub email: String,
    #[serde(rename = "gatekeeperTosPrivacy")]
    pub gatekeeper_tos_privacy: bool,
}

#[derive(Deserialize, Serialize)]
#[allow(dead_code, reason = "deprecated")]
struct PolisLogin {
    pub email: String,
    pub password: String,
}

#[derive(Deserialize, Serialize, Debug)]
#[allow(dead_code, reason = "deprecated")]
struct NewUserResp {
    pub uid: u32,
    pub hname: String,
    pub email: String,
}

#[derive(Deserialize, Serialize, Debug)]
#[allow(dead_code, reason = "deprecated")]
struct NewPollResp {
    conversation_id: String,
}

#[allow(dead_code, reason = "deprecated")]
pub struct PolisClient {
    client: reqwest::Client,
    base_url: String,
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code, reason = "deprecated")]
pub struct PolisCommentCreateResponse {
    tid: u8,
    current_pid: u8,
}

#[derive(Deserialize, Serialize, Debug)]
#[allow(dead_code, reason = "deprecated")]
pub struct LoginResp {
    pub uid: u32,
    pub email: String,
    pub token: String,
}

#[derive(Deserialize, Serialize, Debug)]
#[allow(dead_code, reason = "deprecated")]
pub struct SetTopicRequest {
    pub topic: String,
    pub conversation_id: String,
}

#[derive(Serialize, Deserialize, JsonSchema)]
#[allow(dead_code, reason = "deprecated")]
struct AdminLoginQuery {
    pub workflow_step_id: Uuid,
}

#[derive(Serialize, Deserialize, JsonSchema)]
struct ReportDataQuery {
    pub workflow_step_id: Uuid,
}

/// Gets the polis report data for a workflow step

#[instrument(err(Debug), skip(state))]
async fn get_report_data(
    State(state): State<Arc<ComhairleState>>,
    Query(ReportDataQuery { workflow_step_id }): Query<ReportDataQuery>,
) -> Result<(StatusCode, Json<WikiPollReport>), ComhairleError> {
    let workflow_step = models::workflow_step::get_by_id(&state.db, &workflow_step_id).await?;

    let config = match (workflow_step.tool_config, workflow_step.preview_tool_config) {
        (Some(ToolConfig::Polis(config)), _) => config,
        (None, ToolConfig::Polis(config)) => config,
        _ => return Err(ComhairleError::WorkflowStepHasWrongType("Polis".into())),
    };

    // With strict_moderation off, Polis shows participants every statement a moderator has
    // not rejected. Polis defaults a new conversation to off, so an unset flag counts as off.
    let scope = if config.strict_moderation.unwrap_or(false) {
        ReportScope::AcceptedOnly
    } else {
        ReportScope::AcceptedAndPending
    };

    // Get the report data
    let data = state
        .wiki_poll_service
        .get_report_data(&config.poll_id, scope)
        .await?;

    Ok((StatusCode::OK, Json(data)))
}

#[derive(Serialize, Deserialize, JsonSchema)]
struct VoteCountQuery {
    pub workflow_step_id: Uuid,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct VoteCountResponse {
    pub vote_count: u32,
}

/// Returns how many votes the calling participant has cast in the poll for this
/// step. Used to seed the "required votes" progress from server data so it is
/// correct across devices, instead of relying only on a per-device local count.
#[instrument(err(Debug), skip(state))]
async fn get_user_vote_count(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Query(VoteCountQuery { workflow_step_id }): Query<VoteCountQuery>,
) -> Result<(StatusCode, Json<VoteCountResponse>), ComhairleError> {
    let workflow_step = models::workflow_step::get_by_id(&state.db, &workflow_step_id).await?;

    let config = match (workflow_step.tool_config, workflow_step.preview_tool_config) {
        (Some(ToolConfig::Polis(config)), _) => config,
        (None, ToolConfig::Polis(config)) => config,
        _ => return Err(ComhairleError::WorkflowStepHasWrongType("Polis".into())),
    };

    let client = &state.wiki_poll_service;
    let auth_cookies = client
        .login(&WikiPollLogin {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    // The participant's comhairle user id is stored as their Polis xid, so we map
    // it back to the Polis participant id (pid) to count their votes.
    let pid = client
        .get_xids(&config.poll_id, &auth_cookies)
        .await?
        .into_iter()
        .find(|row| Uuid::parse_str(&row.xid).ok() == Some(user.id))
        .map(|row| row.pid);

    // No xid mapping means the participant has not registered in Polis yet, which
    // only happens before they cast their first vote, so a zero count is correct.
    let vote_count = match pid {
        Some(pid) => {
            client
                .get_participant_vote_count(&config.poll_id, pid, &auth_cookies)
                .await?
        }
        None => 0,
    };

    Ok((StatusCode::OK, Json(VoteCountResponse { vote_count })))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
struct PublishedModerationPolicyQuery {
    pub workflow_step_id: Uuid,
    #[serde(default)]
    pub preview: bool,
}

#[instrument(err(Debug), skip(state))]
async fn get_published_moderation_policy(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(_user): RequiredUser,
    Query(query): Query<PublishedModerationPolicyQuery>,
) -> Result<(StatusCode, Json<Vec<PublishedReason>>), ComhairleError> {
    let workflow_step =
        models::workflow_step::get_by_id(&state.db, &query.workflow_step_id).await?;

    let config = match (query.preview, workflow_step.tool_config) {
        (false, Some(live)) => live,
        _ => workflow_step.preview_tool_config,
    };
    let ToolConfig::Polis(config) = config else {
        return Err(ComhairleError::WorkflowStepHasWrongType("Polis".into()));
    };

    let workflow = models::workflow::get_by_id(&state.db, &workflow_step.workflow_id).await?;
    let conversation_id = workflow.conversation_id.ok_or(ComhairleError::BadRequest(
        "workflow is not attached to a conversation".into(),
    ))?;

    let reasons = moderation_policy::published_reasons_for_step(
        &state.db,
        conversation_id,
        config.moderation_policy_id,
    )
    .await?;

    Ok((StatusCode::OK, Json(reasons)))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct UpdatePolisConfigRequest {
    pub workflow_step_id: Uuid,
    pub is_active: Option<bool>,
    pub topic: Option<String>,
    pub description: Option<String>,
    pub strict_moderation: Option<bool>,
}

/// Writes Polis conversation-level configuration (topic, description,
/// strict_moderation, is_active) through the server-side admin session.
#[instrument(err(Debug), skip(state))]
async fn update_polis_config(
    State(state): State<Arc<ComhairleState>>,
    Json(request): Json<UpdatePolisConfigRequest>,
) -> Result<(StatusCode, Json<WikiPoll>), ComhairleError> {
    let workflow_step =
        models::workflow_step::get_by_id(&state.db, &request.workflow_step_id).await?;

    let config = match (workflow_step.tool_config, workflow_step.preview_tool_config) {
        (Some(ToolConfig::Polis(config)), _) => config,
        (None, ToolConfig::Polis(config)) => config,
        _ => return Err(ComhairleError::WorkflowStepHasWrongType("Polis".into())),
    };

    let client = &state.wiki_poll_service;
    let auth_cookies = client
        .login(&WikiPollLogin {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    let poll = client
        .update_poll_config(
            &config.poll_id,
            &auth_cookies,
            &WikiPollConfigUpdate {
                is_active: request.is_active,
                topic: request.topic,
                description: request.description,
                strict_moderation: request.strict_moderation,
            },
        )
        .await?;

    Ok((StatusCode::OK, Json(poll)))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct PostSeedRequest {
    pub workflow_step_id: Uuid,
    pub statement_text: String,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct PostSeedResponse {
    /// The Polis statement id (tid) of the newly created seed.
    pub polis_statement_id: String,
}

/// Posts a moderator-authored seed statement to the active Polis poll through
/// the server-side admin session. Callers should re-sync afterwards to surface
/// the seed in the local statement_aux table.
#[instrument(err(Debug), skip(state))]
async fn post_seed(
    State(state): State<Arc<ComhairleState>>,
    Json(request): Json<PostSeedRequest>,
) -> Result<(StatusCode, Json<PostSeedResponse>), ComhairleError> {
    let workflow_step =
        models::workflow_step::get_by_id(&state.db, &request.workflow_step_id).await?;

    let config = match (workflow_step.tool_config, workflow_step.preview_tool_config) {
        (Some(ToolConfig::Polis(config)), _) => config,
        (None, ToolConfig::Polis(config)) => config,
        _ => return Err(ComhairleError::WorkflowStepHasWrongType("Polis".into())),
    };

    let client = &state.wiki_poll_service;
    let auth_cookies = client
        .login(&WikiPollLogin {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    let polis_statement_id = client
        .post_seed_comment(&request.statement_text, &config.poll_id, &auth_cookies)
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(PostSeedResponse { polis_statement_id }),
    ))
}

/// The conversation-level locale settings that drive statement translation:
/// the conversation's `primary_locale` and its `supported_languages`.
#[instrument(err(Debug), skip(state))]
async fn conversation_locales(
    state: &Arc<ComhairleState>,
    workflow_id: &Uuid,
) -> Result<(String, Vec<String>), ComhairleError> {
    let workflow = models::workflow::get_by_id(&state.db, workflow_id).await?;
    let conversation_id = workflow.conversation_id.ok_or(ComhairleError::BadRequest(
        "workflow is not attached to a conversation".into(),
    ))?;
    let conversation = models::conversation::get_by_id(&state.db, &conversation_id).await?;
    Ok((
        conversation.primary_locale,
        conversation.supported_languages,
    ))
}

/// Resolve the source locale of a submitted statement using the hybrid strategy:
/// trust the client `hint` when present, otherwise ask the translation service to
/// detect it, falling back to the conversation `primary_locale` if no service is
/// configured or detection fails.
#[instrument(skip(state, statement_text))]
async fn resolve_source_locale(
    state: &Arc<ComhairleState>,
    hint: Option<String>,
    statement_text: &str,
    primary_locale: &str,
) -> String {
    if let Some(locale) = hint {
        return locale;
    }
    match &state.translation_service {
        Some(translator) => translator
            .detect_language(statement_text)
            .await
            .unwrap_or_else(|err| {
                info!(
                    ?err,
                    "language detection failed, defaulting to primary_locale"
                );
                primary_locale.to_owned()
            }),
        None => primary_locale.to_owned(),
    }
}

/// Fire-and-forget machine translation of a statement into every supported
/// language other than its source. No-op when no translation service is
/// configured or the conversation is single-language. Failures are logged inside
/// the spawned task and never affect the submission response.
fn spawn_statement_translations(
    state: &Arc<ComhairleState>,
    aux: &PolisStatementAux,
    source_locale: &str,
    supported_languages: &[String],
) {
    let Some(translator) = state.translation_service.clone() else {
        return;
    };
    let targets: Vec<String> = supported_languages
        .iter()
        .filter(|locale| locale.as_str() != source_locale)
        .cloned()
        .collect();
    if targets.is_empty() {
        return;
    }

    let db = state.db.clone();
    let aux_id = aux.id;
    let statement_text = aux.statement_text.clone();
    let source_locale = source_locale.to_owned();
    tokio::spawn(async move {
        if let Err(err) = models::polis_statement_translation::generate_for_statement(
            &db,
            &translator,
            aux_id,
            &statement_text,
            &source_locale,
            &targets,
        )
        .await
        {
            tracing::warn!(?err, %aux_id, "background statement translation failed");
        }
    });
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct RequestSummaryRequest {
    pub workflow_step_id: Uuid,
    pub context: Option<String>,
    pub additional_instructions: Option<String>,
    pub reading_age_target: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct RequestSummaryResponse {
    pub job_id: Uuid,
}

/// Maps the live Polis report data into the shape the sensemaking describer
/// expects, so the worker gets an exact, reproducible snapshot of what was
/// summarized.
fn wiki_poll_data_from_report(title: String, report: WikiPollReport) -> WikiPollData {
    let statements = report
        .comments
        .into_iter()
        .map(|comment| WikiPollStatement {
            statement: comment.text,
            total_votes: WikiPollVoteSummary {
                agree: comment.overall_votes.agrees,
                disagree: comment.overall_votes.disagrees,
                pass: comment.overall_votes.passes,
            },
            group_votes: comment
                .group_votes
                .into_iter()
                .map(|group| {
                    (
                        group.group_id.to_string(),
                        WikiPollVoteSummary {
                            agree: group.agrees,
                            disagree: group.disagrees,
                            pass: group.passes,
                        },
                    )
                })
                .collect::<HashMap<_, _>>(),
        })
        .collect();

    WikiPollData { title, statements }
}

/// Fetches the current Polis report for a step and queues a background job
/// that generates a summary with the sensemaking worker. Progress is tracked
/// through the returned job id via the existing `GET /jobs/{job_id}`.
#[instrument(err(Debug), skip(state))]
async fn request_summary(
    State(state): State<Arc<ComhairleState>>,
    RequiredAdminUser(user): RequiredAdminUser,
    Json(request): Json<RequestSummaryRequest>,
) -> Result<(StatusCode, Json<RequestSummaryResponse>), ComhairleError> {
    let workflow_step =
        models::workflow_step::get_by_id(&state.db, &request.workflow_step_id).await?;
    models::workflow::check_user_is_owner(&state.db, &workflow_step.workflow_id, &user.id).await?;

    let config = match (workflow_step.tool_config, workflow_step.preview_tool_config) {
        (Some(ToolConfig::Polis(config)), _) => config,
        (None, ToolConfig::Polis(config)) => config,
        _ => return Err(ComhairleError::WorkflowStepHasWrongType("Polis".into())),
    };

    let scope = if config.strict_moderation.unwrap_or(false) {
        ReportScope::AcceptedOnly
    } else {
        ReportScope::AcceptedAndPending
    };

    let report = state
        .wiki_poll_service
        .get_report_data(&config.poll_id, scope)
        .await?;

    let title = config.topic.clone().unwrap_or_default();
    let poll_data = wiki_poll_data_from_report(title, report);

    let created_job = models::job::create(
        &state.db,
        CreateJob {
            step: Some("wiki_poll_summary".to_string()),
            ..Default::default()
        },
    )
    .await?;

    let worker_service = state.required_worker_service()?;
    worker_service
        .push_wiki_poll_summary_job(WikiPollSummaryJob {
            job_id: created_job.id,
            workflow_step_id: request.workflow_step_id,
            context: request.context,
            additional_instructions: request.additional_instructions,
            reading_age_target: request.reading_age_target,
            poll_data,
        })
        .await?;

    Ok((
        StatusCode::ACCEPTED,
        Json(RequestSummaryResponse {
            job_id: created_job.id,
        }),
    ))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
struct SummaryQuery {
    pub workflow_step_id: Uuid,
}

#[instrument(err(Debug), skip(state))]
async fn get_latest_summary(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(_user): RequiredUser,
    Query(SummaryQuery { workflow_step_id }): Query<SummaryQuery>,
) -> Result<(StatusCode, Json<WikiPollConversationSummary>), ComhairleError> {
    let summary = models::wikipoll_conversation_summary::get_latest_by_workflow_step_id(
        &state.db,
        workflow_step_id,
    )
    .await?
    .ok_or_else(|| ComhairleError::ResourceNotFound("Polis summary".into()))?;

    Ok((StatusCode::OK, Json(summary)))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
struct SummaryHistoryQuery {
    pub workflow_step_id: Uuid,
    #[serde(flatten)]
    pub page: PageOptions,
}

#[instrument(err(Debug), skip(state))]
async fn list_summaries(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(_user): RequiredUser,
    Query(query): Query<SummaryHistoryQuery>,
) -> Result<
    (
        StatusCode,
        Json<PaginatedResults<WikiPollConversationSummary>>,
    ),
    ComhairleError,
> {
    let summaries = models::wikipoll_conversation_summary::list_by_workflow_step_id(
        &state.db,
        query.workflow_step_id,
        query.page,
    )
    .await?;

    Ok((StatusCode::OK, Json(summaries)))
}

#[instrument(err(Debug), skip(state))]
async fn create_statement_aux(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Json(mut create_request): Json<CreatePolisStatementAux>,
) -> Result<(StatusCode, Json<PolisStatementAux>), ComhairleError> {
    let workflow_step =
        models::workflow_step::get_by_id(&state.db, &create_request.workflow_step_id).await?;

    models::user_participation::check_user_participating(
        &state.db,
        &workflow_step.workflow_id,
        &user.id,
    )
    .await?;

    let (primary_locale, supported_languages) =
        conversation_locales(&state, &workflow_step.workflow_id).await?;

    let source_locale = resolve_source_locale(
        &state,
        create_request.source_locale.take(),
        &create_request.statement_text,
        &primary_locale,
    )
    .await;
    create_request.source_locale = Some(source_locale.clone());

    let aux = models::polis_statement_aux::create(&state.db, user.id, &create_request).await?;

    spawn_statement_translations(&state, &aux, &source_locale, &supported_languages);

    Ok((StatusCode::CREATED, Json(aux)))
}

#[instrument(err(Debug), skip(state))]
async fn update_statement_aux(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Path(id): Path<Uuid>,
    Json(update_request): Json<UpdatePolisStatementAux>,
) -> Result<(StatusCode, Json<PolisStatementAux>), ComhairleError> {
    models::polis_statement_aux::check_is_commentor(&state.db, &id, &user.id).await?;
    let aux = models::polis_statement_aux::update(&state.db, id, &update_request).await?;
    Ok((StatusCode::OK, Json(aux)))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
struct StatementAuxFilterQuery {
    pub workflow_step_id: Option<Uuid>,
    pub polis_conversation_id: Option<String>,
}

#[instrument(err(Debug), skip(state))]
async fn list_statement_aux(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(_user): RequiredUser,
    Query(filter): Query<StatementAuxFilterQuery>,
) -> Result<(StatusCode, Json<Vec<PolisStatementAux>>), ComhairleError> {
    if filter.workflow_step_id.is_none() && filter.polis_conversation_id.is_none() {
        return Err(ComhairleError::BadRequest(
            "workflow_step_id or polis_conversation_id is required".into(),
        ));
    }
    let aux = models::polis_statement_aux::list(
        &state.db,
        filter.workflow_step_id,
        filter.polis_conversation_id,
        PolisStatementAuxFilterOptions::default(),
    )
    .await?;
    Ok((StatusCode::OK, Json(aux)))
}

#[instrument(err(Debug), skip(state))]
async fn list_statement_translations(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(_user): RequiredUser,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<Vec<PolisStatementTranslation>>), ComhairleError> {
    let translations =
        models::polis_statement_translation::list_by_statement_aux_id(&state.db, &id).await?;
    Ok((StatusCode::OK, Json(translations)))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct StepTranslationsQuery {
    pub workflow_step_id: Uuid,
}

#[instrument(err(Debug), skip(state))]
async fn list_step_statement_translations(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Query(query): Query<StepTranslationsQuery>,
) -> Result<(StatusCode, Json<Vec<PolisStatementTranslation>>), ComhairleError> {
    // Includes translations of waiting and rejected statements, so only the moderation team.
    polis_statement_aux::check_can_perform_any(
        &state,
        &user,
        &query.workflow_step_id,
        &[Action::Update, Action::Moderate],
    )
    .await?;
    let translations = models::polis_statement_translation::list_by_workflow_step_id(
        &state.db,
        &query.workflow_step_id,
    )
    .await?;
    Ok((StatusCode::OK, Json(translations)))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct LocalizedStatementQuery {
    pub polis_conversation_id: String,
    pub polis_statement_id: i32,
    /// The locale the participant is currently viewing the interface in.
    pub locale: String,
}

/// A statement resolved for display in a participant's chosen locale. `text` is
/// what to render: the stored translation when one exists for `locale`,
/// otherwise the original. `is_translation` tells the UI whether to surface the
/// "viewing a translation" affordance and expose `original_text`/`source_locale`.
#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct LocalizedStatement {
    pub polis_statement_id: i32,
    /// The text to display in the requested locale.
    pub text: String,
    /// Locale of `text`: the requested locale when translated, else the source.
    pub display_locale: String,
    /// Locale the statement was originally authored/detected in, if known.
    pub source_locale: Option<String>,
    /// The original, untranslated statement text.
    pub original_text: String,
    /// True when `text` differs from the original because a translation was used.
    pub is_translation: bool,
    /// Whether the displayed translation was machine-generated (false for originals).
    pub ai_generated: bool,
    /// Whether the displayed translation still awaits human validation (false for originals).
    pub requires_validation: bool,
}

/// Resolve a live Polis statement into the participant's chosen locale. Falls
/// back to the original text (with `is_translation = false`) whenever no aux row
/// exists yet, the locale matches the source, or no translation has been stored
/// for that locale, so the caller always has something to render.
#[instrument(err(Debug), skip(state))]
async fn localized_statement(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(_user): RequiredUser,
    Query(query): Query<LocalizedStatementQuery>,
) -> Result<(StatusCode, Json<LocalizedStatement>), ComhairleError> {
    let aux = models::polis_statement_aux::get_by_conversation_and_statement(
        &state.db,
        &query.polis_conversation_id,
        query.polis_statement_id,
    )
    .await?
    .ok_or_else(|| {
        ComhairleError::ResourceNotFound("No auxiliary data for this Polis statement".into())
    })?;

    let original = LocalizedStatement {
        polis_statement_id: aux.polis_statement_id,
        text: aux.statement_text.clone(),
        display_locale: aux
            .source_locale
            .clone()
            .unwrap_or_else(|| query.locale.clone()),
        source_locale: aux.source_locale.clone(),
        original_text: aux.statement_text.clone(),
        is_translation: false,
        ai_generated: false,
        requires_validation: false,
    };

    // Already in the requested locale, so nothing to translate.
    if aux.source_locale.as_deref() == Some(query.locale.as_str()) {
        return Ok((StatusCode::OK, Json(original)));
    }

    let translations =
        models::polis_statement_translation::list_by_statement_aux_id(&state.db, &aux.id).await?;

    let resolved = match translations.into_iter().find(|t| t.locale == query.locale) {
        Some(translation) => LocalizedStatement {
            polis_statement_id: aux.polis_statement_id,
            text: translation.content,
            display_locale: translation.locale,
            source_locale: aux.source_locale.clone(),
            original_text: aux.statement_text,
            is_translation: true,
            ai_generated: translation.ai_generated,
            requires_validation: translation.requires_validation,
        },
        None => original,
    };

    Ok((StatusCode::OK, Json(resolved)))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct SyncStatementAuxRequest {
    pub workflow_step_id: Uuid,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct SyncStatementAuxResponse {
    pub synced: usize,
    pub skipped_invalid_xid: usize,
    pub statements: Vec<PolisStatementAux>,
}

#[instrument(err(Debug), skip(state))]
async fn sync_statement_aux(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Json(SyncStatementAuxRequest { workflow_step_id }): Json<SyncStatementAuxRequest>,
) -> Result<(StatusCode, Json<SyncStatementAuxResponse>), ComhairleError> {
    let workflow_step = models::workflow_step::get_by_id(&state.db, &workflow_step_id).await?;
    polis_statement_aux::check_can_perform_any(
        &state,
        &user,
        &workflow_step_id,
        &[Action::Update, Action::Moderate],
    )
    .await?;

    // Fetch from the live poll when the conversation is live, otherwise from
    // the preview poll. We key off the conversation's live status rather than
    // the presence of a live tool_config so preview data stays isolated from
    // live data.
    let workflow = models::workflow::get_by_id(&state.db, &workflow_step.workflow_id).await?;
    let is_live = match workflow.conversation_id {
        Some(conversation_id) => {
            models::conversation::get_by_id(&state.db, &conversation_id)
                .await?
                .is_live
        }
        None => false,
    };

    let (primary_locale, supported_languages) =
        conversation_locales(&state, &workflow_step.workflow_id).await?;

    let config = if is_live {
        match workflow_step.tool_config {
            Some(ToolConfig::Polis(config)) => config,
            _ => return Err(ComhairleError::WorkflowStepHasWrongType("Polis".into())),
        }
    } else {
        match workflow_step.preview_tool_config {
            ToolConfig::Polis(config) => config,
            _ => return Err(ComhairleError::WorkflowStepHasWrongType("Polis".into())),
        }
    };

    let response = sync_statement_aux_inner(
        &state,
        &workflow_step_id,
        &config,
        &primary_locale,
        &supported_languages,
    )
    .await?;
    Ok((StatusCode::OK, Json(response)))
}

/// Fetch comments and xid mappings from Polis and upsert a `polis_statement_aux`
/// row per statement. Shared by the HTTP sync endpoint and the workflow-step
/// launch path (so going live seeds the aux table immediately).
#[instrument(err(Debug), skip(state))]
pub async fn sync_statement_aux_inner(
    state: &Arc<ComhairleState>,
    workflow_step_id: &Uuid,
    config: &PolisToolConfig,
    primary_locale: &str,
    supported_languages: &[String],
) -> Result<SyncStatementAuxResponse, ComhairleError> {
    let mut connection = state.db.acquire().await?;
    let response = sync_statement_aux_with_connection(
        state,
        &mut connection,
        workflow_step_id,
        config,
        primary_locale,
    )
    .await?;
    drop(connection);

    for statement in &response.statements {
        if let Some(source_locale) = &statement.source_locale {
            spawn_statement_translations(state, statement, source_locale, supported_languages);
        }
    }

    Ok(response)
}

/// Sync using the caller's connection so imports can write the Step and its
/// statements atomically. Translation jobs must wait until those rows commit.
#[instrument(err(Debug), skip(state, connection))]
pub(crate) async fn sync_statement_aux_with_connection(
    state: &Arc<ComhairleState>,
    connection: &mut sqlx::PgConnection,
    workflow_step_id: &Uuid,
    config: &PolisToolConfig,
    primary_locale: &str,
) -> Result<SyncStatementAuxResponse, ComhairleError> {
    let client = &state.wiki_poll_service;
    let auth_cookies = client
        .login(&WikiPollLogin {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    let xid_rows = client.get_xids(&config.poll_id, &auth_cookies).await?;

    let pid_to_user_id: std::collections::HashMap<u32, Uuid> = xid_rows
        .into_iter()
        .filter_map(|row| Uuid::parse_str(&row.xid).ok().map(|u| (row.pid, u)))
        .collect();

    let comments = client.get_comments(&config.poll_id, &auth_cookies).await?;

    let mut statements = Vec::with_capacity(comments.len());
    let mut skipped_invalid_xid = 0;

    for comment in comments {
        let user_id = pid_to_user_id.get(&comment.pid).copied();
        if user_id.is_none() && !comment.is_seed {
            skipped_invalid_xid += 1;
        }

        // Polis carries no source-language metadata, so detect it (no client
        // hint is available on this path).
        let source_locale = resolve_source_locale(state, None, &comment.txt, primary_locale).await;

        let aux = models::polis_statement_aux::upsert_from_polis(
            &mut *connection,
            &UpsertFromPolis {
                workflow_step_id: *workflow_step_id,
                user_id,
                zid: comment.pid as i32,
                polis_conversation_id: config.poll_id.clone(),
                polis_statement_id: comment.tid as i32,
                statement_text: comment.txt,
                source_locale: Some(source_locale),
                is_seed: comment.is_seed,
                moderation_status: comment.moderation.try_into()?,
            },
        )
        .await?;

        statements.push(aux);
    }

    Ok(SyncStatementAuxResponse {
        synced: statements.len(),
        skipped_invalid_xid,
        statements,
    })
}

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum ModerationDecisionRequest {
    Accept,
    Reject,
    /// Back to waiting, to undo an accept or reject made by mistake.
    Pending,
}

impl From<ModerationDecisionRequest> for ModerationStatus {
    fn from(value: ModerationDecisionRequest) -> Self {
        match value {
            ModerationDecisionRequest::Accept => ModerationStatus::Accepted,
            ModerationDecisionRequest::Reject => ModerationStatus::Rejected,
            ModerationDecisionRequest::Pending => ModerationStatus::Pending,
        }
    }
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct ModerateStatementAuxRequest {
    pub decision: ModerationDecisionRequest,
    pub moderation_reason: Option<String>,
}

/// The reason to persist for a moderation decision. Reject keeps the supplied
/// reason; accept and pending clear it (return `None`) so a stored reason never
/// describes a statement that is no longer rejected (ADR-0015). Shared by the single and
/// batch handlers so the invariant lives in one place.
fn reason_for_decision<'a>(
    status: &ModerationStatus,
    reason: &'a Option<String>,
) -> Option<&'a str> {
    match status {
        ModerationStatus::Rejected => reason.as_deref(),
        _ => None,
    }
}

#[instrument(err(Debug), skip(state))]
async fn moderate_statement_aux(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Extension(aux): Extension<PolisStatementAux>,
    Json(request): Json<ModerateStatementAuxRequest>,
) -> Result<(StatusCode, Json<PolisStatementAux>), ComhairleError> {
    let workflow_step = models::workflow_step::get_by_id(&state.db, &aux.workflow_step_id).await?;

    let config = match (workflow_step.tool_config, workflow_step.preview_tool_config) {
        (Some(ToolConfig::Polis(config)), _) => config,
        (None, ToolConfig::Polis(config)) => config,
        _ => return Err(ComhairleError::WorkflowStepHasWrongType("Polis".into())),
    };

    let client = &state.wiki_poll_service;
    let auth_cookies = client
        .login(&WikiPollLogin {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    let status: ModerationStatus = request.decision.into();

    client
        .moderate_comment(
            &config.poll_id,
            aux.polis_statement_id,
            status.clone(),
            &auth_cookies,
        )
        .await?;

    let reason = reason_for_decision(&status, &request.moderation_reason);

    let updated =
        models::polis_statement_aux::moderate(&state.db, aux.id, status.clone(), reason).await?;
    polis_moderation_event::record(
        &state.db,
        user.id,
        ModerationAction::Decision,
        &[StatusChange {
            before: &aux,
            after: &updated,
        }],
    )
    .await?;

    Ok((StatusCode::OK, Json(updated)))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct SplitStatementRequest {
    /// Replacement statement texts. Each becomes a derived, non-seed,
    /// auto-accepted statement linked to the original. Blank entries are
    /// ignored; at least one non-blank entry is required.
    pub replacements: Vec<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct SplitStatementResponse {
    /// The original statement, now rejected.
    pub original: PolisStatementAux,
    /// The derived replacement statements, in the order posted.
    pub replacements: Vec<PolisStatementAux>,
}

/// Split or reword a participant statement (see ADR-0011). Fails safe:
/// replacements are posted and accepted first, and the original is only rejected
/// once every replacement has landed, so a partial failure never destroys the
/// source statement before its replacements exist. On failure the error is
/// returned as-is (no fake rollback); any already-posted replacement will surface
/// on the next sync and can be rejected by hand.
#[instrument(err(Debug), skip(state))]
async fn split_statement(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Extension(original): Extension<PolisStatementAux>,
    Json(request): Json<SplitStatementRequest>,
) -> Result<(StatusCode, Json<SplitStatementResponse>), ComhairleError> {
    let replacements: Vec<String> = request
        .replacements
        .into_iter()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .collect();

    if replacements.is_empty() {
        return Err(ComhairleError::BadRequest(
            "a split needs at least one non-empty replacement statement".into(),
        ));
    }

    let workflow_step =
        models::workflow_step::get_by_id(&state.db, &original.workflow_step_id).await?;

    let config = match (workflow_step.tool_config, workflow_step.preview_tool_config) {
        (Some(ToolConfig::Polis(config)), _) => config,
        (None, ToolConfig::Polis(config)) => config,
        _ => return Err(ComhairleError::WorkflowStepHasWrongType("Polis".into())),
    };

    let client = &state.wiki_poll_service;
    let auth_cookies = client
        .login(&WikiPollLogin {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    // Post and accept every replacement first. If any step fails we return before
    // rejecting the original, leaving the source statement intact.
    let mut derived = Vec::with_capacity(replacements.len());
    for text in &replacements {
        let posted = client
            .post_statement(text, &config.poll_id, false, &auth_cookies)
            .await?;
        client
            .moderate_comment(
                &config.poll_id,
                posted.tid,
                ModerationStatus::Accepted,
                &auth_cookies,
            )
            .await?;
        derived.push(CreateDerivedStatement {
            workflow_step_id: original.workflow_step_id,
            zid: posted.pid,
            polis_conversation_id: config.poll_id.clone(),
            polis_statement_id: posted.tid,
            statement_text: text.clone(),
            original_statement_id: original.id,
        });
    }

    // Every replacement is live; now reject the original in Polis.
    client
        .moderate_comment(
            &config.poll_id,
            original.polis_statement_id,
            ModerationStatus::Rejected,
            &auth_cookies,
        )
        .await?;

    let reason = format!(
        "Reworded/split by moderator into {} statement(s)",
        derived.len()
    );

    let before = original;
    let (original, replacements) =
        models::polis_statement_aux::record_split(&state.db, before.id, &derived, &reason).await?;
    polis_moderation_event::record(
        &state.db,
        user.id,
        ModerationAction::Split,
        &[StatusChange {
            before: &before,
            after: &original,
        }],
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(SplitStatementResponse {
            original,
            replacements,
        }),
    ))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct ModerationEventsQuery {
    pub workflow_step_id: Uuid,
}

#[instrument(err(Debug), skip(state))]
async fn list_moderation_events(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Query(query): Query<ModerationEventsQuery>,
) -> Result<(StatusCode, Json<Vec<PolisModerationEvent>>), ComhairleError> {
    polis_statement_aux::check_can_perform_any(
        &state,
        &user,
        &query.workflow_step_id,
        &[Action::Update, Action::Moderate],
    )
    .await?;
    let events =
        polis_moderation_event::list_by_workflow_step_id(&state.db, query.workflow_step_id).await?;
    Ok((StatusCode::OK, Json(events)))
}

/// The reason stored on a replacement when its split is undone.
const SPLIT_UNDONE_REASON: &str = "Split undone";

/// Undo a split or reword: reject its replacements, then move the original back to
/// waiting. Replacements go first so the poll never shows the original and its
/// replacements at once. Replacements already rejected are skipped, so a retry after a
/// partial failure finishes the job.
#[instrument(err(Debug), skip(state))]
async fn undo_split_statement(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Extension(original): Extension<PolisStatementAux>,
) -> Result<(StatusCode, Json<SplitStatementResponse>), ComhairleError> {
    let replacements =
        models::polis_statement_aux::list_replacements(&state.db, original.id).await?;
    if replacements.is_empty() {
        return Err(ComhairleError::BadRequest(
            "this statement was not split or reworded".into(),
        ));
    }
    for replacement in &replacements {
        let nested =
            models::polis_statement_aux::list_replacements(&state.db, replacement.id).await?;
        if !nested.is_empty() {
            return Err(ComhairleError::BadRequest(
                "a replacement was split again; undo that split first".into(),
            ));
        }
    }

    let workflow_step =
        models::workflow_step::get_by_id(&state.db, &original.workflow_step_id).await?;
    let config = match (workflow_step.tool_config, workflow_step.preview_tool_config) {
        (Some(ToolConfig::Polis(config)), _) => config,
        (None, ToolConfig::Polis(config)) => config,
        _ => return Err(ComhairleError::WorkflowStepHasWrongType("Polis".into())),
    };

    let client = &state.wiki_poll_service;
    let auth_cookies = client
        .login(&WikiPollLogin {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    for replacement in replacements
        .iter()
        .filter(|r| r.moderation_status != ModerationStatus::Rejected)
    {
        client
            .moderate_comment(
                &config.poll_id,
                replacement.polis_statement_id,
                ModerationStatus::Rejected,
                &auth_cookies,
            )
            .await?;
    }
    client
        .moderate_comment(
            &config.poll_id,
            original.polis_statement_id,
            ModerationStatus::Pending,
            &auth_cookies,
        )
        .await?;

    let replacement_ids: Vec<Uuid> = replacements.iter().map(|r| r.id).collect();
    let (original_before, replacements_before) = (original, replacements);
    let (original, replacements) = models::polis_statement_aux::record_undo_split(
        &state.db,
        original_before.id,
        &replacement_ids,
        SPLIT_UNDONE_REASON,
    )
    .await?;
    let mut changes = vec![StatusChange {
        before: &original_before,
        after: &original,
    }];
    for after in &replacements {
        if let Some(before) = replacements_before.iter().find(|row| row.id == after.id) {
            changes.push(StatusChange { before, after });
        }
    }
    polis_moderation_event::record(&state.db, user.id, ModerationAction::UndoSplit, &changes)
        .await?;

    Ok((
        StatusCode::OK,
        Json(SplitStatementResponse {
            original,
            replacements,
        }),
    ))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct ModerateStatementAuxBatchRequest {
    /// polis_statement_aux ids to moderate. All must belong to the same workflow step.
    pub ids: Vec<Uuid>,
    pub decision: ModerationDecisionRequest,
    /// Optional shared reason applied to every rejected row. Ignored on accept,
    /// which always clears the reason (ADR-0015).
    pub moderation_reason: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct ModerateBatchFailure {
    pub id: Uuid,
    pub error: String,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct ModerateStatementAuxBatchResponse {
    /// Rows whose decision was applied in Polis and persisted locally.
    pub succeeded: Vec<PolisStatementAux>,
    /// Rows whose Polis moderation call failed; their status is left unchanged.
    pub failed: Vec<ModerateBatchFailure>,
}

#[instrument(err(Debug), skip(state))]
async fn moderate_statement_aux_batch(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Extension(batch): Extension<AuthorizedPolisStatementBatch>,
    Json(request): Json<ModerateStatementAuxBatchRequest>,
) -> Result<(StatusCode, Json<ModerateStatementAuxBatchResponse>), ComhairleError> {
    let workflow_step =
        models::workflow_step::get_by_id(&state.db, &batch.workflow_step_id).await?;
    let config = match (workflow_step.tool_config, workflow_step.preview_tool_config) {
        (Some(ToolConfig::Polis(config)), _) => config,
        (None, ToolConfig::Polis(config)) => config,
        _ => return Err(ComhairleError::WorkflowStepHasWrongType("Polis".into())),
    };

    let client = &state.wiki_poll_service;
    let auth_cookies = client
        .login(&WikiPollLogin {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    let status: ModerationStatus = request.decision.into();

    // Forward each decision to Polis, collecting per-row failures instead of
    // aborting the whole batch on the first error.
    let mut succeeded_ids: Vec<Uuid> = Vec::new();
    let mut failed: Vec<ModerateBatchFailure> = Vec::new();
    for row in &batch.rows {
        match client
            .moderate_comment(
                &config.poll_id,
                row.polis_statement_id,
                status.clone(),
                &auth_cookies,
            )
            .await
        {
            Ok(()) => succeeded_ids.push(row.id),
            Err(e) => {
                tracing::error!("Batch moderate failed for {}: {e:?}", row.id);
                failed.push(ModerateBatchFailure {
                    id: row.id,
                    error: "Failed to moderate statement in Polis".into(),
                });
            }
        }
    }

    let reason = reason_for_decision(&status, &request.moderation_reason);

    // Persist status + reason for the rows that succeeded in Polis, in one statement.
    let succeeded =
        models::polis_statement_aux::moderate_many(&state.db, &succeeded_ids, status, reason)
            .await?;
    let changes: Vec<StatusChange> = succeeded
        .iter()
        .filter_map(|after| {
            let before = batch.rows.iter().find(|row| row.id == after.id)?;
            Some(StatusChange { before, after })
        })
        .collect();
    polis_moderation_event::record(&state.db, user.id, ModerationAction::Decision, &changes)
        .await?;

    Ok((
        StatusCode::OK,
        Json(ModerateStatementAuxBatchResponse { succeeded, failed }),
    ))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct ThemeRequest {
    pub theme: String,
}

#[instrument(err(Debug), skip(state))]
async fn add_statement_aux_theme(
    State(state): State<Arc<ComhairleState>>,
    Extension(aux): Extension<PolisStatementAux>,
    Json(request): Json<ThemeRequest>,
) -> Result<(StatusCode, Json<PolisStatementAux>), ComhairleError> {
    let updated = models::polis_statement_aux::add_theme(&state.db, aux.id, &request.theme).await?;
    Ok((StatusCode::OK, Json(updated)))
}

#[instrument(err(Debug), skip(state))]
async fn remove_statement_aux_theme(
    State(state): State<Arc<ComhairleState>>,
    Extension(aux): Extension<PolisStatementAux>,
    Json(request): Json<ThemeRequest>,
) -> Result<(StatusCode, Json<PolisStatementAux>), ComhairleError> {
    let updated =
        models::polis_statement_aux::remove_theme(&state.db, aux.id, &request.theme).await?;
    Ok((StatusCode::OK, Json(updated)))
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct UpdateStatementTranslationRequest {
    pub content: String,
}

/// Overwrite a stored translation's text with an admin correction. Clears
/// `ai_generated`/`requires_validation` (see `update_content`).
#[instrument(err(Debug), skip(state))]
async fn update_statement_translation(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Path(id): Path<Uuid>,
    Json(request): Json<UpdateStatementTranslationRequest>,
) -> Result<(StatusCode, Json<PolisStatementTranslation>), ComhairleError> {
    let translation = models::polis_statement_translation::get_by_id(&state.db, &id).await?;
    let aux =
        models::polis_statement_aux::get_by_id(&state.db, &translation.polis_statement_aux_id)
            .await?;
    polis_statement_aux::check_can_perform(&state, &user, &aux.workflow_step_id, Action::Moderate)
        .await?;

    let updated =
        models::polis_statement_translation::update_content(&state.db, id, &request.content)
            .await?;
    Ok((StatusCode::OK, Json(updated)))
}

/// Mark a stored translation as human-verified without changing its text. See
/// `polis_statement_translation::verify`.
#[instrument(err(Debug), skip(state))]
async fn verify_statement_translation(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(user): RequiredUser,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<PolisStatementTranslation>), ComhairleError> {
    let translation = models::polis_statement_translation::get_by_id(&state.db, &id).await?;
    let aux =
        models::polis_statement_aux::get_by_id(&state.db, &translation.polis_statement_aux_id)
            .await?;
    polis_statement_aux::check_can_perform(&state, &user, &aux.workflow_step_id, Action::Moderate)
        .await?;

    let updated = models::polis_statement_translation::verify(&state.db, id).await?;
    Ok((StatusCode::OK, Json(updated)))
}

#[instrument(err(Debug), skip(state))]
async fn theme_stats(
    State(state): State<Arc<ComhairleState>>,
    RequiredUser(_user): RequiredUser,
    Query(filter): Query<StatementAuxFilterQuery>,
) -> Result<(StatusCode, Json<Vec<ThemeStatistic>>), ComhairleError> {
    if filter.workflow_step_id.is_none() && filter.polis_conversation_id.is_none() {
        return Err(ComhairleError::BadRequest(
            "workflow_step_id or polis_conversation_id is required".into(),
        ));
    }
    let stats = models::polis_statement_aux::theme_stats(
        &state.db,
        filter.workflow_step_id,
        filter.polis_conversation_id,
    )
    .await?;
    Ok((StatusCode::OK, Json(stats)))
}

#[instrument(err(Debug), skip(client))]
pub async fn launch(
    preview_config: &PolisToolConfig,
    client: &Arc<dyn WikiPollService>,
) -> Result<PolisToolConfig, ComhairleError> {
    let seed_statements = get_seed_statements(preview_config, client).await?;

    let live_poll_config = polis_setup(
        &PolisToolSetup {
            topic: "".into(),
            required_votes: preview_config.required_votes,
            show_remaining_statements: preview_config.show_remaining_statements,
        },
        &PolisPollSettings {
            topic: preview_config.topic.clone(),
            description: preview_config.description.clone(),
            // None is a preview created before the mirror existed, so its real
            // Polis value is unknown. Go live moderated rather than guess.
            strict_moderation: preview_config.strict_moderation.unwrap_or(true),
            notify_moderators: preview_config.notify_moderators,
        },
        &preview_config.server_url,
        client,
    )
    .await?;

    post_seed_statements(&live_poll_config, &seed_statements, client).await?;

    Ok(PolisToolConfig {
        moderation_policy_id: preview_config.moderation_policy_id,
        show_onboarding: preview_config.show_onboarding,
        ..live_poll_config
    })
}

async fn get_seed_statements(
    config: &PolisToolConfig,
    client: &Arc<dyn WikiPollService>,
) -> Result<Vec<String>, ComhairleError> {
    let auth_cookies = client
        .login(&WikiPollLogin {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    let comments = client.get_comments(&config.poll_id, &auth_cookies).await?;
    statements_to_carry_over(comments)
}

async fn post_seed_statements(
    config: &PolisToolConfig,
    statements: &[String],
    client: &Arc<dyn WikiPollService>,
) -> Result<(), ComhairleError> {
    let auth_cookies = client
        .login(&WikiPollLogin {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    for statement in statements {
        client
            .post_seed_comment(statement, &config.poll_id, &auth_cookies)
            .await?;
    }

    Ok(())
}

fn statements_to_carry_over(comments: Vec<WikiPollComment>) -> Result<Vec<String>, ComhairleError> {
    let mut statements = Vec::new();
    for comment in comments {
        if comment.is_seed
            && ModerationStatus::try_from(comment.moderation)? != ModerationStatus::Rejected
        {
            statements.push(comment.txt);
        }
    }
    Ok(statements)
}

/// Polis conversation settings written straight after the poll is created.
/// Polis creates polls unmoderated, so the default turns strict moderation on.
#[derive(Debug)]
struct PolisPollSettings {
    topic: Option<String>,
    description: Option<String>,
    strict_moderation: bool,
    notify_moderators: bool,
}

impl Default for PolisPollSettings {
    fn default() -> Self {
        Self {
            topic: None,
            description: None,
            strict_moderation: true,
            notify_moderators: true,
        }
    }
}

async fn polis_setup(
    setup: &PolisToolSetup,
    settings: &PolisPollSettings,
    polis_url: &str,
    client: &Arc<dyn WikiPollService>,
) -> Result<PolisToolConfig, ComhairleError> {
    let (email, password) = client.create_random_admin_user().await?;
    let auth_cookies = client
        .login(&WikiPollLogin {
            email: email.clone(),
            password: password.clone(),
        })
        .await?;
    let poll_id = client.create_poll(&auth_cookies).await?;
    client
        .update_poll_config(
            &poll_id,
            &auth_cookies,
            &WikiPollConfigUpdate {
                is_active: None,
                topic: settings.topic.clone(),
                description: settings.description.clone(),
                strict_moderation: Some(settings.strict_moderation),
            },
        )
        .await?;

    Ok(PolisToolConfig {
        server_url: polis_url.to_string(),
        poll_id,
        admin_user: email,
        admin_password: password,
        required_votes: Some(setup.required_votes.unwrap_or(10)),
        show_remaining_statements: setup.show_remaining_statements,
        show_onboarding: false,
        // Mirror what the poll now holds so the Setup tab reflects reality
        // before the admin edits anything.
        topic: settings.topic.clone(),
        description: settings.description.clone(),
        is_active: Some(true),
        strict_moderation: Some(settings.strict_moderation),
        moderation_policy_id: None,
        notify_moderators: settings.notify_moderators,
    })
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::json;
    use sqlx::PgPool;

    use super::*;
    use crate::models::model_test_helpers::{
        get_random_workflow_id, setup_app_and_session_with_state, setup_default_app_and_session,
    };
    use crate::models::polis_statement_aux::{self, CreatePolisStatementAux};
    use crate::routes::workflow_steps::dto::WorkflowStepDto;
    use crate::setup_server;
    use crate::test_helpers::{
        MultipartBodyBuilder, UserSession, extract, polis_tool_config, test_config, test_state,
    };
    use crate::wiki_poll_service::error::WikiPollServiceError;
    use crate::wiki_poll_service::{MockWikiPollService, WikiPollService};

    async fn setup_polis_aux(
        app: &crate::App,
        pool: &PgPool,
        session: &mut UserSession,
        themes: Vec<String>,
    ) -> Result<PolisStatementAux, Box<dyn Error>> {
        let (_, conversation, _) = session.create_random_conversation(app).await?;
        let conversation_id: String = extract("id", &conversation);

        let (_, workflow, _) = session
            .create_random_workflow(app, &conversation_id)
            .await?;
        let workflow_id: String = extract("id", &workflow);

        let (_, workflow_step, _) = session
            .post(
                app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
                json!({
                    "name": "Polis step",
                    "step_order": 1,
                    "activation_rule": "manual",
                    "description": "polis step",
                    "is_offline": false,
                    "required": true,
                    "tool_setup": polis_tool_config(),
                })
                .to_string()
                .into(),
            )
            .await?;
        let workflow_step_id: String = extract("id", &workflow_step);
        let workflow_step_id = Uuid::parse_str(&workflow_step_id)?;

        let owner_id = session.id.expect("session to be signed up");
        let aux = polis_statement_aux::create(
            pool,
            owner_id,
            &CreatePolisStatementAux {
                workflow_step_id,
                zid: 1,
                polis_conversation_id: "test-poll".into(),
                polis_statement_id: 1,
                statement_text: "test statement".into(),
                is_seed: false,
                themes,
                ..Default::default()
            },
        )
        .await?;

        Ok(aux)
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn moderation_middleware_enforces_conversation_roles(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use crate::models::permissions::conversation::Role;
        use crate::models::permissions::{
            self, ActorId, GrantRoleRequest, PermissionRole, RevokeRoleRequest,
        };

        let state = Arc::new(test_state().db(pool.clone()).call()?);
        let app = setup_server(state.clone()).await?;
        let mut owner = UserSession::new_admin();
        owner.signup(&app).await?;
        let aux = setup_polis_aux(&app, &pool, &mut owner, vec![]).await?;
        let step = models::workflow_step::get_by_id(&pool, &aux.workflow_step_id).await?;
        let workflow = models::workflow::get_by_id(&pool, &step.workflow_id).await?;
        let conversation_id = workflow.conversation_id.unwrap();
        let mut caller = UserSession::new_guest();
        caller.signup_guest(&app).await?;
        let caller_id = caller.id.unwrap();
        let owner_id = owner.id.unwrap();

        for (role, expected_status) in [
            (Role::ContentEditor, StatusCode::FORBIDDEN),
            (Role::Observer, StatusCode::FORBIDDEN),
            (Role::DataAccess, StatusCode::FORBIDDEN),
            (Role::Translator, StatusCode::FORBIDDEN),
            (Role::Moderator, StatusCode::OK),
            (Role::Admin, StatusCode::OK),
        ] {
            permissions::grant_role(
                &state,
                GrantRoleRequest {
                    actor_id: ActorId::User(caller_id),
                    permission_triplet: role.triplet(&conversation_id)?,
                    granted_by: &owner_id,
                    grant_reason: "Polis middleware role boundary",
                },
            )
            .await?;
            let (status, _, _) = caller
                .post(
                    &app,
                    &format!("/tools/polis/statement_aux/{}/themes", aux.id),
                    json!({ "theme": "Authorized theme" }).to_string().into(),
                )
                .await?;
            assert_eq!(status, expected_status, "role {role:?}");
            let (sync_status, _, _) = caller
                .post(
                    &app,
                    "/tools/polis/statement_aux/sync",
                    json!({ "workflow_step_id": aux.workflow_step_id })
                        .to_string()
                        .into(),
                )
                .await?;
            let expected_sync_status = match role {
                Role::ContentEditor | Role::Moderator | Role::Admin => StatusCode::OK,
                _ => StatusCode::FORBIDDEN,
            };
            assert_eq!(sync_status, expected_sync_status, "sync role {role:?}");
            permissions::revoke_role(
                &state,
                RevokeRoleRequest {
                    actor_id: ActorId::User(caller_id),
                    permission_triplet: role.triplet(&conversation_id)?,
                },
            )
            .await?;
        }
        let (status, _, _) = caller
            .post(
                &app,
                &format!("/tools/polis/statement_aux/{}/themes", aux.id),
                json!({ "theme": "Revoked role" }).to_string().into(),
            )
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let sync_request = json!({ "workflow_step_id": aux.workflow_step_id }).to_string();
        let (status, _, _) = caller
            .post(
                &app,
                "/tools/polis/statement_aux/sync",
                sync_request.clone().into(),
            )
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN, "sync after role revocation");
        let (status, _, _) = owner
            .post(&app, "/tools/polis/statement_aux/sync", sync_request.into())
            .await?;
        assert_eq!(status, StatusCode::OK, "owner sync");
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn owner_can_add_theme(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let aux = setup_polis_aux(&app, &pool, &mut session, vec![]).await?;

        let (status, value, _) = session
            .post(
                &app,
                &format!("/tools/polis/statement_aux/{}/themes", aux.id),
                json!({ "theme": "alpha" }).to_string().into(),
            )
            .await?;

        assert_eq!(
            status,
            StatusCode::OK,
            "owner should be able to add a theme"
        );
        let updated: PolisStatementAux = serde_json::from_value(value)?;
        assert_eq!(updated.themes, vec!["alpha".to_string()]);
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn adding_theme_is_idempotent(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let aux = setup_polis_aux(&app, &pool, &mut session, vec!["alpha".into()]).await?;

        let (status, value, _) = session
            .post(
                &app,
                &format!("/tools/polis/statement_aux/{}/themes", aux.id),
                json!({ "theme": "alpha" }).to_string().into(),
            )
            .await?;

        assert_eq!(status, StatusCode::OK);
        let updated: PolisStatementAux = serde_json::from_value(value)?;
        assert_eq!(
            updated.themes,
            vec!["alpha".to_string()],
            "re-adding an existing theme should be a no-op"
        );
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn owner_can_remove_theme(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let aux = setup_polis_aux(
            &app,
            &pool,
            &mut session,
            vec!["alpha".into(), "beta".into()],
        )
        .await?;

        let (status, value, _) = session
            .delete_with_body(
                &app,
                &format!("/tools/polis/statement_aux/{}/themes", aux.id),
                json!({ "theme": "alpha" }).to_string().into(),
            )
            .await?;

        assert_eq!(status, StatusCode::OK);
        let updated: PolisStatementAux = serde_json::from_value(value)?;
        assert_eq!(updated.themes, vec!["beta".to_string()]);
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn removing_missing_theme_is_idempotent(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let aux = setup_polis_aux(&app, &pool, &mut session, vec!["alpha".into()]).await?;

        let (status, value, _) = session
            .delete_with_body(
                &app,
                &format!("/tools/polis/statement_aux/{}/themes", aux.id),
                json!({ "theme": "missing" }).to_string().into(),
            )
            .await?;

        assert_eq!(status, StatusCode::OK);
        let updated: PolisStatementAux = serde_json::from_value(value)?;
        assert_eq!(updated.themes, vec!["alpha".to_string()]);
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn non_owner_cannot_add_theme(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut owner) = setup_default_app_and_session(&pool).await?;
        let aux = setup_polis_aux(&app, &pool, &mut owner, vec![]).await?;

        let mut intruder = UserSession::new(
            "intruder",
            crate::test_helpers::TEST_PASSWORD,
            "intruder@example.com",
        );
        intruder.signup(&app).await?;

        let (status, _, _) = intruder
            .post(
                &app,
                &format!("/tools/polis/statement_aux/{}/themes", aux.id),
                json!({ "theme": "alpha" }).to_string().into(),
            )
            .await?;

        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "non-owner should be forbidden"
        );

        let reloaded = polis_statement_aux::get_by_id(&pool, &aux.id).await?;
        assert!(reloaded.themes.is_empty(), "themes must not have changed");
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn non_owner_cannot_remove_theme(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut owner) = setup_default_app_and_session(&pool).await?;
        let aux = setup_polis_aux(&app, &pool, &mut owner, vec!["alpha".into()]).await?;

        let mut intruder = UserSession::new(
            "intruder",
            crate::test_helpers::TEST_PASSWORD,
            "intruder@example.com",
        );
        intruder.signup(&app).await?;

        let (status, _, _) = intruder
            .delete_with_body(
                &app,
                &format!("/tools/polis/statement_aux/{}/themes", aux.id),
                json!({ "theme": "alpha" }).to_string().into(),
            )
            .await?;

        assert_eq!(status, StatusCode::FORBIDDEN);

        let reloaded = polis_statement_aux::get_by_id(&pool, &aux.id).await?;
        assert_eq!(reloaded.themes, vec!["alpha".to_string()]);
        Ok(())
    }

    /// Create a conversation + workflow + Polis workflow step, returning the step id.
    async fn setup_polis_step(
        app: &crate::App,
        session: &mut UserSession,
    ) -> Result<Uuid, Box<dyn Error>> {
        let (_, conversation, _) = session.create_random_conversation(app).await?;
        let conversation_id: String = extract("id", &conversation);

        let (_, workflow, _) = session
            .create_random_workflow(app, &conversation_id)
            .await?;
        let workflow_id: String = extract("id", &workflow);

        let (_, workflow_step, _) = session
            .post(
                app,
                &format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step"),
                json!({
                    "name": "Polis step",
                    "step_order": 1,
                    "activation_rule": "manual",
                    "description": "polis step",
                    "is_offline": false,
                    "required": true,
                    "tool_setup": polis_tool_config(),
                })
                .to_string()
                .into(),
            )
            .await?;
        let workflow_step_id: String = extract("id", &workflow_step);
        Ok(Uuid::parse_str(&workflow_step_id)?)
    }

    /// Insert a pending aux row using `tid` as both zid and polis_statement_id.
    async fn insert_pending_aux(
        pool: &PgPool,
        owner_id: Uuid,
        workflow_step_id: Uuid,
        tid: i32,
    ) -> Result<PolisStatementAux, Box<dyn Error>> {
        let aux = polis_statement_aux::create(
            pool,
            owner_id,
            &CreatePolisStatementAux {
                workflow_step_id,
                zid: tid,
                polis_conversation_id: "test-poll".into(),
                polis_statement_id: tid,
                statement_text: format!("statement {tid}"),
                is_seed: false,
                ..Default::default()
            },
        )
        .await?;
        Ok(aux)
    }

    /// A Polis mock that handles step provisioning normally but makes
    /// `moderate_comment` fail for the given statement ids (tids), so we can
    /// exercise the partial-failure path.
    fn poll_service_failing_tids(failing: Vec<i32>) -> Arc<dyn WikiPollService> {
        let mut service = MockWikiPollService::new();
        service
            .expect_create_random_admin_user()
            .returning(|| Box::pin(async { Ok(("u@mock.com".to_string(), "pw".to_string())) }));
        service
            .expect_login()
            .returning(|_| Box::pin(async { Ok("cookie".to_string()) }));
        service
            .expect_create_poll()
            .returning(|_| Box::pin(async { Ok("test_poll_id".to_string()) }));
        service
            .expect_update_poll_config()
            .returning(|_, _, _| Box::pin(async { Ok(WikiPoll::default()) }));
        service
            .expect_moderate_comment()
            .returning(move |_poll, tid, _decision, _cookies| {
                let fails = failing.contains(&tid);
                Box::pin(async move {
                    if fails {
                        Err(WikiPollServiceError::UnknownModerationStatus)
                    } else {
                        Ok(())
                    }
                })
            });
        Arc::new(service)
    }

    async fn split_into(
        pool: &PgPool,
        original: &PolisStatementAux,
        tids: &[i32],
    ) -> Result<Vec<PolisStatementAux>, Box<dyn Error>> {
        let derived: Vec<polis_statement_aux::CreateDerivedStatement> = tids
            .iter()
            .map(|tid| polis_statement_aux::CreateDerivedStatement {
                workflow_step_id: original.workflow_step_id,
                zid: *tid,
                polis_conversation_id: "test-poll".into(),
                polis_statement_id: *tid,
                statement_text: format!("replacement {tid}"),
                original_statement_id: original.id,
            })
            .collect();
        let (_, replacements) =
            polis_statement_aux::record_split(pool, original.id, &derived, "split").await?;
        Ok(replacements)
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn undo_split_rejects_replacements_and_reopens_the_original(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut owner) = setup_default_app_and_session(&pool).await?;
        let workflow_step_id = setup_polis_step(&app, &mut owner).await?;
        let owner_id = owner.id.expect("session to be signed up");
        let original = insert_pending_aux(&pool, owner_id, workflow_step_id, 1).await?;
        let replacements = split_into(&pool, &original, &[10, 11]).await?;

        let (status, _, _) = owner
            .post(
                &app,
                &format!("/tools/polis/statement_aux/{}/undo_split", original.id),
                json!({}).to_string().into(),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);

        let reopened = polis_statement_aux::get_by_id(&pool, &original.id).await?;
        assert_eq!(reopened.moderation_status, ModerationStatus::Pending);
        assert_eq!(reopened.moderation_reason, None);
        for replacement in replacements {
            let reloaded = polis_statement_aux::get_by_id(&pool, &replacement.id).await?;
            assert_eq!(reloaded.moderation_status, ModerationStatus::Rejected);
            assert_eq!(reloaded.moderation_reason.as_deref(), Some("Split undone"));
        }
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn undo_split_refuses_a_statement_that_was_never_split_or_split_again(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut owner) = setup_default_app_and_session(&pool).await?;
        let workflow_step_id = setup_polis_step(&app, &mut owner).await?;
        let owner_id = owner.id.expect("session to be signed up");

        let never_split = insert_pending_aux(&pool, owner_id, workflow_step_id, 1).await?;
        let (status, _, _) = owner
            .post(
                &app,
                &format!("/tools/polis/statement_aux/{}/undo_split", never_split.id),
                json!({}).to_string().into(),
            )
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let original = insert_pending_aux(&pool, owner_id, workflow_step_id, 2).await?;
        let replacements = split_into(&pool, &original, &[20, 21]).await?;
        split_into(&pool, &replacements[0], &[30]).await?;
        let (status, _, _) = owner
            .post(
                &app,
                &format!("/tools/polis/statement_aux/{}/undo_split", original.id),
                json!({}).to_string().into(),
            )
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let unchanged = polis_statement_aux::get_by_id(&pool, &original.id).await?;
        assert_eq!(unchanged.moderation_status, ModerationStatus::Rejected);
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn decisions_and_undo_split_land_in_the_moderation_log(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut owner) = setup_default_app_and_session(&pool).await?;
        let workflow_step_id = setup_polis_step(&app, &mut owner).await?;
        let owner_id = owner.id.expect("session to be signed up");
        let statement = insert_pending_aux(&pool, owner_id, workflow_step_id, 1).await?;

        let reject = json!({ "decision": "reject", "moderation_reason": "Duplicate" });
        for _ in 0..2 {
            let (status, _, _) = owner
                .post(
                    &app,
                    &format!("/tools/polis/statement_aux/{}/moderate", statement.id),
                    reject.to_string().into(),
                )
                .await?;
            assert_eq!(status, StatusCode::OK);
        }

        let original = insert_pending_aux(&pool, owner_id, workflow_step_id, 2).await?;
        split_into(&pool, &original, &[10, 11]).await?;
        let (status, _, _) = owner
            .post(
                &app,
                &format!("/tools/polis/statement_aux/{}/undo_split", original.id),
                json!({}).to_string().into(),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);

        let (status, value, _) = owner
            .get(
                &app,
                &format!("/tools/polis/moderation_events?workflow_step_id={workflow_step_id}"),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);
        let events: Vec<PolisModerationEvent> = serde_json::from_value(value)?;

        let decisions: Vec<_> = events
            .iter()
            .filter(|e| e.action == ModerationAction::Decision)
            .collect();
        assert_eq!(decisions.len(), 1, "repeating a decision logs it once");
        assert_eq!(decisions[0].polis_statement_aux_id, statement.id);
        assert_eq!(decisions[0].actor_id, Some(owner_id));
        assert_eq!(decisions[0].from_status, ModerationStatus::Pending);
        assert_eq!(decisions[0].to_status, ModerationStatus::Rejected);
        assert_eq!(decisions[0].reason.as_deref(), Some("Duplicate"));

        let undo = events
            .iter()
            .filter(|e| e.action == ModerationAction::UndoSplit)
            .count();
        assert_eq!(undo, 3, "the original and both replacements");

        let edit = sqlx::query("UPDATE polis_moderation_event SET reason = 'changed'")
            .execute(&pool)
            .await;
        assert!(edit.is_err(), "logged events can't be edited");

        let mut intruder = UserSession::new(
            "intruder",
            crate::test_helpers::TEST_PASSWORD,
            "intruder@example.com",
        );
        intruder.signup(&app).await?;
        let (status, _, _) = intruder
            .get(
                &app,
                &format!("/tools/polis/moderation_events?workflow_step_id={workflow_step_id}"),
            )
            .await?;
        assert_eq!(status, StatusCode::FORBIDDEN);
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn owner_can_batch_moderate(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let workflow_step_id = setup_polis_step(&app, &mut session).await?;
        let owner_id = session.id.expect("session to be signed up");

        let a = insert_pending_aux(&pool, owner_id, workflow_step_id, 1).await?;
        let b = insert_pending_aux(&pool, owner_id, workflow_step_id, 2).await?;
        let c = insert_pending_aux(&pool, owner_id, workflow_step_id, 3).await?;

        let (status, value, _) = session
            .post(
                &app,
                "/tools/polis/statement_aux/moderate_batch",
                json!({ "ids": [a.id, b.id, c.id], "decision": "accept" })
                    .to_string()
                    .into(),
            )
            .await?;

        assert_eq!(status, StatusCode::OK);
        let response: ModerateStatementAuxBatchResponse = serde_json::from_value(value)?;
        assert_eq!(response.succeeded.len(), 3, "all three should succeed");
        assert!(response.failed.is_empty(), "no failures expected");
        assert!(
            response
                .succeeded
                .iter()
                .all(|s| s.moderation_status == ModerationStatus::Accepted),
            "returned rows should be accepted"
        );

        for aux in [&a, &b, &c] {
            let reloaded = polis_statement_aux::get_by_id(&pool, &aux.id).await?;
            assert_eq!(reloaded.moderation_status, ModerationStatus::Accepted);
        }
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn batch_moderate_reports_partial_failures(pool: PgPool) -> Result<(), Box<dyn Error>> {
        // Polis rejects the moderation for statement 2 only.
        let service = poll_service_failing_tids(vec![2]);
        let state = test_state()
            .db(pool.clone())
            .wiki_poll_service(service)
            .call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let workflow_step_id = setup_polis_step(&app, &mut session).await?;
        let owner_id = session.id.expect("session to be signed up");

        let a = insert_pending_aux(&pool, owner_id, workflow_step_id, 1).await?;
        let b = insert_pending_aux(&pool, owner_id, workflow_step_id, 2).await?;
        let c = insert_pending_aux(&pool, owner_id, workflow_step_id, 3).await?;

        let (status, value, _) = session
            .post(
                &app,
                "/tools/polis/statement_aux/moderate_batch",
                json!({ "ids": [a.id, b.id, c.id], "decision": "accept" })
                    .to_string()
                    .into(),
            )
            .await?;

        assert_eq!(
            status,
            StatusCode::OK,
            "the batch is a 200 even when some rows fail"
        );
        let response: ModerateStatementAuxBatchResponse = serde_json::from_value(value)?;

        assert_eq!(response.succeeded.len(), 2, "statements 1 and 3 succeed");
        assert_eq!(response.failed.len(), 1, "statement 2 fails");
        assert_eq!(
            response.failed[0].id, b.id,
            "the failing row is statement 2"
        );

        // Only the rows Polis accepted are persisted; the failed one stays pending.
        assert_eq!(
            polis_statement_aux::get_by_id(&pool, &a.id)
                .await?
                .moderation_status,
            ModerationStatus::Accepted
        );
        assert_eq!(
            polis_statement_aux::get_by_id(&pool, &b.id)
                .await?
                .moderation_status,
            ModerationStatus::Pending,
            "the row Polis rejected must remain unchanged"
        );
        assert_eq!(
            polis_statement_aux::get_by_id(&pool, &c.id)
                .await?
                .moderation_status,
            ModerationStatus::Accepted
        );
        Ok(())
    }

    #[test]
    fn only_a_reject_keeps_its_reason() {
        let reason = Some("Duplicate".to_string());
        assert_eq!(
            reason_for_decision(&ModerationStatus::Rejected, &reason),
            Some("Duplicate")
        );
        assert_eq!(
            reason_for_decision(&ModerationStatus::Accepted, &reason),
            None
        );
        assert_eq!(
            reason_for_decision(&ModerationStatus::Pending, &reason),
            None
        );
        assert_eq!(
            ModerationStatus::from(ModerationDecisionRequest::Pending),
            ModerationStatus::Pending
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn non_owner_cannot_batch_moderate(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut owner) = setup_default_app_and_session(&pool).await?;
        let workflow_step_id = setup_polis_step(&app, &mut owner).await?;
        let owner_id = owner.id.expect("session to be signed up");
        let a = insert_pending_aux(&pool, owner_id, workflow_step_id, 1).await?;

        let mut intruder = UserSession::new(
            "intruder",
            crate::test_helpers::TEST_PASSWORD,
            "intruder@example.com",
        );
        intruder.signup(&app).await?;

        let (status, _, _) = intruder
            .post(
                &app,
                "/tools/polis/statement_aux/moderate_batch",
                json!({ "ids": [a.id], "decision": "accept" })
                    .to_string()
                    .into(),
            )
            .await?;

        assert_eq!(status, StatusCode::FORBIDDEN);
        let reloaded = polis_statement_aux::get_by_id(&pool, &a.id).await?;
        assert_eq!(
            reloaded.moderation_status,
            ModerationStatus::Pending,
            "a forbidden request must not change any row"
        );
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn request_summary_queues_job_and_fetches_report_data(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use crate::wiki_poll_service::polis_service::{
            CommentReportData, VoteCounts, WikiPollReport,
        };

        let mut service = MockWikiPollService::new();
        service
            .expect_create_random_admin_user()
            .returning(|| Box::pin(async { Ok(("u@mock.com".to_string(), "pw".to_string())) }));
        service
            .expect_login()
            .returning(|_| Box::pin(async { Ok("cookie".to_string()) }));
        service
            .expect_create_poll()
            .returning(|_| Box::pin(async { Ok("test_poll_id".to_string()) }));
        service
            .expect_update_poll_config()
            .returning(|_, _, _| Box::pin(async { Ok(WikiPoll::default()) }));
        service.expect_get_report_data().returning(|_, _| {
            Box::pin(async {
                Ok(WikiPollReport {
                    comments: vec![CommentReportData {
                        tid: 1,
                        text: "a statement".into(),
                        overall_votes: VoteCounts {
                            agrees: 3,
                            disagrees: 1,
                            passes: 0,
                        },
                        group_votes: vec![],
                        group_informed_consensus: None,
                        divisiveness: None,
                        is_seed: false,
                    }],
                    groups: vec![],
                    participants: vec![],
                })
            })
        });

        let state = test_state()
            .db(pool.clone())
            .wiki_poll_service(Arc::new(service) as Arc<dyn WikiPollService>)
            .call()?;
        let app = setup_server(Arc::new(state)).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;

        let workflow_step_id = setup_polis_step(&app, &mut session).await?;

        let (status, value, _) = session
            .post(
                &app,
                "/tools/polis/summary",
                json!({ "workflow_step_id": workflow_step_id })
                    .to_string()
                    .into(),
            )
            .await?;

        assert_eq!(status, StatusCode::ACCEPTED);
        let response: RequestSummaryResponse = serde_json::from_value(value)?;

        let job = models::job::get_id_id(&pool, &response.job_id).await?;
        assert_eq!(job.step.as_deref(), Some("wiki_poll_summary"));
        assert_eq!(job.status.as_deref(), Some("pending"));

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn latest_summary_404s_until_one_exists_then_history_lists_it(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        use crate::models::wikipoll_conversation_summary::{
            CreateWikiPollConversationSummary, create,
        };

        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let workflow_step_id = setup_polis_step(&app, &mut session).await?;

        let (status, _, _) = session
            .get(
                &app,
                &format!("/tools/polis/summary/latest?workflow_step_id={workflow_step_id}"),
            )
            .await?;
        assert_eq!(status, StatusCode::NOT_FOUND, "no summary exists yet");

        create(
            &pool,
            &CreateWikiPollConversationSummary {
                workflow_step_id,
                job_id: None,
                poll_data: json!({ "title": "t", "statements": [] }),
                result: json!({ "consensus_description": "agreed on things" }),
            },
        )
        .await?;

        let (status, value, _) = session
            .get(
                &app,
                &format!("/tools/polis/summary/latest?workflow_step_id={workflow_step_id}"),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);
        let latest: WikiPollConversationSummary = serde_json::from_value(value)?;
        assert_eq!(latest.workflow_step_id, workflow_step_id);

        let (status, value, _) = session
            .get(
                &app,
                &format!("/tools/polis/summary/history?workflow_step_id={workflow_step_id}"),
            )
            .await?;
        assert_eq!(status, StatusCode::OK);
        let history: PaginatedResults<WikiPollConversationSummary> = serde_json::from_value(value)?;
        assert_eq!(history.total, 1);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn batch_moderate_rejects_ids_from_different_steps(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let owner_id = session.id.expect("session to be signed up");

        let step_one = setup_polis_step(&app, &mut session).await?;
        let step_two = setup_polis_step(&app, &mut session).await?;
        let a = insert_pending_aux(&pool, owner_id, step_one, 1).await?;
        let b = insert_pending_aux(&pool, owner_id, step_two, 1).await?;

        let (status, _, _) = session
            .post(
                &app,
                "/tools/polis/statement_aux/moderate_batch",
                json!({ "ids": [a.id, b.id], "decision": "accept" })
                    .to_string()
                    .into(),
            )
            .await?;

        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "all ids must belong to the same workflow step"
        );

        // Neither row should have been touched.
        for aux in [&a, &b] {
            let reloaded = polis_statement_aux::get_by_id(&pool, &aux.id).await?;
            assert_eq!(reloaded.moderation_status, ModerationStatus::Pending);
        }
        Ok(())
    }

    /// A Polis mock that records every config update it is sent.
    #[allow(clippy::type_complexity, reason = "Only features in test helper")]
    fn poll_service_recording_updates() -> (
        Arc<dyn WikiPollService>,
        Arc<std::sync::Mutex<Vec<(String, WikiPollConfigUpdate)>>>,
    ) {
        let updates = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut service = MockWikiPollService::new();
        service
            .expect_create_random_admin_user()
            .returning(|| Box::pin(async { Ok(("u@mock.com".to_string(), "pw".to_string())) }));
        service
            .expect_login()
            .returning(|_| Box::pin(async { Ok("cookie".to_string()) }));
        service
            .expect_create_poll()
            .returning(|_| Box::pin(async { Ok("live_poll".to_string()) }));
        service
            .expect_get_comments()
            .returning(|_, _| Box::pin(async { Ok(vec![]) }));
        let recorded = updates.clone();
        service
            .expect_update_poll_config()
            .returning(move |poll_id, _, config| {
                recorded.lock().unwrap().push((
                    poll_id.to_string(),
                    WikiPollConfigUpdate {
                        is_active: config.is_active,
                        topic: config.topic.clone(),
                        description: config.description.clone(),
                        strict_moderation: config.strict_moderation,
                    },
                ));
                Box::pin(async { Ok(WikiPoll::default()) })
            });
        (Arc::new(service), updates)
    }

    fn preview_config() -> PolisToolConfig {
        PolisToolConfig {
            server_url: "polis.test".into(),
            poll_id: "preview_poll".into(),
            admin_user: "u@mock.com".into(),
            admin_password: "pw".into(),
            required_votes: Some(5),
            show_remaining_statements: false,
            show_onboarding: true,
            topic: Some("Transport".into()),
            description: Some("Buses and trains".into()),
            is_active: Some(true),
            strict_moderation: Some(false),
            moderation_policy_id: Some(Uuid::new_v4()),
            notify_moderators: true,
        }
    }

    #[tokio::test]
    async fn setup_creates_poll_with_strict_moderation_on() -> Result<(), Box<dyn Error>> {
        let (service, updates) = poll_service_recording_updates();
        let config = polis_setup(
            &PolisToolSetup {
                topic: "".into(),
                required_votes: None,
                show_remaining_statements: true,
            },
            &PolisPollSettings::default(),
            "polis.test",
            &service,
        )
        .await?;

        assert_eq!(config.strict_moderation, Some(true));
        assert!(!config.show_onboarding);
        let updates = updates.lock().unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].0, "live_poll");
        assert_eq!(updates[0].1.strict_moderation, Some(true));
        Ok(())
    }

    #[tokio::test]
    async fn launch_carries_preview_poll_settings() -> Result<(), Box<dyn Error>> {
        let (service, updates) = poll_service_recording_updates();
        let preview = preview_config();
        let live = launch(&preview, &service).await?;

        assert_eq!(live.poll_id, "live_poll");
        assert_eq!(live.strict_moderation, Some(false));
        assert_eq!(live.topic, preview.topic);
        assert_eq!(live.description, preview.description);
        assert_eq!(live.required_votes, preview.required_votes);
        assert!(!live.show_remaining_statements);
        assert!(live.show_onboarding);
        assert_eq!(live.moderation_policy_id, preview.moderation_policy_id);

        let updates = updates.lock().unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].1.strict_moderation, Some(false));
        assert_eq!(updates[0].1.topic, preview.topic);
        assert_eq!(updates[0].1.description, preview.description);
        Ok(())
    }

    #[tokio::test]
    async fn launch_moderates_when_preview_setting_is_unknown() -> Result<(), Box<dyn Error>> {
        let (service, updates) = poll_service_recording_updates();
        let preview = PolisToolConfig {
            strict_moderation: None,
            ..preview_config()
        };
        let live = launch(&preview, &service).await?;

        assert_eq!(live.strict_moderation, Some(true));
        assert_eq!(updates.lock().unwrap()[0].1.strict_moderation, Some(true));
        Ok(())
    }

    #[test]
    fn config_saved_before_onboarding_flag_has_onboarding_off() -> Result<(), Box<dyn Error>> {
        let config: PolisToolConfig = serde_json::from_value(serde_json::json!({
            "server_url": "polis.test",
            "poll_id": "poll",
            "admin_user": "u@mock.com",
            "admin_password": "pw",
            "required_votes": 10
        }))?;

        assert!(!config.show_onboarding);
        Ok(())
    }

    fn preview_comment(text: &str, is_seed: bool, status: ModerationStatus) -> WikiPollComment {
        let moderation = match status {
            ModerationStatus::Accepted => 1,
            ModerationStatus::Rejected => -1,
            ModerationStatus::Pending => 0,
        };
        WikiPollComment {
            txt: text.into(),
            is_seed,
            moderation,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn launch_carries_over_only_unrejected_seeds() -> Result<(), Box<dyn Error>> {
        let posted = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let mut service = MockWikiPollService::new();
        service
            .expect_create_random_admin_user()
            .returning(|| Box::pin(async { Ok(("u@mock.com".to_string(), "pw".to_string())) }));
        service
            .expect_login()
            .returning(|_| Box::pin(async { Ok("cookie".to_string()) }));
        service
            .expect_create_poll()
            .returning(|_| Box::pin(async { Ok("live_poll".to_string()) }));
        service
            .expect_update_poll_config()
            .returning(|_, _, _| Box::pin(async { Ok(WikiPoll::default()) }));
        service.expect_get_comments().returning(|_, _| {
            Box::pin(async {
                Ok(vec![
                    preview_comment("Accepted seed", true, ModerationStatus::Accepted),
                    preview_comment("Rejected seed", true, ModerationStatus::Rejected),
                    preview_comment("Pending seed", true, ModerationStatus::Pending),
                    preview_comment(
                        "Statement from preview testing",
                        false,
                        ModerationStatus::Accepted,
                    ),
                ])
            })
        });
        let recorded = posted.clone();
        service
            .expect_post_seed_comment()
            .returning(move |text, _, _| {
                recorded.lock().unwrap().push(text.to_string());
                Box::pin(async { Ok(Default::default()) })
            });
        let service: Arc<dyn WikiPollService> = Arc::new(service);

        launch(&preview_config(), &service).await?;

        assert_eq!(
            *posted.lock().unwrap(),
            vec!["Accepted seed".to_string(), "Pending seed".to_string()]
        );
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn polis_step_export_import_copies_only_seeds_and_settings(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let admin_count = Arc::new(AtomicUsize::new(0));
        let updates = Arc::new(std::sync::Mutex::new(Vec::new()));
        let posted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut service = MockWikiPollService::new();

        let count = admin_count.clone();
        service
            .expect_create_random_admin_user()
            .times(3)
            .returning(move || {
                let credentials = match count.fetch_add(1, Ordering::SeqCst) {
                    0 => (
                        "source@example.test".to_string(),
                        "source-password".to_string(),
                    ),
                    _ => ("new@example.test".to_string(), "new-password".to_string()),
                };
                Box::pin(async move { Ok(credentials) })
            });
        service.expect_login().returning(|login| {
            let cookie = format!("{}:{}", login.email, login.password);
            Box::pin(async move { Ok(cookie) })
        });
        service.expect_create_poll().times(3).returning(|cookie| {
            let poll_id = match cookie {
                "source@example.test:source-password" => "preview-poll",
                "new@example.test:new-password" => "imported-poll",
                _ => panic!("unexpected poll owner"),
            };
            Box::pin(async move { Ok(poll_id.to_string()) })
        });
        service
            .expect_get_comments()
            .times(6)
            .returning(|poll_id, cookie| {
                let comments = match poll_id {
                    "preview-poll" => {
                        assert_eq!(cookie, "source@example.test:source-password");
                        vec![preview_comment(
                            "Preview seed",
                            true,
                            ModerationStatus::Accepted,
                        )]
                    }
                    "live-poll" => {
                        assert_eq!(cookie, "live@example.test:live-password");
                        vec![
                            preview_comment("Live accepted", true, ModerationStatus::Accepted),
                            preview_comment("Live rejected", true, ModerationStatus::Rejected),
                            preview_comment("Live pending", true, ModerationStatus::Pending),
                            preview_comment(
                                "Participant statement",
                                false,
                                ModerationStatus::Accepted,
                            ),
                        ]
                    }
                    "imported-poll" => {
                        assert_eq!(cookie, "new@example.test:new-password");
                        vec![
                            WikiPollComment {
                                tid: 12,
                                ..preview_comment("Live accepted", true, ModerationStatus::Accepted)
                            },
                            WikiPollComment {
                                tid: 27,
                                ..preview_comment("Live pending", true, ModerationStatus::Accepted)
                            },
                        ]
                    }
                    _ => panic!("unexpected source poll"),
                };
                Box::pin(async move { Ok(comments) })
            });
        service
            .expect_get_xids()
            .times(2)
            .returning(|poll_id, cookie| {
                assert_eq!(poll_id, "imported-poll");
                assert_eq!(cookie, "new@example.test:new-password");
                Box::pin(async { Ok(vec![]) })
            });
        let recorded_updates = updates.clone();
        service
            .expect_update_poll_config()
            .times(3)
            .returning(move |poll_id, _, config| {
                recorded_updates.lock().unwrap().push((
                    poll_id.to_string(),
                    WikiPollConfigUpdate {
                        is_active: config.is_active,
                        topic: config.topic.clone(),
                        description: config.description.clone(),
                        strict_moderation: config.strict_moderation,
                    },
                ));
                Box::pin(async { Ok(WikiPoll::default()) })
            });
        let recorded_posts = posted.clone();
        service
            .expect_post_seed_comment()
            .times(4)
            .returning(move |text, poll_id, cookie| {
                recorded_posts.lock().unwrap().push((
                    text.to_string(),
                    poll_id.to_string(),
                    cookie.to_string(),
                ));
                Box::pin(async { Ok("new-statement-id".to_string()) })
            });

        let mut config = test_config()?;
        config.polis_url = "destination-polis.test".to_string();
        let state = Arc::new(
            test_state()
                .db(pool.clone())
                .config(config)
                .wiki_poll_service(Arc::new(service) as Arc<dyn WikiPollService>)
                .call()?,
        );
        let (app, mut session) = setup_app_and_session_with_state(state).await?;
        let (_, conversation, _) = session.create_random_unlaunched_conversation(&app).await?;
        let conversation_id = Uuid::parse_str(&extract::<String>("id", &conversation))?;
        let workflow_id = get_random_workflow_id(&app, &mut session, &conversation_id).await?;
        let (status, step, _) = session
            .create_workflow_step(
                &app,
                &conversation_id.to_string(),
                &workflow_id.to_string(),
                json!({
                    "name": "Poll step",
                    "step_order": 1,
                    "activation_rule": "manual",
                    "description": "A poll",
                    "is_offline": false,
                    "required": true,
                    "tool_setup": polis_tool_config(),
                }),
            )
            .await?;
        assert_eq!(status, StatusCode::CREATED, "{step}");
        let step: WorkflowStepDto = serde_json::from_value(step)?;
        let ToolConfig::Polis(mut preview) = step.preview_tool_config else {
            panic!("expected a Polis step");
        };
        preview.server_url = "source-polis.test".to_string();
        preview.topic = Some("Preview topic".to_string());
        preview.required_votes = Some(3);
        let live = PolisToolConfig {
            poll_id: "live-poll".to_string(),
            admin_user: "live@example.test".to_string(),
            admin_password: "live-password".to_string(),
            topic: Some("Live topic".to_string()),
            description: Some("Live description".to_string()),
            strict_moderation: Some(false),
            notify_moderators: false,
            required_votes: Some(7),
            show_remaining_statements: false,
            show_onboarding: true,
            moderation_policy_id: Some(Uuid::new_v4()),
            ..preview.clone()
        };
        sqlx::query("UPDATE workflow_step SET preview_tool_config = $1 WHERE id = $2")
            .bind(serde_json::to_value(ToolConfig::Polis(preview))?)
            .bind(step.id)
            .execute(&pool)
            .await?;

        let export_url = format!(
            "/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step/{}/export",
            step.id
        );
        let (status, draft_export, _) = session.get(&app, &export_url).await?;
        assert_eq!(status, StatusCode::OK, "{draft_export}");
        assert_eq!(
            draft_export["preview_tool_config"]["seed_statements"],
            json!(["Preview seed"])
        );
        assert_eq!(
            draft_export["preview_tool_config"]["topic"],
            "Preview topic"
        );

        sqlx::query("UPDATE workflow_step SET tool_config = $1 WHERE id = $2")
            .bind(serde_json::to_value(ToolConfig::Polis(live))?)
            .bind(step.id)
            .execute(&pool)
            .await?;
        let (status, preferred_export, _) = session.get(&app, &export_url).await?;
        assert_eq!(status, StatusCode::OK, "{preferred_export}");
        assert_eq!(
            preferred_export["preview_tool_config"]["seed_statements"],
            json!(["Live accepted", "Live pending"])
        );

        sqlx::query("UPDATE conversation SET is_live = true WHERE id = $1")
            .bind(conversation_id)
            .execute(&pool)
            .await?;
        let (status, live_export, _) = session.get(&app, &export_url).await?;
        assert_eq!(status, StatusCode::OK, "{live_export}");
        assert_eq!(
            live_export["preview_tool_config"],
            json!({
                "type": "polis",
                "seed_statements": ["Live accepted", "Live pending"],
                "topic": "Live topic",
                "description": "Live description",
                "strict_moderation": false,
                "notify_moderators": false,
                "required_votes": 7,
                "show_remaining_statements": false,
                "show_onboarding": true
            })
        );
        let serialized = live_export.to_string();
        for excluded in [
            "live-poll",
            "live@example.test",
            "live-password",
            "source-polis.test",
            "moderation_policy_id",
            "Live rejected",
            "Participant statement",
        ] {
            assert!(!serialized.contains(excluded), "export included {excluded}");
        }

        sqlx::query("UPDATE workflow_step SET tool_config = NULL WHERE id = $1")
            .bind(step.id)
            .execute(&pool)
            .await?;
        let (status, fallback_export, _) = session.get(&app, &export_url).await?;
        assert_eq!(status, StatusCode::OK, "{fallback_export}");
        assert_eq!(
            fallback_export["preview_tool_config"]["seed_statements"],
            json!(["Preview seed"])
        );

        for is_live in [false, true] {
            let (_, target, _) = session.create_random_unlaunched_conversation(&app).await?;
            let target_id = Uuid::parse_str(&extract::<String>("id", &target))?;
            sqlx::query("UPDATE conversation SET is_live = $1 WHERE id = $2")
                .bind(is_live)
                .bind(target_id)
                .execute(&pool)
                .await?;
            let target_workflow_id = get_random_workflow_id(&app, &mut session, &target_id).await?;
            let boundary = "import-boundary";
            let body = MultipartBodyBuilder::new(boundary.to_string())
                .add_file(
                    "step.json",
                    Some("application/json"),
                    &live_export.to_string(),
                )
                .build();
            let import_url = format!(
                "/conversation/{target_id}/workflow/{target_workflow_id}/workflow_step/import"
            );
            let (status, imported, _) = session
                .post_multipart(&app, &import_url, boundary, body.into())
                .await?;
            assert_eq!(status, StatusCode::CREATED, "{imported}");
            let imported: WorkflowStepDto = serde_json::from_value(imported)?;
            assert_ne!(imported.id, step.id);
            if is_live {
                assert_eq!(
                    imported.tool_config.as_ref(),
                    Some(&imported.preview_tool_config)
                );
            } else {
                assert!(imported.tool_config.is_none());
            }
            let (status, statements, _) = session
                .get(
                    &app,
                    &format!(
                        "/tools/polis/statement_aux?workflow_step_id={}",
                        imported.id
                    ),
                )
                .await?;
            assert_eq!(status, StatusCode::OK, "{statements}");
            let mut statements: Vec<PolisStatementAux> = serde_json::from_value(statements)?;
            statements.sort_by_key(|statement| statement.polis_statement_id);
            assert_eq!(statements.len(), 2);
            assert_eq!(statements[0].polis_statement_id, 12);
            assert_eq!(statements[0].statement_text, "Live accepted");
            assert_eq!(statements[1].polis_statement_id, 27);
            assert_eq!(statements[1].statement_text, "Live pending");
            assert!(statements.iter().all(|statement| {
                statement.is_seed
                    && statement.polis_conversation_id == "imported-poll"
                    && statement.moderation_status == ModerationStatus::Accepted
                    && statement.user_id.is_none()
            }));
            let ToolConfig::Polis(imported_config) = imported.preview_tool_config else {
                panic!("expected an imported Polis step");
            };
            assert_eq!(imported_config.server_url, "destination-polis.test");
            assert_eq!(imported_config.poll_id, "imported-poll");
            assert_eq!(imported_config.admin_user, "new@example.test");
            assert_eq!(imported_config.admin_password, "new-password");
            assert_eq!(imported_config.topic.as_deref(), Some("Live topic"));
            assert_eq!(
                imported_config.description.as_deref(),
                Some("Live description")
            );
            assert_eq!(imported_config.strict_moderation, Some(false));
            assert!(!imported_config.notify_moderators);
            assert_eq!(imported_config.required_votes, Some(7));
            assert!(!imported_config.show_remaining_statements);
            assert!(imported_config.show_onboarding);
            assert_eq!(imported_config.moderation_policy_id, None);
        }

        let updates = updates.lock().unwrap();
        assert_eq!(updates[1].0, "imported-poll");
        assert_eq!(updates[1].1.topic.as_deref(), Some("Live topic"));
        assert_eq!(
            updates[1].1.description.as_deref(),
            Some("Live description")
        );
        assert_eq!(updates[1].1.strict_moderation, Some(false));
        let expected_posts = vec![
            (
                "Live accepted".to_string(),
                "imported-poll".to_string(),
                "new@example.test:new-password".to_string(),
            ),
            (
                "Live pending".to_string(),
                "imported-poll".to_string(),
                "new@example.test:new-password".to_string(),
            ),
        ];
        assert_eq!(
            *posted.lock().unwrap(),
            [expected_posts.clone(), expected_posts].concat()
        );
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn polis_import_rolls_back_step_and_statements_when_sync_fails(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut service = MockWikiPollService::new();
        service.expect_create_random_admin_user().returning(|| {
            Box::pin(async { Ok(("import@example.test".into(), "password".into())) })
        });
        service
            .expect_login()
            .returning(|_| Box::pin(async { Ok("import-cookie".into()) }));
        service
            .expect_create_poll()
            .returning(|_| Box::pin(async { Ok("imported-poll".into()) }));
        service
            .expect_update_poll_config()
            .returning(|_, _, _| Box::pin(async { Ok(WikiPoll::default()) }));
        service
            .expect_post_seed_comment()
            .times(2)
            .returning(|_, _, _| Box::pin(async { Ok("0".into()) }));
        service
            .expect_get_xids()
            .returning(|_, _| Box::pin(async { Ok(vec![]) }));
        service.expect_get_comments().returning(|_, _| {
            Box::pin(async {
                Ok(vec![
                    preview_comment("First seed", true, ModerationStatus::Accepted),
                    WikiPollComment {
                        tid: 1,
                        txt: "Second seed".into(),
                        is_seed: true,
                        moderation: 42,
                        ..Default::default()
                    },
                ])
            })
        });
        let state = Arc::new(
            test_state()
                .db(pool.clone())
                .wiki_poll_service(Arc::new(service) as Arc<dyn WikiPollService>)
                .call()?,
        );
        let (app, mut session) = setup_app_and_session_with_state(state).await?;
        let (_, conversation, _) = session.create_random_unlaunched_conversation(&app).await?;
        let conversation_id = Uuid::parse_str(&extract::<String>("id", &conversation))?;
        let workflow_id = get_random_workflow_id(&app, &mut session, &conversation_id).await?;
        let export = json!({
            "format_version": 1,
            "primary_locale": "en",
            "name": "Imported poll",
            "description": "",
            "activation_rule": "manual",
            "is_offline": false,
            "required": true,
            "can_revisit": false,
            "request_user_share_permission": false,
            "preview_tool_config": {
                "type": "polis",
                "seed_statements": ["First seed", "Second seed"],
                "notify_moderators": true,
                "show_remaining_statements": true,
                "show_onboarding": false
            }
        });
        let boundary = "import-boundary";
        let body = MultipartBodyBuilder::new(boundary.to_string())
            .add_file("step.json", Some("application/json"), &export.to_string())
            .build();
        let (status, response, _) = session
            .post_multipart(
                &app,
                &format!(
                    "/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step/import"
                ),
                boundary,
                body.into(),
            )
            .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{response}");
        assert_eq!(
            response["err"],
            ComhairleError::WikiPollServiceError(WikiPollServiceError::UnknownModerationStatus)
                .to_string()
        );
        assert!(
            models::workflow_step::list(&pool, &workflow_id)
                .await?
                .is_empty()
        );
        let statements = polis_statement_aux::list(
            &pool,
            None,
            Some("imported-poll".into()),
            PolisStatementAuxFilterOptions::default(),
        )
        .await?;
        assert!(statements.is_empty());
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn import_polis_preserves_missing_vote_limit_and_defaults_unknown_moderation(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (service, updates) = poll_service_recording_updates();
        let state = Arc::new(
            test_state()
                .db(pool.clone())
                .wiki_poll_service(service)
                .call()?,
        );
        let mut connection = pool.acquire().await?;
        let mut context = super::super::ToolImportContext {
            conversation_id: Uuid::new_v4(),
            primary_locale: "en",
            db: &mut connection,
        };
        let export = PolisExIm {
            seed_statements: vec![],
            topic: None,
            description: None,
            strict_moderation: None,
            notify_moderators: true,
            required_votes: None,
            show_remaining_statements: true,
            show_onboarding: false,
        };

        let imported = PolisTool::import_tool(&export, &state, &mut context).await?;
        assert_eq!(imported.required_votes, None);
        assert_eq!(imported.strict_moderation, Some(true));
        assert_eq!(updates.lock().unwrap()[0].1.strict_moderation, Some(true));
        Ok(())
    }

    #[test]
    fn seed_export_rejects_unknown_moderation_status() {
        let comment = WikiPollComment {
            txt: "Unknown status".to_string(),
            is_seed: true,
            moderation: 42,
            ..Default::default()
        };
        assert!(matches!(
            statements_to_carry_over(vec![comment]),
            Err(ComhairleError::WikiPollServiceError(
                WikiPollServiceError::UnknownModerationStatus
            ))
        ));
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn only_the_moderation_team_can_list_step_translations(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut owner) = setup_default_app_and_session(&pool).await?;
        let workflow_step_id = setup_polis_step(&app, &mut owner).await?;
        let url = format!("/tools/polis/statement_translation?workflow_step_id={workflow_step_id}");

        let (status, _, _) = owner.get(&app, &url).await?;
        assert_eq!(status, StatusCode::OK);

        let mut intruder = UserSession::new(
            "intruder",
            crate::test_helpers::TEST_PASSWORD,
            "intruder@example.com",
        );
        intruder.signup(&app).await?;
        let (status, _, _) = intruder.get(&app, &url).await?;
        assert_eq!(status, StatusCode::FORBIDDEN);
        Ok(())
    }
}
