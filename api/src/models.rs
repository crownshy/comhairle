use sqlx::error::ErrorKind;

use crate::error::ComhairleError;

pub mod api_key;
pub mod audio_recording;
pub mod bot_service_user_session;
pub mod breakout_plan;
pub mod chat_instructions;
pub mod conversation;
pub mod conversation_email_notification_recipients;
pub mod conversation_preview_password;
pub mod demographics;
pub mod email_template_config;
pub mod event;
pub mod event_attendance;
pub mod feedback;
pub mod invite_response;
pub mod invites;
pub mod job;
pub mod media;
pub mod moderation_policy;
pub mod notification;
pub mod notification_delivery;
pub mod organization;
pub mod organization_invitation;
pub mod otp;
pub mod pagination;
pub mod pending_role_assignment;
pub mod permissions;
pub mod polis_moderation_event;
pub mod polis_statement_aux;
pub mod polis_statement_translation;
pub mod proposal;
pub mod proposal_response;
pub mod proposal_section;
pub mod recruitment_target;
pub mod refresh_token;
pub mod region;
pub mod region_area;
pub mod report;
pub mod report_impact;
pub mod resource;
pub mod scheduled_email;
pub mod statement;
pub mod statement_theme;
pub mod theme;
pub mod thinking_space_answer;
pub mod thinking_space_follow_up_question;
pub mod thinking_space_summary;
pub mod translations;
pub mod user_activity;
pub mod user_conversation_preferences;
pub mod user_group;
pub mod user_participation;
pub mod user_profile;
pub mod user_progress;
pub mod users;
pub mod wikipoll_conversation_summary;
pub mod workflow;
pub mod workflow_step;

#[cfg(test)]
pub mod model_test_helpers;

use serde::{Deserialize, Deserializer};

/// Deserializes an `Option<Option<T>>` field so a missing key and an explicit `null` differ:
/// a missing key gives `None`, `null` gives `Some(None)`, and a value gives `Some(Some(v))`.
/// Plain serde reads `null` as the outer `None`, so an update could never clear a column.
///
/// Use as `#[serde(default, deserialize_with = "crate::models::nullable")]`; `default` covers
/// the missing key.
///
/// With `partially`, put it on the base model's `Option<T>` field without `transparent`.
/// The attribute is copied to the base model too, where `null` fails to deserialize, so that
/// model should not derive `Deserialize`. See ADR-0074.
pub fn nullable<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// Extension trait for converting `sqlx` query results into domain-level
/// [`ComhairleError`]s.
///
/// This centralizes the mapping from low-level database errors to the
/// HTTP-facing error variants used throughout the API, so call sites don't
/// need to pattern-match on `sqlx::Error` themselves.
pub trait SqlxResultExt<T> {
    /// Resolves a `sqlx` query result into a [`ComhairleError`], classifying
    /// the underlying database error where possible.
    ///
    /// - `sqlx::Error::RowNotFound` is mapped to
    ///   [`ComhairleError::ResourceNotFound`] (HTTP 404), using `resource` as a
    ///   human-readable description of what was being looked up (e.g.
    ///   `"User"`, `"Workflow Step"`).
    /// - Foreign key and unique constraint violations are mapped to
    ///   [`ComhairleError::Conflict`] (HTTP 409), since the request is
    ///   well-formed but conflicts with the current state of the database
    ///   (e.g. referencing a row that doesn't exist, or duplicating a
    ///   unique value). The message names the violated constraint.
    /// - All other database errors fall through to
    ///   [`ComhairleError::DatabaseError`], preserving the original
    ///   `sqlx::Error` for logging/debugging.
    ///
    /// # Arguments
    ///
    /// * `resource` - A short, human-readable name for the resource being
    ///   queried. Used in the `ResourceNotFound` and `Conflict` error
    ///   messages.
    ///
    /// # Examples
    ///
    /// ```rust,ignore
    /// let user = sqlx::query_as_with(&sql, values)
    ///     .fetch_one(&pool)
    ///     .await
    ///     .resolve_db_err("User")?;
    /// ```
    fn resolve_db_err(self, resource: &str) -> Result<T, ComhairleError>;
}

impl<T> SqlxResultExt<T> for Result<T, sqlx::Error> {
    fn resolve_db_err(self, resource: &str) -> Result<T, ComhairleError> {
        self.map_err(|e| match e {
            sqlx::Error::RowNotFound => ComhairleError::ResourceNotFound(resource.into()),
            sqlx::Error::Database(ref db_err) => match db_err.kind() {
                ErrorKind::ForeignKeyViolation => ComhairleError::Conflict(
                    constraint_violation_message(db_err.as_ref(), resource, foreign_key_operation),
                ),
                ErrorKind::UniqueViolation => ComhairleError::Conflict(
                    constraint_violation_message(db_err.as_ref(), resource, |_| "insert or update"),
                ),
                _ => ComhairleError::DatabaseError(e),
            },
            _ => ComhairleError::DatabaseError(e),
        })
    }
}

/// Postgres reports foreign key violations as either "insert or update on table ..."
/// (a referencing row was written) or "update or delete on table ..." (a referenced
/// row was removed), so the wording is taken from the database message.
fn foreign_key_operation(message: &str) -> &'static str {
    if message.starts_with("insert or update") {
        "insert or update"
    } else {
        "update or delete"
    }
}

fn constraint_violation_message(
    db_err: &dyn sqlx::error::DatabaseError,
    resource: &str,
    operation: impl FnOnce(&str) -> &'static str,
) -> String {
    match db_err.constraint() {
        Some(constraint) => format!(
            "Constraint `{constraint}`, on resource `{resource}`, violated by proposed {}",
            operation(db_err.message())
        ),
        None => format!("{resource} conflicts with an existing record"),
    }
}
