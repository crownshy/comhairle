use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::translations::{
    LocalizeTranslations, ResolveWithTranslations, TextContentId, TranslationDto,
};
use crate::models::user_progress::ProgressStatus;
use crate::models::workflow_step::{
    ActivationRule, LocalizedWorkflowStep, LocalizedWorkflowStepWithProgress, WorkflowStep,
    WorkflowStepTranslations, WorkflowStepWithTranslations,
};
use crate::schema_helpers::{example_localized_text, example_uuid};
use crate::tools::polis::PolisToolConfig;
use crate::tools::{LocalizedToolConfig, ToolConfig, ToolConfigWithTranslations, ToolExIm};

/// Data transfer object (public API representation) for a WorkflowStep.
///
/// This DTO is returned by workflow step related endpoints and is safe to expose
/// to clients. It intentionally omits fields such as:
///
/// * `created_at`
/// * `updated_at`
///
/// It includes raw `uuid` values for translatable fields:
///
/// * `name`
/// * `description`
///
/// Serialized to JSON using camelCase field names for frontend (JavaScript) compatibility.
#[derive(Serialize, Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStepDto {
    #[schemars(example = "example_uuid")]
    pub id: Uuid,
    #[schemars(example = "example_uuid")]
    pub workflow_id: Uuid,
    #[schemars(example = "example_uuid")]
    pub name: TextContentId,
    pub step_order: i32,
    pub activation_rule: ActivationRule,
    #[schemars(example = "example_uuid")]
    pub description: TextContentId,
    pub is_offline: bool,
    pub required: bool,
    pub can_revisit: bool,
    pub tool_config: Option<ToolConfig>,
    pub preview_tool_config: ToolConfig,
    pub request_user_share_permission: bool,
    #[schemars(example = "example_uuid")]
    pub data_protocol: Option<TextContentId>,
}

/// Data transfer object (public API representation) for a LocalizedWorkflowStep.
///
/// This DTO is returned by workflow step related endpoints and is safe to expose
/// to clients. It intentionally omits fields such as:
///
/// * `created_at`
/// * `updated_at`
///
/// It includes localized `String` values for translatable fields:
///
/// * `name`
/// * `description`
///
/// Serialized to JSON using camelCase field names for frontend (JavaScript) compatibility.
#[derive(Serialize, Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LocalizedWorkflowStepDto {
    #[schemars(example = "example_uuid")]
    pub id: Uuid,
    #[schemars(example = "example_uuid")]
    pub workflow_id: Uuid,
    #[schemars(example = "example_localized_text")]
    pub name: String,
    pub step_order: i32,
    pub activation_rule: ActivationRule,
    #[schemars(example = "example_localized_text")]
    pub description: String,
    pub is_offline: bool,
    pub required: bool,
    pub can_revisit: bool,
    pub tool_config: Option<LocalizedToolConfig>,
    pub preview_tool_config: LocalizedToolConfig,
    pub request_user_share_permission: bool,
    pub data_protocol: Option<String>,
}

/// A workflow step as anyone may see it on a live conversation, before joining.
///
/// Built field by field from an allow-list, so a field added to the step or its tool config
/// stays private until someone adds it here. Tool details come only from the live
/// `tool_config`: the preview config names the draft poll, which must not leak before launch.
#[derive(Serialize, Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PublicWorkflowStepDto {
    #[schemars(example = "example_uuid")]
    pub id: Uuid,
    #[schemars(example = "example_uuid")]
    pub workflow_id: Uuid,
    #[schemars(example = "example_localized_text")]
    pub name: String,
    pub step_order: i32,
    #[schemars(example = "example_localized_text")]
    pub description: String,
    pub required: bool,
    /// The tool's `type` tag, e.g. `polis`.
    pub tool_type: String,
    /// Set for a launched Polis step. Polis serves the poll's statements anonymously, so
    /// these ids are not secret.
    pub polis: Option<PublicPolisStepDto>,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PublicPolisStepDto {
    pub poll_id: String,
    pub server_url: String,
    pub topic: Option<String>,
    pub description: Option<String>,
    pub is_active: Option<bool>,
}

impl From<&PolisToolConfig> for PublicPolisStepDto {
    fn from(config: &PolisToolConfig) -> Self {
        Self {
            poll_id: config.poll_id.clone(),
            server_url: config.server_url.clone(),
            topic: config.topic.clone(),
            description: config.description.clone(),
            is_active: config.is_active,
        }
    }
}

impl From<LocalizedWorkflowStep> for PublicWorkflowStepDto {
    fn from(step: LocalizedWorkflowStep) -> Self {
        let polis = match &step.tool_config {
            Some(ToolConfig::Polis(config)) => Some(config.into()),
            _ => None,
        };
        Self {
            id: step.id,
            workflow_id: step.workflow_id,
            name: step.name,
            step_order: step.step_order,
            description: step.description,
            required: step.required,
            tool_type: step.preview_tool_config.tool_type().to_string(),
            polis,
        }
    }
}

/// Data transfer object (public API representation) for a LocalizedWorkflowStepWithProgress.
/// It represents a `workflow_step` row with localized fields and additionally includes
/// the active user's progress status for the step for convenience on the frontend.
///
/// This DTO is returned by workflow step related endpoints and is safe to expose
/// to clients. It intentionally omits fields such as:
///
/// * `created_at`
/// * `updated_at`
///
/// It includes localized `String` values for translatable fields:
///
/// * `name`
/// * `description`
///
/// Serialized to JSON using camelCase field names for frontend (JavaScript) compatibility.
#[derive(Serialize, Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LocalizedWorkflowStepWithProgressDto {
    #[schemars(example = "example_uuid")]
    pub id: Uuid,
    #[schemars(example = "example_uuid")]
    pub workflow_id: Uuid,
    #[schemars(example = "example_localized_text")]
    pub name: String,
    pub step_order: i32,
    pub activation_rule: ActivationRule,
    #[schemars(example = "example_localized_text")]
    pub description: String,
    pub is_offline: bool,
    pub required: bool,
    pub can_revisit: bool,
    pub tool_config: Option<LocalizedToolConfig>,
    pub preview_tool_config: LocalizedToolConfig,
    pub progress_status: ProgressStatus,
    pub request_user_share_permission: bool,
    pub data_protocol: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStepWithTranslationsDto {
    #[schemars(example = "example_uuid")]
    pub id: Uuid,
    #[schemars(example = "example_uuid")]
    pub workflow_id: Uuid,
    #[schemars(example = "example_localized_text")]
    pub name: String,
    pub step_order: i32,
    pub activation_rule: ActivationRule,
    #[schemars(example = "example_localized_text")]
    pub description: String,
    pub is_offline: bool,
    pub required: bool,
    pub can_revisit: bool,
    pub request_user_share_permission: bool,
    pub data_protocol: Option<String>,
    pub translations: WorkflowStepTranslations,
    pub tool_config: Option<ToolConfigWithTranslations>,
    pub preview_tool_config: ToolConfigWithTranslations,
}

impl WorkflowStepWithTranslations {
    pub fn into_dto(
        self,
        tool_config_translations: &HashMap<TextContentId, TranslationDto>,
        locale: &str,
    ) -> WorkflowStepWithTranslationsDto {
        WorkflowStepWithTranslationsDto {
            id: self.id,
            workflow_id: self.workflow_id,
            name: self.name,
            step_order: self.step_order,
            activation_rule: self.activation_rule,
            description: self.description,
            is_offline: self.is_offline,
            required: self.required,
            can_revisit: self.can_revisit,
            request_user_share_permission: self.request_user_share_permission,
            data_protocol: self.data_protocol,
            translations: self.translations,
            tool_config: self
                .tool_config
                .map(|tc| tc.resolve_with_translations(tool_config_translations, locale)),
            preview_tool_config: self
                .preview_tool_config
                .resolve_with_translations(tool_config_translations, locale),
        }
    }
}

impl From<WorkflowStep> for WorkflowStepDto {
    fn from(w: WorkflowStep) -> Self {
        Self {
            id: w.id,
            workflow_id: w.workflow_id,
            name: w.name,
            step_order: w.step_order,
            activation_rule: w.activation_rule,
            description: w.description,
            is_offline: w.is_offline,
            required: w.required,
            can_revisit: w.can_revisit,
            tool_config: w.tool_config,
            preview_tool_config: w.preview_tool_config,
            request_user_share_permission: w.request_user_share_permission,
            data_protocol: w.data_protocol,
        }
    }
}

impl LocalizedWorkflowStep {
    pub fn into_dto(
        self,
        translations_map: &HashMap<TextContentId, String>,
    ) -> LocalizedWorkflowStepDto {
        LocalizedWorkflowStepDto {
            id: self.id,
            workflow_id: self.workflow_id,
            name: self.name,
            step_order: self.step_order,
            activation_rule: self.activation_rule,
            description: self.description,
            is_offline: self.is_offline,
            required: self.required,
            can_revisit: self.can_revisit,
            tool_config: self.tool_config.map(|tc| tc.localize(translations_map)),
            preview_tool_config: self.preview_tool_config.localize(translations_map),
            request_user_share_permission: self.request_user_share_permission,
            data_protocol: self.data_protocol,
        }
    }
}

impl LocalizedWorkflowStepWithProgress {
    pub fn into_dto(
        self,
        translations_map: &HashMap<TextContentId, String>,
    ) -> LocalizedWorkflowStepWithProgressDto {
        LocalizedWorkflowStepWithProgressDto {
            id: self.step.id,
            workflow_id: self.step.workflow_id,
            name: self.step.name,
            step_order: self.step.step_order,
            activation_rule: self.step.activation_rule,
            description: self.step.description,
            is_offline: self.step.is_offline,
            required: self.step.required,
            can_revisit: self.step.can_revisit,
            tool_config: self
                .step
                .tool_config
                .map(|tc| tc.localize(translations_map)),
            preview_tool_config: self.step.preview_tool_config.localize(translations_map),
            request_user_share_permission: self.step.request_user_share_permission,
            data_protocol: self.step.data_protocol,
            progress_status: self.status,
        }
    }
}

/// A portable copy of a WorkflowStep, used to export a step to JSON and import it
/// into another conversation.
///
/// IDs, credentials and anything recreated on import (such as `step_order`) are left
/// out. Translatable fields hold the text for `primary_locale` only. The format version
/// is checked before any tool resources are created during import.
#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct ExImWorkflowStep {
    pub format_version: u32,
    pub primary_locale: String,
    #[schemars(example = "example_localized_text")]
    pub name: String,
    pub activation_rule: ActivationRule,
    #[schemars(example = "example_localized_text")]
    pub description: String,
    pub is_offline: bool,
    pub required: bool,
    pub can_revisit: bool,
    pub preview_tool_config: ToolExIm,
    pub request_user_share_permission: bool,
    pub data_protocol: Option<String>,
}

impl ExImWorkflowStep {
    pub const CURRENT_FORMAT_VERSION: u32 = 1;

    pub fn parse(bytes: &[u8]) -> Result<Self, crate::error::ComhairleError> {
        let value: serde_json::Value = serde_json::from_slice(bytes)?;
        let format_version = value
            .get("format_version")
            .and_then(serde_json::Value::as_u64);

        if format_version != Some(Self::CURRENT_FORMAT_VERSION.into()) {
            return Err(crate::error::ComhairleError::BadRequest(format!(
                "Unsupported workflow step export format version: {}",
                format_version.map_or_else(
                    || "missing or invalid".to_string(),
                    |version| version.to_string()
                )
            )));
        }

        Ok(serde_json::from_value(value)?)
    }
}

#[cfg(test)]
mod export_tests {
    use super::ExImWorkflowStep;
    use crate::error::ComhairleError;

    #[test]
    fn workflow_step_export_rejects_missing_or_unsupported_format_version() {
        for export in [
            serde_json::json!({}),
            serde_json::json!({"format_version": 2}),
            serde_json::json!({"format_version": "1"}),
        ] {
            assert!(matches!(
                ExImWorkflowStep::parse(export.to_string().as_bytes()),
                Err(ComhairleError::BadRequest(_))
            ));
        }
    }

    #[test]
    fn workflow_step_export_accepts_current_format_version() {
        let export = serde_json::json!({
            "format_version": 1,
            "primary_locale": "en",
            "name": "Step",
            "activation_rule": "manual",
            "description": "",
            "is_offline": false,
            "required": true,
            "can_revisit": false,
            "preview_tool_config": {
                "type": "heyform",
                "fields": [],
                "logics": null
            },
            "request_user_share_permission": false,
            "data_protocol": null
        });

        assert!(ExImWorkflowStep::parse(export.to_string().as_bytes()).is_ok());
    }
}
