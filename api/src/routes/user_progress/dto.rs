use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::Serialize;
use uuid::Uuid;

use crate::models::pagination::PaginatedResults;
use crate::models::user_progress::{ProgressStatus, UserProgress};

/// Data transfer object (public API representation) for UserProgress
///
/// This DTO is returned by user progress related endpoints and is safe to expose
/// to clients. It intentionally omits fields such as:
///
/// * `updated_at`
///
/// Serialized to JSON using camelCase field names for frontend (JavaScript) compatibility.
#[derive(Serialize, Debug, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserProgressDto {
    pub id: Uuid,
    pub user_id: Uuid,
    pub workflow_step_id: Uuid,
    pub status: ProgressStatus,
    pub permission_to_share_with_organizers: bool,
    pub created_at: DateTime<Utc>,
}

impl From<UserProgress> for UserProgressDto {
    fn from(p: UserProgress) -> Self {
        Self {
            id: p.id,
            user_id: p.user_id,
            workflow_step_id: p.workflow_step_id,
            status: p.status,
            permission_to_share_with_organizers: p.permission_to_share_with_organizers,
            created_at: p.created_at,
        }
    }
}

impl From<PaginatedResults<UserProgress>> for PaginatedResults<UserProgressDto> {
    fn from(value: PaginatedResults<UserProgress>) -> Self {
        Self {
            total: value.total,
            records: value.records.into_iter().map(Into::into).collect(),
        }
    }
}
