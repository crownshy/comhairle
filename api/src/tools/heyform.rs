use std::collections::HashMap;
use std::sync::Arc;

use aide::axum::ApiRouter;
use aide::axum::routing::get_with;
use async_trait::async_trait;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use heyform_sdk::client::HeyFormClient;
use heyform_sdk::{
    CreateFormInput, CreateHiddenFieldInput, CreateTeamInput, Form, FormField, FormKind,
    FormReport, FormReportResponse, InteractiveMode, LoginInput, Parent, SignUpInput, Submission,
    Submissions,
};
use rand::distributions::Alphanumeric;
use rand::seq::SliceRandom;
use rand::{Rng, thread_rng};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{ToolConfig, ToolConfigSanitize, ToolImpl};
use crate::error::ComhairleError;
use crate::middleware::permissions::{PermissionRequirement, authorize as permission_middleware};
use crate::models::permissions::ConversationResource;
use crate::models::permissions::conversation::Action;
use crate::routes::auth::RequiredAdminUser;
use crate::{ComhairleState, models};

mod public_report;

/// `(status, headers, body)` for a CSV download response.
type CsvExportResponse = (StatusCode, [(String, String); 2], String);

#[derive(Clone, Deserialize, Serialize, Debug, JsonSchema, PartialEq)]
pub struct HeyFormToolConfig {
    pub survey_id: String,
    pub survey_url: String,
    pub admin_user: String,
    pub admin_password: String,
    pub workspace_id: String,
    pub project_id: String,
    #[serde(default = "default_server_url")]
    pub server_url: String,
}

fn default_server_url() -> String {
    "forms.comhairle.scot".to_string()
}

#[inline(always)]
pub(crate) fn heyform_base_url(server_url: &str) -> String {
    if server_url.starts_with("http://") || server_url.starts_with("https://") {
        return server_url.to_string();
    }

    if cfg!(not(test)) {
        format!("https://{}", server_url)
    } else {
        format!("http://{}", server_url)
    }
}

impl ToolConfigSanitize for HeyFormToolConfig {
    fn sanitize(&self) -> Self {
        Self {
            survey_id: self.survey_id.clone(),
            survey_url: self.survey_url.clone(),
            admin_user: "".into(),
            admin_password: "".into(),
            workspace_id: self.workspace_id.clone(),
            project_id: self.project_id.clone(),
            server_url: self.server_url.clone(),
        }
    }
}

/// The HeyForm questions to copy onto a new form when the step is imported
#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone)]
pub struct HeyFormExIm {
    pub fields: Vec<FormField>,
    pub logics: Option<Vec<serde_json::Value>>,
}

#[derive(Clone, Deserialize, Serialize, Debug, JsonSchema)]
pub struct HeyFormToolSetup {
    #[serde(default = "default_server_url")]
    pub server_url: String,
}

#[derive(PartialEq, Clone, Deserialize, Serialize, Debug, JsonSchema)]
pub struct HeyFormReport;

fn generate_password() -> String {
    let mut rng = thread_rng();

    // Ensure at least one of each required character type
    let mut password = vec![
        char::from(rng.gen_range(b'a'..=b'z')),
        char::from(rng.gen_range(b'A'..=b'Z')),
        char::from(rng.gen_range(b'0'..=b'9')),
    ];

    // Fill remaining 9 characters from all alphanumeric
    password.extend((0..9).map(|_| char::from(rng.sample(Alphanumeric))));

    // Shuffle to avoid predictable pattern
    password.shuffle(&mut rng);
    password.into_iter().collect()
}

pub async fn launch(
    preview_config: &HeyFormToolConfig,
) -> Result<HeyFormToolConfig, ComhairleError> {
    let preview_form = fetch_form(preview_config).await?;
    let live_config = create_form(
        &preview_config.server_url,
        preview_form.fields.unwrap_or_default(),
        preview_form.logics,
    )
    .await?;

    Ok(live_config)
}

/// Logs in to the source form and returns its fields.
async fn fetch_form(config: &HeyFormToolConfig) -> Result<Form, ComhairleError> {
    let client = HeyFormClient::new(heyform_base_url(&config.server_url))?;
    client
        .login(LoginInput {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;
    let form = client.get_form(&config.survey_id).await?;
    Ok(form)
}

/// Creates a fresh HeyForm account/form and fillsit with the given fields.
async fn create_form(
    server_url: &str,
    fields: Vec<FormField>,
    logics: Option<Vec<serde_json::Value>>,
) -> Result<HeyFormToolConfig, ComhairleError> {
    let config = heyform_setup(&HeyFormToolSetup {
        server_url: server_url.to_string(),
    })
    .await?;

    let client = HeyFormClient::new(heyform_base_url(&config.server_url))?;
    client
        .login(LoginInput {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    client.update_poll(&config.survey_id, Some(fields)).await?;

    if let Some(logics) = logics {
        client.update_poll_logics(&config.survey_id, logics).await?;
    }

    Ok(config)
}

async fn heyform_setup(
    setup_config: &HeyFormToolSetup,
) -> Result<HeyFormToolConfig, ComhairleError> {
    let client = HeyFormClient::new(heyform_base_url(&setup_config.server_url))?;

    let username: String = rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(10)
        .map(char::from)
        .collect();

    let email = format!("{username}@comhairle.com");

    let password: String = generate_password();

    let signup_input = SignUpInput {
        name: username,
        email: email.clone(),
        password: password.clone(),
        team_id: None,
        invite_code: None,
    };

    client.signup(signup_input).await?;

    let login_input = LoginInput {
        email: email.clone(),
        password: password.clone(),
    };

    client.login(login_input).await?;

    let workspace_input = CreateTeamInput {
        name: "comhairle workspace".to_string(),
        avatar: None,
        members: None,
    };

    let workspace_id = client.create_workspace(workspace_input).await?;
    let project_id = client.get_teams().await?[0].projects[0].id.clone();

    let poll_input = CreateFormInput {
        project_id: project_id.clone(),
        name: Some("ComhairleForm".to_string()),
        interactive_mode: InteractiveMode::Conversational,
        kind: FormKind::Poll,
        name_schema: Some(vec![serde_json::json!({
            "id": "title",
            "title": "ComhairleForm",
            "kind": "title"
        })]),
    };

    let poll_id = client.create_poll(poll_input).await?;

    let hidden_field_input = CreateHiddenFieldInput {
        form_id: poll_id.clone(),
        field_id: "comhairle_user_id".to_string(),
        field_name: "comhairle_user_id".to_string(),
    };

    client.create_form_hidden_field(hidden_field_input).await?;

    let custom_css = r#"
        .heyform-container {
            background: linear-gradient(135deg, #667eea 0%, #764ba2 100%);
        }
        .heyform-question {
            color: #ffffff;
            font-family: 'Arial', sans-serif;
        }
        .heyform-button {
            background-color: #4CAF50;
            border: none;
            color: white;
            padding: 15px 32px;
            text-align: center;
            border-radius: 8px;
        }
    "#;
    client.set_custom_css(&poll_id, custom_css).await?;

    let poll_url = client.publish_poll(&poll_id, None).await?;

    Ok(HeyFormToolConfig {
        admin_user: email,
        admin_password: password,
        survey_url: poll_url,
        survey_id: poll_id,
        workspace_id,
        project_id,
        server_url: setup_config.server_url.to_string(),
    })
}

/// Zero-sized marker type for HeyForm tool implementation
pub struct HeyFormTool;

#[async_trait]
impl ToolImpl for HeyFormTool {
    type Config = HeyFormToolConfig;
    type Setup = HeyFormToolSetup;
    type Report = HeyFormReport;
    type ExportImport = HeyFormExIm;

    async fn setup(
        setup: &Self::Setup,
        _state: &Arc<ComhairleState>,
        _db: &mut sqlx::PgConnection,
        _scope: crate::models::translations::TranslationScope,
        _locale: &str,
    ) -> Result<Self::Config, ComhairleError> {
        // Delegate to existing setup function
        heyform_setup(setup).await
    }

    async fn clone_tool(
        config: &Self::Config,
        _state: &Arc<ComhairleState>,
    ) -> Result<Self::Config, ComhairleError> {
        // Delegate to existing launch function
        launch(config).await
    }

    fn sanitize(config: Self::Config) -> Self::Config {
        config.sanitize()
    }

    async fn delete(
        config: &Self::Config,
        _state: &Arc<ComhairleState>,
        _workflow_step_id: &Uuid,
    ) -> Result<(), ComhairleError> {
        let client = HeyFormClient::new(heyform_base_url(&config.server_url))?;

        client
            .login(LoginInput {
                email: config.admin_user.clone(),
                password: config.admin_password.clone(),
            })
            .await?;

        client.delete_poll(&config.survey_id).await?;

        Ok(())
    }

    async fn export_tool(
        config: &Self::Config,
        _state: &Arc<ComhairleState>,
    ) -> Result<Self::ExportImport, ComhairleError> {
        let form = fetch_form(config).await?;

        Ok(Self::ExportImport {
            fields: form.fields.unwrap_or_default(),
            logics: form.logics,
        })
    }

    async fn import_tool(
        config: &Self::ExportImport,
        state: &Arc<ComhairleState>,
        _context: &mut super::ToolImportContext<'_>,
    ) -> Result<Self::Config, ComhairleError> {
        create_form(
            &state.config.heyform_url,
            config.fields.clone(),
            config.logics.clone(),
        )
        .await
    }

    fn routes() -> ApiRouter<Arc<ComhairleState>> {
        ApiRouter::new()
            .merge(public_report::routes())
            .api_route(
                "/survey_tool/workflow_step/{workflow_step_id}/form",
                get_with(form, |op| {
                    op.id("HeyFormGetForm")
                        .tag("Tools")
                        .summary("Get HeyForm form for a workflow step")
                        .description("Fetches the form for the HeyForm tool attached to a workflow step")
                        .response::<200, Json<Form>>()
                }),
            )
            .api_route(
                "/survey_tool/workflow_step/{workflow_step_id}/form_report",
                get_with(form_report, |op| {
                    op.id("HeyFormGetFormReport")
                        .tag("Tools")
                        .summary("Get HeyForm report for a workflow step")
                        .description("Fetches the form report for the HeyForm tool attached to a workflow step")
                        .response::<200, Json<FormReport>>()
                }),
            )
            .api_route(
                "/survey_tool/workflow_step/{workflow_step_id}/submissions",
                get_with(submissions, |op| {
                    op.id("HeyFormGetSubmissions")
                        .tag("Tools")
                        .summary("Get HeyForm submissions for a workflow step")
                        .description("Fetches the form submissions for the HeyForm tool attached to a workflow step")
                        .response::<200, Json<Submissions>>()
                }),
            )
            .api_route(
                "/survey_tool/workflow_step/{workflow_step_id}/insights",
                get_with(insights, |op| {
                    op.id("HeyFormGetInsights")
                        .tag("Tools")
                        .summary("Get labelled survey insights for a workflow step")
                        .description(
                            "Combines the HeyForm form definition with its aggregate report to \
                             produce a per-question breakdown with human-readable question titles \
                             and choice labels resolved from the form schema.",
                        )
                        .response::<200, Json<SurveyInsights>>()
                }),
            )
            .api_route(
                "/survey_tool/conversation/{conversation_id}/workflow_step/{step_id}/submissions/csv",
                get_with(submissions_csv, |op| {
                    op.id("HeyFormExportSubmissionsCsv")
                        .tag("Tools")
                        .summary("Export raw survey submissions as CSV")
                        .description(
                            "Downloads one row per respondent and one column per question, with \
                             choice ids resolved to their labels. Unaggregated, unlike /insights.",
                        )
                }).route_layer(from_fn_with_state(
                    PermissionRequirement::<ConversationResource>::new(Action::Export),
                    permission_middleware::<ConversationResource>,
                )),
            )
    }
}

pub(crate) async fn get_heyform_config_for_workflow_step(
    state: &Arc<ComhairleState>,
    workflow_step_id: Uuid,
) -> Result<HeyFormToolConfig, ComhairleError> {
    let workflow_step = models::workflow_step::get_by_id(&state.db, &workflow_step_id).await?;

    match (workflow_step.tool_config, workflow_step.preview_tool_config) {
        (Some(ToolConfig::HeyForm(config)), _) => Ok(config),
        (None, ToolConfig::HeyForm(config)) => Ok(config),
        _ => Err(ComhairleError::WorkflowStepHasWrongType("HeyForm".into())),
    }
}

/// Get heyform form data for a given survey tool configuration
pub async fn form(
    State(state): State<Arc<ComhairleState>>,
    Path(workflow_step_id): Path<Uuid>,
    RequiredAdminUser(_user): RequiredAdminUser,
) -> Result<(StatusCode, Json<Form>), ComhairleError> {
    let config = get_heyform_config_for_workflow_step(&state, workflow_step_id).await?;
    let client = HeyFormClient::new(heyform_base_url(&config.server_url))?;

    client
        .login(LoginInput {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    let form = client.get_form(&config.survey_id).await?;

    Ok((StatusCode::OK, Json(form)))
}

/// Get heyform form report data for a given survey tool configuration
pub async fn form_report(
    State(state): State<Arc<ComhairleState>>,
    Path(workflow_step_id): Path<Uuid>,
    RequiredAdminUser(_user): RequiredAdminUser,
) -> Result<(StatusCode, Json<FormReport>), ComhairleError> {
    let config = get_heyform_config_for_workflow_step(&state, workflow_step_id).await?;
    let client = HeyFormClient::new(heyform_base_url(&config.server_url))?;

    client
        .login(LoginInput {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    let report = client.get_form_report(config.survey_id.clone()).await?;

    Ok((StatusCode::OK, Json(report)))
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct SubmissionsQuery {
    pub category: Option<String>,
}

/// Helper to fetch all pages of submissions for a survey from HeyForm.
pub async fn fetch_all_submissions(
    client: &HeyFormClient,
    survey_id: &str,
    category: &str,
) -> Result<Vec<Submission>, heyform_sdk::HeyFormError> {
    let mut submissions = Vec::new();
    let mut page = 1;
    loop {
        let page_submissions = client
            .get_form_submissions(survey_id.to_string(), category.to_string(), page)
            .await?;

        if page_submissions.submissions.is_empty() {
            break;
        }
        submissions.extend(page_submissions.submissions);
        page += 1;
    }
    Ok(submissions)
}

/// Get heyform submission data for a given survey tool configuration
/// Queries are paginated, so we want to collect all pages of submissions and return them as a single vector
pub async fn submissions(
    State(state): State<Arc<ComhairleState>>,
    Path(workflow_step_id): Path<Uuid>,
    RequiredAdminUser(_user): RequiredAdminUser,
    Query(query): Query<SubmissionsQuery>,
) -> Result<(StatusCode, Json<Submissions>), ComhairleError> {
    let config = get_heyform_config_for_workflow_step(&state, workflow_step_id).await?;
    let client = HeyFormClient::new(heyform_base_url(&config.server_url))?;

    client
        .login(LoginInput {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    let category = match query.category {
        Some(cat) if matches!(cat.as_str(), "inbox" | "spam" | "starred" | "archive") => {
            cat.to_string()
        }
        None => "inbox".to_string(), // Default to inbox if no category is provided
        _ => return Err(ComhairleError::BadRequest("Invalid category".into())),
    };

    let submissions = fetch_all_submissions(&client, &config.survey_id, &category).await?;

    Ok((
        StatusCode::OK,
        Json(Submissions {
            total: submissions.len() as u32,
            submissions,
        }),
    ))
}

// Keep public function for backwards compatibility
#[allow(
    dead_code,
    reason = "This function is kept for backwards compatibility."
)]
pub async fn setup(setup_config: &HeyFormToolSetup) -> Result<HeyFormToolConfig, ComhairleError> {
    heyform_setup(setup_config).await
}

/// A single answer choice within an insight question, with its response count.
#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct InsightChoice {
    /// The choice identifier as stored by HeyForm.
    pub id: String,
    /// Human-readable label for this choice.
    pub label: String,
    /// Number of times this choice was selected.
    pub count: i64,
}

/// One individual submission answer for a free-text or numeric question.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct InsightSubmission {
    /// The HeyForm submission identifier.
    pub submission_id: String,
    /// The raw answer value. For short-text questions this is a JSON string;
    /// for opinion-scale questions it is a JSON number; for other kinds it
    /// may be a structured object. Preserved as-is from the form report.
    pub value: serde_json::Value,
    /// The submission timestamp (end_at Unix epoch timestamp).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submitted_at: Option<i64>,
}

/// Per-question insight data: the question title resolved from the form schema
/// alongside the aggregate response breakdown from the form report.
#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct InsightQuestion {
    /// The field identifier as stored by HeyForm.
    pub id: String,
    /// The question kind/type (e.g., "short_text", "multiple_choice", "opinion_scale", "yes_no").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Human-readable question title extracted from the form schema.
    /// Falls back to the field ID when the schema contains no plain-text title.
    pub title: String,
    /// Number of times this question was answered.
    pub answered: u32,
    /// Total number of responses recorded for this question.
    pub total: u32,
    /// Field properties
    #[serde(skip_serializing_if = "Option::is_none")]
    pub properties: Option<HashMap<String, serde_json::Value>>,
    /// Per-choice breakdown. Present only for choice-based question kinds
    /// (multiple-choice, single-choice, picture-choice, etc.).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<InsightChoice>>,
    /// Individual submission answers. Present for free-text, opinion-scale,
    /// and other non-choice question kinds where the aggregate report carries
    /// no per-answer breakdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submissions: Option<Vec<InsightSubmission>>,
}

/// The fully labelled survey insights for a workflow step, combining the
/// form schema with its aggregate report data.
#[derive(Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct SurveyInsights {
    pub questions: Vec<InsightQuestion>,
}

/// Extracts a plain-text title from a HeyForm field `title` value.
///
/// HeyForm encodes question titles as a JSON array of rich-text nodes. Nodes
/// can be:
/// - A plain string (the common case, e.g. `"What is your "`).
/// - A nested array representing a rich-text inline element such as a link
///   (`["a", ["age"], {...}]`); we extract the text from position 1 if it is
///   itself a string or a single-element string array.
/// - An object with a `"text"` key (an older/alternative HeyForm encoding).
///
/// All extracted text fragments are concatenated. Returns `None` when no
/// plain-text content can be found so callers can fall back to the field ID.
fn extract_field_title(title: &serde_json::Value) -> Option<String> {
    let nodes = title.as_array()?;
    let text: String = nodes
        .iter()
        .filter_map(|node| {
            if let Some(s) = node.as_str() {
                // Plain string node -- the most common format.
                return Some(s.to_owned());
            }
            if let Some(arr) = node.as_array() {
                // Nested array: ["a", <content>, <attrs>]
                // <content> at index 1 can be a plain string or a
                // single-element array containing a string.
                let content = arr.get(1)?;
                if let Some(s) = content.as_str() {
                    return Some(s.to_owned());
                }
                if let Some(inner) = content.as_array()
                    && let Some(s) = inner.first().and_then(|v| v.as_str())
                {
                    return Some(s.to_owned());
                }
                return None;
            }
            // Object node with a "text" key (alternative encoding).
            node.get("text").and_then(|t| t.as_str()).map(str::to_owned)
        })
        .collect();
    if text.is_empty() { None } else { Some(text) }
}

/// Checks if the HeyForm value is empty (the user skipped the question)
fn is_empty_value(value: &serde_json::Value) -> bool {
    let val = value.to_string();

    val == "\"\"" || val == "{\"value\":[]}"
}

/// Resolves the list of [`InsightChoice`]s for one question.
///
/// The report's `chooses` array already carries `id`, `label`, and `count`
/// for each choice. We trust those values directly, cross-referencing the form
/// field's `properties.choices` only to fill in the label when the report
/// omits it (which can happen for older HeyForm versions).
fn resolve_choices(
    report_response: &FormReportResponse,
    field_choices_by_id: &HashMap<String, String>,
) -> Option<Vec<InsightChoice>> {
    let chooses = report_response.chooses.as_deref()?;

    let resolved: Vec<InsightChoice> = chooses
        .iter()
        .filter_map(|choose| {
            let id = choose.get("id")?.as_str()?.to_owned();
            // Prefer the label already present in the report; fall back to
            // the form field's choice label, then the choice ID itself.
            let label = choose
                .get("label")
                .and_then(|l| l.as_str())
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .or_else(|| field_choices_by_id.get(&id).cloned())
                .unwrap_or_else(|| id.clone());
            let count = choose.get("count").and_then(|c| c.as_i64()).unwrap_or(0);
            Some(InsightChoice { id, label, count })
        })
        .collect();

    if resolved.is_empty() {
        None
    } else {
        Some(resolved)
    }
}

/// Indexes a form's fields by ID, flattening `group` fields' subfields into
/// the same map (each subfield tagged with its parent via
/// `properties.parent`) so every question-bearing field, nested or not, is a
/// single O(1) look-up away.
fn build_fields_by_id(form: &Form) -> HashMap<String, FormField> {
    let mut fields_by_id: HashMap<String, FormField> = HashMap::new();
    for field in form.fields.as_deref().unwrap_or_default().iter() {
        if matches!(
            field.kind.as_str(),
            "statement" | "payment" | "welcome" | "thank_you"
        ) {
            continue;
        }

        fields_by_id.insert(field.id.clone(), field.clone());

        if field.kind == "group" {
            let fields = field
                .properties
                .as_ref()
                .and_then(|p| p.get("fields"))
                .and_then(|p| p.as_array());

            let Some(fields) = fields else {
                continue;
            };

            let parent = Parent {
                id: field.id.clone(),
                title: extract_field_title(field.title.as_ref().unwrap_or_default())
                    .unwrap_or_default(),
            };

            for subfield in fields.iter() {
                let subfield: Result<FormField, serde_json::Error> =
                    serde_json::from_value(subfield.clone());
                let Ok(mut subfield) = subfield else {
                    continue;
                };

                let properties = subfield.properties.as_mut();
                if let Some(properties) = properties {
                    properties.insert(
                        "parent".to_string(),
                        serde_json::to_value(parent.clone()).unwrap_or_default(),
                    );
                }

                fields_by_id.insert(subfield.id.clone(), subfield);
            }
        }
    }
    fields_by_id
}

/// Builds the fully labelled [`SurveyInsights`] by joining a form definition,
/// its aggregate report, and full submissions list.
///
/// This is the pure transformation layer. The handler fetches all resources
/// and delegates here, keeping network I/O and business logic separate.
pub fn build_survey_insights(
    form: &Form,
    report: &FormReport,
    submissions: &[Submission],
) -> SurveyInsights {
    let fields_by_id = build_fields_by_id(form);

    let mut submissions_by_field: HashMap<String, Vec<InsightSubmission>> = HashMap::new();
    let mut seen_answers: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();

    // 1. Process full submissions from `Submissions` endpoint (which covers all question types including opinion_scale, etc.)
    for submission in submissions {
        let sub_id = &submission.id;
        let submitted_at = if submission.end_at != 0 {
            Some(submission.end_at)
        } else {
            None
        };
        for answer in &submission.answers {
            if let Some(field_id) = answer.get("id").and_then(|v| v.as_str())
                && let Some(val) = answer.get("value")
                && !val.is_null()
                && !is_empty_value(val)
            {
                let key = (field_id.to_string(), sub_id.clone());
                if seen_answers.insert(key) {
                    submissions_by_field
                        .entry(field_id.to_string())
                        .or_default()
                        .push(InsightSubmission {
                            submission_id: sub_id.clone(),
                            value: val.clone(),
                            submitted_at,
                        });
                }
            }
        }
    }

    // 2. Fall back to report.submissions (for any answers present in report not already captured)
    for report_sub in &report.submissions {
        let field_id = &report_sub.id;
        for answer in &report_sub.answers {
            if let Some(val) = &answer.value
                && !val.is_null()
                && !is_empty_value(val)
            {
                let key = (field_id.clone(), answer.submission_id.clone());
                if seen_answers.insert(key) {
                    let submitted_at = if answer.end_at != 0 {
                        Some(answer.end_at)
                    } else {
                        None
                    };
                    submissions_by_field
                        .entry(field_id.clone())
                        .or_default()
                        .push(InsightSubmission {
                            submission_id: answer.submission_id.clone(),
                            value: val.clone(),
                            submitted_at,
                        });
                }
            }
        }
    }

    let questions = report
        .responses
        .iter()
        .filter_map(|response| {
            let field = fields_by_id.get(&response.id)?;

            // Resolve the question title from the form field, falling back to
            // the field ID when no plain-text title is available.
            let title = field
                .title
                .as_ref()
                .and_then(extract_field_title)
                .unwrap_or_else(|| response.id.clone());

            // Build a choice-ID-to-label index from the form field properties
            // so that we can fill gaps left by the report.
            let field_choices_by_id: HashMap<String, String> = field
                .properties
                .as_ref()
                .and_then(|properties| properties.get("choices"))
                .and_then(|choices| choices.as_array())
                .map(|choices| {
                    choices
                        .iter()
                        .filter_map(|choice| {
                            let choice = choice.as_object()?;

                            let id = choice
                                .get("id")
                                .and_then(|id| id.as_str())
                                .map(|id| id.to_string())
                                .unwrap_or_default();
                            let label = choice
                                .get("label")
                                .and_then(|l| l.as_str())
                                .map(|l| l.to_string())
                                .unwrap_or_default();
                            Some((id, label))
                        })
                        .collect()
                })
                .unwrap_or_default();

            let choices = resolve_choices(response, &field_choices_by_id);

            let answered = submissions_by_field
                .get(&response.id)
                .unwrap_or(&Vec::new())
                .len() as u32;

            // Attach individual submission answers for non-choice questions.
            // Choice-based questions already have a full aggregate breakdown
            // via `choices`; for everything else (short_text, opinion_scale,
            // etc.) the per-answer values are the only meaningful content.
            let submissions = if choices.is_none() {
                submissions_by_field.get(&response.id).cloned()
            } else {
                None
            };

            Some(InsightQuestion {
                id: response.id.clone(),
                kind: Some(field.kind.clone()),
                title,
                answered,
                total: response.total,
                properties: field.properties.clone(),
                choices,
                submissions,
            })
        })
        .collect();

    SurveyInsights { questions }
}

/// Returns fully labelled survey insights for a workflow step.
///
/// Fetches the form schema, aggregate report, and full submissions from HeyForm concurrently,
/// then joins them so that each question and each choice carries a
/// human-readable label rather than an opaque ID, and non-choice questions carry answer values.
pub async fn insights(
    State(state): State<Arc<ComhairleState>>,
    Path(workflow_step_id): Path<Uuid>,
    RequiredAdminUser(_user): RequiredAdminUser,
) -> Result<(StatusCode, Json<SurveyInsights>), ComhairleError> {
    let config = get_heyform_config_for_workflow_step(&state, workflow_step_id).await?;
    let client = HeyFormClient::new(heyform_base_url(&config.server_url))?;

    client
        .login(LoginInput {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    // Fetch the form definition, aggregate report, and full submissions concurrently.
    let (form, report, submissions) = tokio::try_join!(
        client.get_form(&config.survey_id),
        client.get_form_report(config.survey_id.clone()),
        fetch_all_submissions(&client, &config.survey_id, "inbox"),
    )?;

    let survey_insights = build_survey_insights(&form, &report, &submissions);

    Ok((StatusCode::OK, Json(survey_insights)))
}

/// Builds a choice-id-to-label map from a field's `properties.choices`, for
/// rendering raw choice answers (which carry only ids) as readable text.
fn choice_label_map(field: &FormField) -> HashMap<String, String> {
    field
        .properties
        .as_ref()
        .and_then(|p| p.get("choices"))
        .and_then(|c| c.as_array())
        .map(|choices| {
            choices
                .iter()
                .filter_map(|choice| {
                    let choice = choice.as_object()?;
                    let id = choice.get("id")?.as_str()?.to_string();
                    let label = choice
                        .get("label")
                        .and_then(|l| l.as_str())
                        .unwrap_or(&id)
                        .to_string();
                    Some((id, label))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Renders a raw HeyForm answer value as a CSV cell. HeyForm's answer
/// payloads vary in shape by field kind (plain scalar, `{ value: [ids] }`,
/// a name/address/date-range/file object, or a choice-id-to-count map for
/// matrix questions), so this reads the JSON shape directly rather than
/// switching on the field's declared kind. Choice ids resolve to their
/// label via `choices` wherever one is found.
fn format_answer_value(value: &serde_json::Value, choices: &HashMap<String, String>) -> String {
    match value {
        serde_json::Value::Null => String::new(),
        serde_json::Value::Bool(b) => if *b { "Yes" } else { "No" }.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => choices.get(s).cloned().unwrap_or_else(|| s.clone()),
        serde_json::Value::Array(items) => items
            .iter()
            .map(|v| format_answer_value(v, choices))
            .collect::<Vec<_>>()
            .join("; "),
        serde_json::Value::Object(obj) => {
            if let Some(serde_json::Value::Array(ids)) = obj.get("value") {
                return ids
                    .iter()
                    .map(|v| format_answer_value(v, choices))
                    .collect::<Vec<_>>()
                    .join("; ");
            }
            if let (Some(first), Some(last)) = (obj.get("firstName"), obj.get("lastName")) {
                return format!(
                    "{} {}",
                    first.as_str().unwrap_or_default(),
                    last.as_str().unwrap_or_default()
                )
                .trim()
                .to_string();
            }
            if let (Some(start), Some(end)) = (obj.get("start"), obj.get("end")) {
                return format!(
                    "{} - {}",
                    start.as_str().unwrap_or_default(),
                    end.as_str().unwrap_or_default()
                );
            }
            if let (Some(filename), Some(url)) = (obj.get("filename"), obj.get("url")) {
                return format!(
                    "{} - {}",
                    filename.as_str().unwrap_or_default(),
                    url.as_str().unwrap_or_default()
                );
            }
            if obj.contains_key("address1") {
                return obj
                    .values()
                    .filter_map(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
            }
            // Matrix answers: a choice-id-to-count map.
            if !obj.is_empty() && obj.values().all(|v| v.is_number()) {
                return obj
                    .iter()
                    .map(|(id, count)| {
                        format!(
                            "{}: {}",
                            choices.get(id).cloned().unwrap_or_else(|| id.clone()),
                            count
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
            }
            value.to_string()
        }
    }
}

/// Builds a CSV with one row per submission and one column per question
/// (in form order, including flattened `group` subfields), resolving choice
/// ids to their labels via the form schema. Includes the `comhairle_user_id`
/// hidden field so responses can be joined back to the Comhairle user.
fn build_submissions_csv(
    form: &Form,
    submissions: &[Submission],
) -> Result<String, ComhairleError> {
    let fields_by_id = build_fields_by_id(form);

    // Walk the form in its declared order, flattening group subfields in
    // place, so columns match the order respondents saw the questions in.
    let mut ordered_fields: Vec<&FormField> = Vec::new();
    for field in form.fields.as_deref().unwrap_or_default().iter() {
        if field.kind == "group" {
            let subfield_ids = field
                .properties
                .as_ref()
                .and_then(|p| p.get("fields"))
                .and_then(|p| p.as_array())
                .map(|fields| {
                    fields
                        .iter()
                        .filter_map(|f| f.get("id").and_then(|id| id.as_str()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            for id in subfield_ids {
                if let Some(subfield) = fields_by_id.get(id) {
                    ordered_fields.push(subfield);
                }
            }
        } else if let Some(resolved) = fields_by_id.get(&field.id) {
            ordered_fields.push(resolved);
        }
    }

    let titles: Vec<String> = ordered_fields
        .iter()
        .map(|field| {
            field
                .title
                .as_ref()
                .and_then(extract_field_title)
                .unwrap_or_else(|| field.id.clone())
        })
        .collect();

    let mut csv_output = Vec::new();
    {
        let mut writer = csv::Writer::from_writer(&mut csv_output);

        let mut header = vec![
            "submission_id".to_string(),
            "submitted_at".to_string(),
            "comhairle_user_id".to_string(),
        ];
        header.extend(titles);
        writer.write_record(&header)?;

        for submission in submissions {
            let mut answers_by_id: HashMap<&str, &serde_json::Value> = HashMap::new();
            for answer in &submission.answers {
                if let Some(id) = answer.get("id").and_then(|v| v.as_str())
                    && let Some(value) = answer.get("value")
                {
                    answers_by_id.insert(id, value);
                }
            }

            let submitted_at = if submission.end_at != 0 {
                chrono::DateTime::from_timestamp(submission.end_at, 0)
                    .map(|dt| dt.to_rfc3339())
                    .unwrap_or_default()
            } else {
                String::new()
            };

            let comhairle_user_id = submission
                .hidden_fields
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find(|field| field.name == "comhairle_user_id")
                .and_then(|field| field.value.clone())
                .unwrap_or_default();

            let mut row = vec![submission.id.clone(), submitted_at, comhairle_user_id];
            for field in &ordered_fields {
                let cell = answers_by_id
                    .get(field.id.as_str())
                    .filter(|value| !is_empty_value(value))
                    .map(|value| format_answer_value(value, &choice_label_map(field)))
                    .unwrap_or_default();
                row.push(cell);
            }
            writer.write_record(&row)?;
        }

        writer.flush()?;
    }

    Ok(String::from_utf8(csv_output)?)
}

/// Returns the raw survey submissions for a workflow step as a CSV download,
/// one row per respondent and one column per question. Unlike `/insights`,
/// values are not aggregated.
pub async fn submissions_csv(
    State(state): State<Arc<ComhairleState>>,
    Path((_conversation_id, workflow_step_id)): Path<(Uuid, Uuid)>,
    RequiredAdminUser(_user): RequiredAdminUser,
) -> Result<CsvExportResponse, ComhairleError> {
    let config = get_heyform_config_for_workflow_step(&state, workflow_step_id).await?;
    let client = HeyFormClient::new(heyform_base_url(&config.server_url))?;

    client
        .login(LoginInput {
            email: config.admin_user.clone(),
            password: config.admin_password.clone(),
        })
        .await?;

    let (form, submissions) = tokio::try_join!(
        client.get_form(&config.survey_id),
        fetch_all_submissions(&client, &config.survey_id, "inbox"),
    )?;

    let csv_string = build_submissions_csv(&form, &submissions)?;
    let filename = format!(
        "survey-submissions-{}.csv",
        chrono::Utc::now().format("%Y-%m-%d")
    );

    Ok((
        StatusCode::OK,
        [
            (
                "Content-Type".to_string(),
                "text/csv; charset=utf-8".to_string(),
            ),
            (
                "Content-Disposition".to_string(),
                format!("attachment; filename=\"{}\"", filename),
            ),
        ],
        csv_string,
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::error::Error;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::extract::State;
    use axum::routing::post;
    use heyform_sdk::{
        Form, FormField, FormReport, FormReportAnswer, FormReportResponse, FormReportSubmission,
        HiddenFieldAnswer, Submission, SubmissionCategory, Submissions,
    };
    use serde_json::json;
    use sqlx::PgPool;
    use tokio::net::TcpListener;

    use super::*;
    use crate::models::model_test_helpers::{
        get_random_conversation_id, get_random_workflow_id, setup_default_app_and_session,
    };
    use crate::routes::workflow_steps::dto::WorkflowStepDto;
    use crate::setup_server;
    use crate::test_helpers::{
        MultipartBodyBuilder, UserSession, heyform_tool_config, test_config, test_state,
    };

    #[derive(Clone)]
    struct MockHeyFormState {
        submission_calls: Arc<AtomicUsize>,
        form_count: Arc<AtomicUsize>,
        /// Every GraphQL payload received, in order, so tests can assert on outgoing calls.
        requests: Arc<Mutex<Vec<serde_json::Value>>>,
        /// Conditional logic returned by `formDetail`; `None` models a form without logic.
        form_logics: Option<serde_json::Value>,
    }

    /// One jump rule and one calculate rule, so differently shaped payloads must pass through unchanged.
    fn sample_form_logics() -> serde_json::Value {
        json!([{
            "fieldId": "report-1",
            "payloads": [
                {
                    "id": "logic-1",
                    "condition": { "comparison": "is", "expected": "c-red" },
                    "action": { "kind": "navigate", "fieldId": "report-2" }
                },
                {
                    "id": "logic-2",
                    "condition": { "comparison": "is_any_of", "expected": ["c-red", "c-blue"] },
                    "action": { "kind": "calculate", "variable": "score", "operator": "addition", "value": 1 }
                }
            ]
        }])
    }

    fn workflow_steps_url(conversation_id: &Uuid, workflow_id: &Uuid) -> String {
        format!("/conversation/{conversation_id}/workflow/{workflow_id}/workflow_step")
    }

    async fn create_heyform_step_with_conversation(
        app: &crate::App,
        session: &mut crate::test_helpers::UserSession,
        server_url: &str,
    ) -> Result<(Uuid, WorkflowStepDto), Box<dyn Error>> {
        let conversation_id = get_random_conversation_id(app, session).await?;
        let workflow_id = get_random_workflow_id(app, session, &conversation_id).await?;
        let mut tool_setup = heyform_tool_config();
        tool_setup["server_url"] = json!(server_url);

        let (status, value, _) = session
            .create_workflow_step(
                app,
                &conversation_id.to_string(),
                &workflow_id.to_string(),
                json!({
                    "name": "Survey step",
                    "step_order": 1,
                    "activation_rule": "manual",
                    "description": "<p>Tell us what you think</p>",
                    "is_offline": false,
                    "required": true,
                    "tool_setup": tool_setup,
                }),
            )
            .await?;
        assert!(
            status.is_success(),
            "failed to create heyform step: {value}"
        );

        Ok((conversation_id, serde_json::from_value(value)?))
    }

    async fn export_step(
        app: &crate::App,
        session: &mut crate::test_helpers::UserSession,
        conversation_id: &Uuid,
        step: &WorkflowStepDto,
    ) -> Result<(StatusCode, serde_json::Value), Box<dyn Error>> {
        let url = format!(
            "{}/{}/export",
            workflow_steps_url(conversation_id, &step.workflow_id),
            step.id
        );
        let (status, value, _) = session.get(app, &url).await?;
        Ok((status, value))
    }

    async fn import_step(
        app: &crate::App,
        session: &mut crate::test_helpers::UserSession,
        conversation_id: &Uuid,
        workflow_id: &Uuid,
        file_contents: &str,
    ) -> Result<(StatusCode, serde_json::Value), Box<dyn Error>> {
        let boundary = "import-boundary";
        let body = MultipartBodyBuilder::new(boundary.to_string())
            .add_file("step.json", Some("application/json"), file_contents)
            .build();
        let url = format!(
            "{}/import",
            workflow_steps_url(conversation_id, workflow_id)
        );
        let (status, value, _) = session
            .post_multipart(app, &url, boundary, body.into())
            .await?;
        Ok((status, value))
    }

    fn requests_with_operation(
        state: &MockHeyFormState,
        operation: &str,
    ) -> Vec<serde_json::Value> {
        state
            .requests
            .lock()
            .expect("mock request log poisoned")
            .iter()
            .filter(|request| request["operationName"] == operation)
            .cloned()
            .collect()
    }

    #[test]
    fn generate_password_is_12_ascii_alphanumeric_chars() {
        for _ in 0..100 {
            let password = generate_password();

            assert_eq!(password.len(), 12, "unexpected length: {password}");
            assert!(
                password.chars().all(|c| c.is_ascii_alphanumeric()),
                "non-alphanumeric char in: {password}"
            );
        }
    }

    #[test]
    fn generate_password_produces_different_passwords() {
        let passwords: HashSet<String> = (0..100).map(|_| generate_password()).collect();

        assert_eq!(passwords.len(), 100);
    }

    fn create_form_report() -> FormReport {
        FormReport {
            responses: vec![FormReportResponse {
                id: "report-1".to_string(),
                total: 42,
                kind: Some("multiple_choice".to_string()),
                title: Some("Test Form Report".to_string()),
                count: 42,
                average: 12f64,
                chooses: Some(vec![serde_json::json!({
                    "id": "choose-1",
                    "label": "Test Choose 1",
                    "image": "https://example.com/image.png",
                    "icon": {
                        "name": "star",
                        "color": "#FFD700",
                        "background": "#0000FF",
                    },
                    "color": "#FF0000",
                    "score": 10,
                    "is_expected": true,
                    "count": 5,
                })]),
            }],
            submissions: vec![FormReportSubmission {
                id: "submission-1".to_string(),
                answers: vec![FormReportAnswer {
                    submission_id: "submission-1".to_string(),
                    kind: "text".to_string(),
                    value: Some(serde_json::json!("Sample answer")),
                    end_at: 1735689600,
                }],
            }],
        }
    }

    fn create_submission() -> Submission {
        Submission {
            id: "submission-1".to_string(),
            category: Some(SubmissionCategory::Inbox),
            title: Some("First response".to_string()),
            answers: vec![HashMap::from([
                ("question-1".to_string(), serde_json::json!("Answer 1")),
                ("question-2".to_string(), serde_json::json!("Answer 2")),
            ])],
            hidden_fields: Some(vec![HiddenFieldAnswer {
                id: "hidden-1".to_string(),
                name: "comhairle_user_id".to_string(),
                value: Some("user-123".to_string()),
            }]),
            variables: Some(vec![serde_json::json!({
                "some_variable": "some_value",
            })]),
            end_at: 1735689600,
        }
    }

    fn create_submissions() -> Submissions {
        Submissions {
            total: 1,
            submissions: vec![create_submission()],
        }
    }

    async fn mock_graphql(
        State(state): State<MockHeyFormState>,
        Json(payload): Json<serde_json::Value>,
    ) -> Json<serde_json::Value> {
        state
            .requests
            .lock()
            .expect("mock request log poisoned")
            .push(payload.clone());

        let query = payload
            .get("query")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        let operation_name = payload
            .get("operationName")
            .and_then(|value| value.as_str())
            .unwrap_or_default();

        if query.contains("query signUp") {
            return Json(json!({
                "data": {
                    "signUp": true
                }
            }));
        }

        if query.contains("query login") {
            return Json(json!({
                "data": {
                    "login": true
                }
            }));
        }

        if operation_name == "createTeam" || query.contains("mutation createTeam") {
            return Json(json!({
                "data": {
                    "createTeam": "team-1"
                }
            }));
        }

        if query.contains("query {") && query.contains("teams {") {
            return Json(json!({
                "data": {
                    "teams": [
                        {
                            "id": "team-1",
                            "name": "comhairle workspace",
                            "ownerId": "owner-1",
                            "inviteCode": "invite-1",
                            "avatar": null,
                            "memberCount": 1,
                            "createdAt": "2025-01-01T00:00:00.000Z",
                            "projects": [
                                {
                                    "id": "project-1",
                                    "teamId": "team-1",
                                    "name": "project-1"
                                }
                            ]
                        }
                    ]
                }
            }));
        }

        if operation_name == "createFormHiddenField"
            || query.contains("mutation createFormHiddenField")
        {
            return Json(json!({
                "data": {
                    "createFormHiddenField": true
                }
            }));
        }

        if operation_name == "createForm" || query.contains("mutation createForm(") {
            let form_number = state.form_count.fetch_add(1, Ordering::SeqCst) + 1;
            return Json(json!({
                "data": {
                    "createForm": format!("form-{form_number}")
                }
            }));
        }

        if operation_name == "updateFormTheme" || query.contains("mutation updateFormTheme(") {
            return Json(json!({
                "data": {
                    "updateFormTheme": true
                }
            }));
        }

        if operation_name == "updateFormSchemas" || query.contains("mutation updateFormSchemas(") {
            return Json(json!({
                "data": {
                    "updateFormSchemas": true
                }
            }));
        }

        if operation_name == "updateFormLogics" || query.contains("mutation updateFormLogics(") {
            return Json(json!({
                "data": {
                    "updateFormLogics": true
                }
            }));
        }

        if operation_name == "updateForm" || query.contains("mutation updateForm(") {
            return Json(json!({
                "data": {
                    "updateForm": true
                }
            }));
        }

        if operation_name == "deleteForm" || query.contains("mutation deleteForm") {
            return Json(json!({
                "data": {
                    "deleteForm": true
                }
            }));
        }

        if query.contains("query formDetail") {
            return Json(json!({
                "data": {
                    "formDetail": {
                        "id": "form-1",
                        "teamId": "team-1",
                        "projectId": "project-1",
                        "name": "Test Form",
                        "description": null,
                        "interactiveMode": null,
                        "kind": null,
                        "settings": null,
                        "fields": [{
                            "id": "report-1",
                            "title": "Favourite colour?",
                            "description": null,
                            "kind": "multiple_choice",
                            "validations": null,
                            "properties": { "choices": [ {"id": "c-red",  "label": "Red"}, {"id": "c-blue", "label": "Blue"} ] },
                            "layout": null,
                            "width": null,
                            "hide": null,
                            "frozen": null
                        }],
                        "logics": state.form_logics,
                        "themeSettings": null,
                        "draft": null,
                        "status": null
                    },
                }
            }));
        }

        if operation_name == "formReport" || query.contains("query formReport") {
            return Json(
                serde_json::to_value(json!({
                    "data": {
                        "formReport": create_form_report(),
                    }
                }))
                .expect("Failed to serialize FormReport"),
            );
        }

        if operation_name == "submissions" || query.contains("query submissions") {
            // First two calls return submissions with one submission, subsequent calls return empty submissions.
            // This allows us to test the pagination logic in the `submissions` function.
            let call_index = state.submission_calls.fetch_add(1, Ordering::SeqCst);
            if call_index < 2 {
                return Json(
                    serde_json::to_value(json!({
                        "data": {
                            "submissions": create_submissions(),
                        }
                    }))
                    .expect("Failed to serialize Submissions"),
                );
            }

            return Json(json!({
                "data": {
                    "submissions": {
                        "total": 0,
                        "submissions": []
                    }
                }
            }));
        }

        tracing::warn!("Mock HeyForm server received unexpected query: {}", query);

        Json(json!({ "data": {} }))
    }

    async fn start_mock_heyform_server()
    -> Result<(String, tokio::task::JoinHandle<()>), Box<dyn Error>> {
        let (url, server, _) = start_mock_heyform_server_with_state().await?;
        Ok((url, server))
    }

    async fn start_mock_heyform_server_with_state()
    -> Result<(String, tokio::task::JoinHandle<()>, MockHeyFormState), Box<dyn Error>> {
        start_mock_heyform_server_with(Some(sample_form_logics())).await
    }

    async fn start_mock_heyform_server_with(
        form_logics: Option<serde_json::Value>,
    ) -> Result<(String, tokio::task::JoinHandle<()>, MockHeyFormState), Box<dyn Error>> {
        let state = MockHeyFormState {
            submission_calls: Arc::new(AtomicUsize::new(0)),
            form_count: Arc::new(AtomicUsize::new(0)),
            requests: Arc::new(Mutex::new(Vec::new())),
            form_logics,
        };

        let app = Router::new()
            .route("/graphql", post(mock_graphql))
            .with_state(state.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        Ok((address.to_string(), server, state))
    }

    async fn create_heyform_workflow_step(
        app: &crate::App,
        session: &mut crate::test_helpers::UserSession,
        server_url: &str,
    ) -> Result<WorkflowStepDto, Box<dyn Error>> {
        let conversation_id = get_random_conversation_id(app, session).await?;
        let workflow_id = get_random_workflow_id(app, session, &conversation_id).await?;

        let mut tool_setup = heyform_tool_config();
        tool_setup["server_url"] = json!(server_url);

        let (status, value, _) = session
            .create_workflow_step(
                app,
                &conversation_id.to_string(),
                &workflow_id.to_string(),
                json!({
                    "name": "test_workflow_step",
                    "step_order": 1,
                    "activation_rule": "manual",
                    "description": "A test workflow_step with heyform tool",
                    "is_offline": false,
                    "required": false,
                    "tool_setup": tool_setup,
                }),
            )
            .await?;

        assert!(status.is_success(), "error response status");

        Ok(serde_json::from_value(value)?)
    }

    /// Index of the first recorded request whose query contains `needle`.
    fn find_request(requests: &[serde_json::Value], needle: &str) -> Option<usize> {
        requests.iter().position(|request| {
            request["query"]
                .as_str()
                .is_some_and(|query| query.contains(needle))
        })
    }

    fn preview_config(mock_url: &str) -> HeyFormToolConfig {
        HeyFormToolConfig {
            survey_id: "preview-form".to_string(),
            survey_url: format!("http://{mock_url}/form/preview-form"),
            admin_user: "preview-admin@comhairle.com".to_string(),
            admin_password: "preview-password".to_string(),
            workspace_id: "preview-team".to_string(),
            project_id: "preview-project".to_string(),
            server_url: mock_url.to_string(),
        }
    }

    #[tokio::test]
    async fn launch_copies_preview_form_fields_into_new_form() -> Result<(), Box<dyn Error>> {
        let (mock_url, mock_server, mock_state) = start_mock_heyform_server_with_state().await?;
        let preview_config = preview_config(&mock_url);

        let live_config = launch(&preview_config).await?;

        // The live config points at the newly created form under a new account.
        assert_eq!(live_config.survey_id, "form-1");
        assert_eq!(
            live_config.survey_url,
            format!("http://{mock_url}/form/form-1")
        );
        assert_eq!(live_config.workspace_id, "team-1");
        assert_eq!(live_config.project_id, "project-1");
        assert_eq!(live_config.server_url, preview_config.server_url);
        assert_ne!(live_config.admin_user, preview_config.admin_user);
        assert_ne!(live_config.admin_password, preview_config.admin_password);

        let requests = mock_state
            .requests
            .lock()
            .expect("mock request log poisoned")
            .clone();

        // The preview form is read using the preview credentials.
        let preview_login = find_request(&requests, "query login").expect("no login request");
        assert_eq!(
            requests[preview_login]["variables"]["input"]["email"],
            json!(preview_config.admin_user)
        );
        assert_eq!(
            requests[preview_login]["variables"]["input"]["password"],
            json!(preview_config.admin_password)
        );
        let form_detail =
            find_request(&requests, "query formDetail").expect("no formDetail request");
        assert!(preview_login < form_detail, "form fetched before login");
        assert_eq!(
            requests[form_detail]["variables"]["input"]["formId"],
            json!("preview-form")
        );

        // A new account is created and used to write the fields to the new form.
        assert!(
            find_request(&requests, "query signUp").is_some(),
            "no signUp request"
        );
        let live_login = requests
            .iter()
            .rposition(|request| {
                request["query"]
                    .as_str()
                    .is_some_and(|query| query.contains("query login"))
            })
            .expect("no login request");
        assert_eq!(
            requests[live_login]["variables"]["input"]["email"],
            json!(live_config.admin_user)
        );

        let update_schemas = requests
            .iter()
            .position(|request| request["operationName"] == "updateFormSchemas")
            .expect("no updateFormSchemas request");
        assert!(
            live_login < update_schemas,
            "fields written before live login"
        );
        let update_input = &requests[update_schemas]["variables"]["input"];
        assert_eq!(update_input["formId"], json!("form-1"));
        let copied_fields: Vec<FormField> = serde_json::from_value(update_input["fields"].clone())?;
        assert_eq!(copied_fields.len(), 1);
        assert_eq!(copied_fields[0].id, "report-1");
        assert_eq!(copied_fields[0].title, Some(json!("Favourite colour?")));

        mock_server.abort();
        Ok(())
    }

    fn request_position(requests: &[serde_json::Value], operation: &str) -> Option<usize> {
        requests
            .iter()
            .position(|request| request["operationName"] == operation)
    }

    #[tokio::test]
    async fn launch_copies_preview_logics_into_new_form() -> Result<(), Box<dyn Error>> {
        let (mock_url, mock_server, mock_state) = start_mock_heyform_server_with_state().await?;

        let live_config = launch(&preview_config(&mock_url)).await?;

        let requests = mock_state
            .requests
            .lock()
            .expect("mock request log poisoned")
            .clone();
        let update_schemas =
            request_position(&requests, "updateFormSchemas").expect("fields were not copied");
        let update_logics =
            request_position(&requests, "updateFormLogics").expect("logics were not copied");
        assert!(
            update_schemas < update_logics,
            "logics must be written after the fields they refer to"
        );
        let logics_input = &requests[update_logics]["variables"]["input"];
        assert_eq!(logics_input["formId"], json!(live_config.survey_id));
        assert_eq!(logics_input["logics"], sample_form_logics());

        mock_server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn launch_without_preview_logics_skips_logic_update() -> Result<(), Box<dyn Error>> {
        let (mock_url, mock_server, mock_state) = start_mock_heyform_server_with(None).await?;

        launch(&preview_config(&mock_url)).await?;

        assert_eq!(
            requests_with_operation(&mock_state, "updateFormSchemas").len(),
            1
        );
        assert!(requests_with_operation(&mock_state, "updateFormLogics").is_empty());

        mock_server.abort();
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn launching_conversation_copies_heyform_preview_into_new_live_form(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (mock_url, mock_server, mock_state) = start_mock_heyform_server_with_state().await?;
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let (_, conversation, _) = session.create_random_unlaunched_conversation(&app).await?;
        let conversation_id: Uuid = serde_json::from_value(conversation["id"].clone())?;
        let workflow_id = get_random_workflow_id(&app, &mut session, &conversation_id).await?;
        let mut tool_setup = heyform_tool_config();
        tool_setup["server_url"] = json!(mock_url);
        let (status, value, _) = session
            .create_workflow_step(
                &app,
                &conversation_id.to_string(),
                &workflow_id.to_string(),
                json!({
                    "name": "Survey step",
                    "step_order": 1,
                    "activation_rule": "manual",
                    "description": "<p>Tell us what you think</p>",
                    "is_offline": false,
                    "required": true,
                    "tool_setup": tool_setup,
                }),
            )
            .await?;
        assert!(
            status.is_success(),
            "failed to create heyform step: {value}"
        );
        let step: WorkflowStepDto = serde_json::from_value(value)?;
        assert!(
            step.tool_config.is_none(),
            "unlaunched step should have no live config"
        );

        let (status, value, _) = session
            .put(
                &app,
                &format!("/conversation/{conversation_id}/launch"),
                axum::body::Body::empty(),
            )
            .await?;
        assert_eq!(status, StatusCode::OK, "{value}");

        let launched = models::workflow_step::get_by_id(&pool, &step.id).await?;
        let ToolConfig::HeyForm(preview) = launched.preview_tool_config else {
            panic!("preview config is not heyform");
        };
        let Some(ToolConfig::HeyForm(live)) = launched.tool_config else {
            panic!("launch did not set a heyform live config");
        };
        assert_eq!(
            preview.survey_id, "form-1",
            "preview form should be untouched"
        );
        assert_eq!(live.survey_id, "form-2", "launch should create a new form");
        assert_ne!(live.admin_user, preview.admin_user);

        let update_schemas = requests_with_operation(&mock_state, "updateFormSchemas");
        let live_fields = update_schemas.last().expect("fields were not copied");
        assert_eq!(live_fields["variables"]["input"]["formId"], "form-2");
        assert_eq!(
            live_fields["variables"]["input"]["fields"][0]["id"],
            "report-1"
        );

        let update_logics = requests_with_operation(&mock_state, "updateFormLogics");
        let live_logics = update_logics.last().expect("logics were not copied");
        assert_eq!(live_logics["variables"]["input"]["formId"], "form-2");
        assert_eq!(
            live_logics["variables"]["input"]["logics"],
            sample_form_logics()
        );

        mock_server.abort();
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_return_form_report(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (mock_url, mock_server) = start_mock_heyform_server().await?;
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let workflow_step = create_heyform_workflow_step(&app, &mut session, &mock_url).await?;

        let (status, value, _) = session
            .get(
                &app,
                &format!(
                    "/tools/survey_tool/workflow_step/{}/form_report",
                    workflow_step.id
                ),
            )
            .await?;

        assert!(status.is_success(), "error response status");

        // Check that the report has the expected values
        let report: FormReport = serde_json::from_value(value)?;
        assert_eq!(report, create_form_report());

        mock_server.abort();
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_return_submissions(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (mock_url, mock_server) = start_mock_heyform_server().await?;
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let workflow_step = create_heyform_workflow_step(&app, &mut session, &mock_url).await?;

        let (status, value, _) = session
            .get(
                &app,
                &format!(
                    "/tools/survey_tool/workflow_step/{}/submissions?category=inbox",
                    workflow_step.id
                ),
            )
            .await?;

        assert!(status.is_success(), "error response status");

        let submissions = serde_json::from_value::<Submissions>(value)?;
        assert_ne!(submissions, create_submissions());
        assert_eq!(submissions.total, 2);
        assert!(
            submissions
                .submissions
                .iter()
                .all(|s| *s == create_submission())
        );

        mock_server.abort();
        Ok(())
    }

    // --- Unit tests for the pure build_survey_insights logic ---

    fn make_form_with_choice_field() -> Form {
        Form {
            id: "form-1".to_string(),
            team_id: "team-1".to_string(),
            project_id: "project-1".to_string(),
            name: Some("Test Form".to_string()),
            description: None,
            interactive_mode: None,
            kind: None,
            settings: None,
            fields: Some(vec![FormField {
                id: "q-1".to_string(),
                // HeyForm encodes titles as rich-text JSON arrays.
                title: Some(json!([{"text": "Favourite colour?"}])),
                description: None,
                kind: "multiple_choice".to_string(),
                validations: None,
                properties: Some(HashMap::from([(
                    "choices".to_string(),
                    json!([
                        {"id": "c-red",  "label": "Red"},
                        {"id": "c-blue", "label": "Blue"}
                    ]),
                )])),
                layout: None,
                width: None,
                hide: None,
                frozen: None,
            }]),
            logics: None,
            theme_settings: None,
            draft: None,
            status: None,
        }
    }

    #[test]
    fn build_submissions_csv_includes_comhairle_user_id_column() {
        let form = make_form_with_choice_field();
        let submission = Submission {
            id: "submission-1".to_string(),
            category: None,
            title: None,
            answers: vec![HashMap::from([
                ("id".to_string(), json!("q-1")),
                ("value".to_string(), json!("c-red")),
            ])],
            hidden_fields: Some(vec![HiddenFieldAnswer {
                id: "hidden-1".to_string(),
                name: "comhairle_user_id".to_string(),
                value: Some("user-123".to_string()),
            }]),
            variables: None,
            end_at: 1735689600,
        };

        let csv_string = build_submissions_csv(&form, &[submission]).expect("csv builds");
        let mut reader = csv::Reader::from_reader(csv_string.as_bytes());

        let headers = reader.headers().expect("headers").clone();
        assert_eq!(
            headers.iter().collect::<Vec<_>>(),
            vec![
                "submission_id",
                "submitted_at",
                "comhairle_user_id",
                "Favourite colour?"
            ]
        );

        let record = reader
            .records()
            .next()
            .expect("one row")
            .expect("valid row");
        assert_eq!(record.get(0), Some("submission-1"));
        assert_eq!(record.get(2), Some("user-123"));
        assert_eq!(record.get(3), Some("Red"));
    }

    #[test]
    fn build_submissions_csv_leaves_comhairle_user_id_blank_when_missing() {
        let form = make_form_with_choice_field();
        let submission = Submission {
            id: "submission-2".to_string(),
            category: None,
            title: None,
            answers: vec![],
            hidden_fields: None,
            variables: None,
            end_at: 0,
        };

        let csv_string = build_submissions_csv(&form, &[submission]).expect("csv builds");
        let mut reader = csv::Reader::from_reader(csv_string.as_bytes());

        let record = reader
            .records()
            .next()
            .expect("one row")
            .expect("valid row");
        assert_eq!(record.get(2), Some(""));
    }

    fn make_report_with_choices() -> FormReport {
        FormReport {
            responses: vec![FormReportResponse {
                id: "q-1".to_string(),
                kind: Some("multiple_choice".to_string()),
                title: Some("Favourite colour?".to_string()),
                total: 10,
                count: 10,
                average: 0.0,
                chooses: Some(vec![
                    json!({"id": "c-red",  "label": "Red",  "count": 7}),
                    json!({"id": "c-blue", "label": "Blue", "count": 3}),
                ]),
            }],
            submissions: vec![],
        }
    }

    #[test]
    fn build_survey_insights_resolves_question_title_object_node() {
        // Older / alternative encoding: [{"text": "..."}]
        let form = make_form_with_choice_field();
        let report = make_report_with_choices();
        let insights = build_survey_insights(&form, &report, &[]);

        assert_eq!(insights.questions.len(), 1);
        assert_eq!(insights.questions[0].title, "Favourite colour?");
        assert_eq!(
            insights.questions[0].kind.as_deref(),
            Some("multiple_choice")
        );
    }

    #[test]
    fn build_survey_insights_resolves_question_title_plain_string_nodes() {
        // Real HeyForm encoding: plain strings (and nested link arrays).
        // e.g. ["What is your ", ["a", ["age"], {...}], "?"]
        let mut form = make_form_with_choice_field();
        if let Some(fields) = form.fields.as_mut() {
            fields[0].title = Some(json!(["What is your ", ["a", ["age"], {}], "?"]));
        }
        let report = make_report_with_choices();
        let insights = build_survey_insights(&form, &report, &[]);

        assert_eq!(insights.questions[0].title, "What is your age?");
    }

    #[test]
    fn build_survey_insights_resolves_choice_labels_and_counts() {
        let form = make_form_with_choice_field();
        let report = make_report_with_choices();
        let insights = build_survey_insights(&form, &report, &[]);

        let choices = insights.questions[0]
            .choices
            .as_ref()
            .expect("choices present");
        assert_eq!(choices.len(), 2);

        let red = choices
            .iter()
            .find(|c| c.id == "c-red")
            .expect("red choice");
        assert_eq!(red.label, "Red");
        assert_eq!(red.count, 7);

        let blue = choices
            .iter()
            .find(|c| c.id == "c-blue")
            .expect("blue choice");
        assert_eq!(blue.label, "Blue");
        assert_eq!(blue.count, 3);
    }

    #[test]
    fn build_survey_insights_falls_back_to_field_id_when_no_title() {
        let mut form = make_form_with_choice_field();
        // Remove the title so the fallback path is exercised.
        if let Some(fields) = form.fields.as_mut() {
            fields[0].title = None;
        }
        let report = make_report_with_choices();
        let insights = build_survey_insights(&form, &report, &[]);

        assert_eq!(insights.questions[0].title, "q-1");
    }

    #[test]
    fn build_survey_insights_falls_back_to_form_choice_label_when_report_label_missing() {
        let form = make_form_with_choice_field();
        let mut report = make_report_with_choices();
        // Strip the label from the report's choice to test the fallback path.
        if let Some(chooses) = report.responses[0].chooses.as_mut() {
            chooses[0] = json!({"id": "c-red", "count": 7});
        }
        let insights = build_survey_insights(&form, &report, &[]);

        let choices = insights.questions[0]
            .choices
            .as_ref()
            .expect("choices present");
        let red = choices
            .iter()
            .find(|c| c.id == "c-red")
            .expect("red choice");
        // Label should come from the form field properties.
        assert_eq!(red.label, "Red");
    }

    #[test]
    fn build_survey_insights_attaches_submissions_for_non_choice_questions() {
        // A free-text question carries no `chooses`, so individual submission
        // values should be surfaced in `submissions`.
        let form = Form {
            id: "form-1".to_string(),
            team_id: "team-1".to_string(),
            project_id: "project-1".to_string(),
            name: Some("Test Form".to_string()),
            description: None,
            interactive_mode: None,
            kind: None,
            settings: None,
            fields: Some(vec![FormField {
                id: "q-text".to_string(),
                title: Some(json!(["What is your name?"])),
                description: None,
                kind: "short_text".to_string(),
                validations: None,
                properties: None,
                layout: None,
                width: None,
                hide: None,
                frozen: None,
            }]),
            logics: None,
            theme_settings: None,
            draft: None,
            status: None,
        };
        let report = FormReport {
            responses: vec![FormReportResponse {
                id: "q-text".to_string(),
                kind: Some("short_text".to_string()),
                title: None,
                total: 2,
                count: 2,
                average: 0.0,
                chooses: None,
            }],
            submissions: vec![FormReportSubmission {
                id: "q-text".to_string(),
                answers: vec![
                    FormReportAnswer {
                        submission_id: "sub-1".to_string(),
                        kind: "short_text".to_string(),
                        value: Some(json!("Alice")),
                        end_at: 1000,
                    },
                    FormReportAnswer {
                        submission_id: "sub-2".to_string(),
                        kind: "short_text".to_string(),
                        value: Some(json!("Bob")),
                        end_at: 2000,
                    },
                ],
            }],
        };

        let insights = build_survey_insights(&form, &report, &[]);

        assert_eq!(insights.questions.len(), 1);
        let q = &insights.questions[0];
        assert_eq!(q.title, "What is your name?");
        assert!(q.choices.is_none(), "no choices for a short_text question");

        let subs = q.submissions.as_ref().expect("submissions present");
        assert_eq!(subs.len(), 2);
        assert!(
            subs.iter()
                .any(|s| s.submission_id == "sub-1" && s.value == json!("Alice"))
        );
        assert!(
            subs.iter()
                .any(|s| s.submission_id == "sub-2" && s.value == json!("Bob"))
        );
    }

    #[test]
    fn build_survey_insights_attaches_submissions_from_full_submissions_list() {
        let form = Form {
            id: "form-1".to_string(),
            team_id: "team-1".to_string(),
            project_id: "project-1".to_string(),
            name: Some("Test Form".to_string()),
            description: None,
            interactive_mode: None,
            kind: None,
            settings: None,
            fields: Some(vec![FormField {
                id: "q-scale".to_string(),
                title: Some(json!(["How much do you like ice cream?"])),
                description: None,
                kind: "opinion_scale".to_string(),
                validations: None,
                properties: None,
                layout: None,
                width: None,
                hide: None,
                frozen: None,
            }]),
            logics: None,
            theme_settings: None,
            draft: None,
            status: None,
        };
        let report = FormReport {
            responses: vec![FormReportResponse {
                id: "q-scale".to_string(),
                kind: Some("opinion_scale".to_string()),
                title: None,
                total: 1,
                count: 1,
                average: 10.0,
                chooses: None,
            }],
            submissions: vec![],
        };
        let full_submissions = vec![Submission {
            id: "sub-100".to_string(),
            category: None,
            title: None,
            answers: vec![HashMap::from([
                ("id".to_string(), json!("q-scale")),
                ("kind".to_string(), json!("opinion_scale")),
                ("value".to_string(), json!(10)),
            ])],
            hidden_fields: None,
            variables: None,
            end_at: 1000,
        }];

        let insights = build_survey_insights(&form, &report, &full_submissions);

        assert_eq!(insights.questions.len(), 1);
        let q = &insights.questions[0];
        assert_eq!(q.title, "How much do you like ice cream?");
        assert!(q.choices.is_none());

        let subs = q.submissions.as_ref().expect("submissions present");
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].submission_id, "sub-100");
        assert_eq!(subs[0].value, json!(10));
        assert_eq!(subs[0].submitted_at, Some(1000));
    }

    #[test]
    fn build_survey_insights_no_submissions_for_choice_questions() {
        // Choice questions must not also get a `submissions` list.
        let form = make_form_with_choice_field();
        let mut report = make_report_with_choices();
        // Add a submission entry for the same field to confirm it is suppressed.
        report.submissions.push(FormReportSubmission {
            id: "q-1".to_string(),
            answers: vec![FormReportAnswer {
                submission_id: "sub-x".to_string(),
                kind: "multiple_choice".to_string(),
                value: Some(json!("c-red")),
                end_at: 1000,
            }],
        });
        let insights = build_survey_insights(&form, &report, &[]);

        assert!(insights.questions[0].submissions.is_none());
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_return_insights(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (mock_url, mock_server) = start_mock_heyform_server().await?;
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let workflow_step = create_heyform_workflow_step(&app, &mut session, &mock_url).await?;

        let (status, value, _) = session
            .get(
                &app,
                &format!(
                    "/tools/survey_tool/workflow_step/{}/insights",
                    workflow_step.id
                ),
            )
            .await?;

        assert!(status.is_success(), "error response status");

        let insights: SurveyInsights = serde_json::from_value(value)?;
        // The mock form_report returns one response ("report-1") with one choose.
        // The mock form returns no fields, so titles fall back to field IDs.
        assert_eq!(insights.questions.len(), 1);
        assert_eq!(insights.questions[0].id, "report-1");
        // No matching form field => title falls back to the field ID.
        assert_eq!(insights.questions[0].title, "report-1");

        mock_server.abort();
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn export_heyform_step_returns_fields_without_credentials(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (mock_url, mock_server, _) = start_mock_heyform_server_with_state().await?;
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let (conversation_id, step) =
            create_heyform_step_with_conversation(&app, &mut session, &mock_url).await?;

        let (status, export) = export_step(&app, &mut session, &conversation_id, &step).await?;

        assert_eq!(status, StatusCode::OK, "{export}");
        assert_eq!(export["preview_tool_config"]["type"], "heyform");
        assert_eq!(export["preview_tool_config"]["fields"][0]["id"], "report-1");
        assert_eq!(
            export["preview_tool_config"]["logics"],
            sample_form_logics()
        );
        assert_eq!(export["name"], "Survey step");
        assert_eq!(export["required"], true);
        assert_eq!(export["primary_locale"], "en");

        let serialized = export.to_string();
        for secret in [
            "admin_user",
            "admin_password",
            "survey_id",
            "workspace_id",
            "project_id",
        ] {
            assert!(!serialized.contains(secret), "export leaked {secret}");
        }
        assert!(export.get("id").is_none() && export.get("workflow_id").is_none());

        mock_server.abort();
        Ok(())
    }

    /// Imports create forms on `config.heyform_url`, so it must point at the mock.
    async fn setup_app_with_mock_heyform(
        pool: &PgPool,
        mock_url: &str,
    ) -> Result<(crate::App, UserSession), Box<dyn Error>> {
        let mut config = test_config()?;
        config.heyform_url = mock_url.to_string();
        let state = Arc::new(test_state().db(pool.clone()).config(config).call()?);
        let app = setup_server(state).await?;
        let mut session = UserSession::new_admin();
        session.signup(&app).await?;
        Ok((app, session))
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn import_heyform_step_creates_new_form_with_exported_fields(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (mock_url, mock_server, mock_state) = start_mock_heyform_server_with_state().await?;
        let (app, mut session) = setup_app_with_mock_heyform(&pool, &mock_url).await?;

        let (conversation_id, step) =
            create_heyform_step_with_conversation(&app, &mut session, &mock_url).await?;
        let (_, export) = export_step(&app, &mut session, &conversation_id, &step).await?;

        let (status, value) = import_step(
            &app,
            &mut session,
            &conversation_id,
            &step.workflow_id,
            &export.to_string(),
        )
        .await?;

        assert_eq!(status, StatusCode::CREATED, "{value}");
        let imported: WorkflowStepDto = serde_json::from_value(value)?;
        assert_ne!(imported.id, step.id);
        assert_eq!(
            imported.step_order, 2,
            "import should append to the workflow"
        );

        let ToolConfig::HeyForm(imported_config) = imported.preview_tool_config else {
            panic!("imported step is not a heyform step");
        };
        assert_eq!(imported_config.survey_id, "form-2");

        let schema_updates = requests_with_operation(&mock_state, "updateFormSchemas");
        let import_update = schema_updates.last().expect("fields were not copied");
        assert_eq!(import_update["variables"]["input"]["formId"], "form-2");
        assert_eq!(
            import_update["variables"]["input"]["fields"][0]["id"],
            "report-1"
        );

        let logic_updates = requests_with_operation(&mock_state, "updateFormLogics");
        let import_logics = logic_updates.last().expect("logics were not copied");
        assert_eq!(import_logics["variables"]["input"]["formId"], "form-2");
        assert_eq!(
            import_logics["variables"]["input"]["logics"],
            sample_form_logics()
        );

        mock_server.abort();
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn import_of_export_without_logics_skips_logic_update(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (mock_url, mock_server, mock_state) = start_mock_heyform_server_with_state().await?;
        let (app, mut session) = setup_app_with_mock_heyform(&pool, &mock_url).await?;
        let (conversation_id, step) =
            create_heyform_step_with_conversation(&app, &mut session, &mock_url).await?;
        let (_, mut export) = export_step(&app, &mut session, &conversation_id, &step).await?;
        // Files exported before logics were supported have no `logics` key at all.
        export["preview_tool_config"]
            .as_object_mut()
            .expect("tool config is an object")
            .remove("logics");

        let (status, value) = import_step(
            &app,
            &mut session,
            &conversation_id,
            &step.workflow_id,
            &export.to_string(),
        )
        .await?;

        assert_eq!(status, StatusCode::CREATED, "{value}");
        assert!(requests_with_operation(&mock_state, "updateFormLogics").is_empty());

        mock_server.abort();
        Ok(())
    }
}
