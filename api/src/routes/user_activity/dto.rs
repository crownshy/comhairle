use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::pagination::PaginatedResults;
use crate::models::user_activity::{EndReason, UserActivity};

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UserActivityDto {
    pub id: Uuid,
    pub user_id: Uuid,
    pub workflow_step_id: Uuid,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub end_reason: Option<EndReason>,
    pub active_seconds: i32,
    pub activity_changed_at: DateTime<Utc>,
    pub is_active: bool,
    pub sessions: i32,
}

impl From<UserActivity> for UserActivityDto {
    fn from(value: UserActivity) -> Self {
        UserActivityDto {
            id: value.id,
            user_id: value.user_id,
            workflow_step_id: value.workflow_step_id,
            started_at: value.started_at,
            ended_at: value.ended_at,
            end_reason: value.end_reason,
            active_seconds: value.active_seconds,
            activity_changed_at: value.activity_changed_at,
            is_active: value.is_active,
            sessions: value.sessions,
        }
    }
}

impl From<PaginatedResults<UserActivity>> for PaginatedResults<UserActivityDto> {
    fn from(value: PaginatedResults<UserActivity>) -> Self {
        Self {
            total: value.total,
            records: value.records.into_iter().map(Into::into).collect(),
        }
    }
}
