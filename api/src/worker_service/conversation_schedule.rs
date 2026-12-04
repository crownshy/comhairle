use std::sync::Arc;

use apalis::prelude::*;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tracing::{info, instrument};
use uuid::Uuid;

use super::error::{RecordWorkerError, Result, WorkerServiceError};
use super::log_and_complete;
use crate::ComhairleState;
use crate::models::conversation::{self, PartialConversation};
use crate::models::job::{self, CreateJob};

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct ConversationScheduleRequest;

pub async fn retrieve_and_enqueue_scheduled_conversations(
    _req: ConversationScheduleRequest,
    state: Data<Arc<ComhairleState>>,
) -> Result<()> {
    info!("Checking for scheduled conversations");

    let worker_service = state
        .required_worker_service()
        .map_err(|_| WorkerServiceError::NoWorkerServiceConfigured)?;

    let look_ahead = chrono::Duration::minutes(5);

    let due_to_launch = conversation::list_due_to_launch(&state.db, look_ahead)
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;
    let due_to_close = conversation::list_due_to_close(&state.db, look_ahead)
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

    if due_to_launch.is_empty() && due_to_close.is_empty() {
        info!("Currently no scheduled conversations. Exiting.");
        return Ok(());
    }

    for conversation in due_to_launch {
        if let Some(launch_date) = conversation.launch_date {
            let job = job::create(
                &state.db,
                CreateJob {
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

            let launch_job = LaunchConversationJob {
                job_id: job.id,
                conversation_id: conversation.id,
            };

            // Jobs scheduled at past timestamp (overdue conversations) will still run
            let run_on = launch_date.timestamp();
            worker_service
                .schedule_launch_conversation_job(launch_job, run_on)
                .await
                .map_err(|_| WorkerServiceError::BackgroundJobFailedToQueue)?;
        }
    }

    for conversation in due_to_close {
        if let Some(close_date) = conversation.close_date {
            let job = job::create(
                &state.db,
                CreateJob {
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

            let close_job = CloseConversationJob {
                job_id: job.id,
                conversation_id: conversation.id,
            };

            // Jobs scheduled at past timestamp (overdue conversations) will still run
            let run_on = close_date.timestamp();
            worker_service
                .schedule_close_conversation_job(close_job, run_on)
                .await
                .map_err(|_| WorkerServiceError::BackgroundJobFailedToQueue)?;
        }
    }

    Ok(())
}

#[derive(Serialize, Deserialize, Debug)]
pub struct LaunchConversationJob {
    pub job_id: Uuid,
    pub conversation_id: Uuid,
}

#[instrument(
    err(Debug),
    skip_all,
    fields(job_id = %req.job_id, conversation_id = %req.conversation_id)
)]
pub async fn launch_conversation(
    req: LaunchConversationJob,
    state: Data<Arc<ComhairleState>>,
) -> Result<()> {
    info!(
        conversation_id = %req.conversation_id,
        job_id = %req.job_id,
        "Launching conversation"
    );

    let conversation = conversation::get_by_id(&state.db, &req.conversation_id)
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    // Account for removed or updated launch_date from when job was scheduled
    let is_due = !conversation.is_live
        && !conversation.is_complete
        && conversation
            .launch_date
            .is_some_and(|date| date <= Utc::now());

    if !is_due {
        log_and_complete(
            req.job_id,
            &state.db,
            &format!("Conversation no longer due to launch: {}", conversation.id),
        )
        .await?;

        return Ok(());
    }

    conversation::launch(&state.db, conversation.id, &state)
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    job::complete(
        &state.db,
        req.job_id,
        "Launch conversation job completed successfully",
    )
    .await
    .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

    Ok(())
}

#[derive(Serialize, Deserialize, Debug)]
pub struct CloseConversationJob {
    pub job_id: Uuid,
    pub conversation_id: Uuid,
}

#[instrument(
    err(Debug),
    skip_all,
    fields(job_id = %req.job_id, conversation_id = %req.conversation_id)
)]
pub async fn close_conversation(
    req: CloseConversationJob,
    state: Data<Arc<ComhairleState>>,
) -> Result<()> {
    info!(
        conversation_id = %req.conversation_id,
        job_id = %req.job_id,
        "Closing conversation"
    );

    conversation::update(
        &state.db,
        &req.conversation_id,
        &PartialConversation {
            is_complete: Some(true),
            ..Default::default()
        },
    )
    .await
    .map_err(|e| WorkerServiceError::DbError(e.to_string()))
    .ok_or_record_failure(&req.job_id, &state.db)
    .await?;

    job::complete(
        &state.db,
        req.job_id,
        "Close conversation job completed successfully",
    )
    .await
    .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

    Ok(())
}
