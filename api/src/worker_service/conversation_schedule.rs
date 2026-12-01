use std::sync::Arc;

use apalis::prelude::*;
use serde::{Deserialize, Serialize};
use tracing::info;

use super::error::{Result, WorkerServiceError};
use crate::ComhairleState;
use crate::models::conversation;

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct ConversationScheduleRequest;

pub async fn retrieve_and_enqueue_scheduled_conversations(
    _req: ConversationScheduleRequest,
    state: Data<Arc<ComhairleState>>,
) -> Result<()> {
    info!("Checking for scheduled conversations");

    let _worker_service = state
        .required_worker_service()
        .map_err(|_| WorkerServiceError::NoWorkerServiceConfigured)?;

    let due_to_launch = conversation::list_due_to_launch(&state.db)
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;
    let due_to_close = conversation::list_due_to_close(&state.db)
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

    if due_to_launch.is_empty() && due_to_close.is_empty() {
        info!("Currently no scheduled conversations. Exiting.");
        return Ok(());
    }

    Ok(())
}
