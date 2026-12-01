use std::sync::Arc;

use apalis::prelude::*;
use serde::{Deserialize, Serialize};
use tracing::{info, instrument};
use uuid::Uuid;

use super::error::{RecordWorkerError, Result, WorkerServiceError};
use super::log_and_complete;
use crate::ComhairleState;
use crate::models::conversation::{self, Conversation, PartialConversation};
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

    for conversation in due_to_launch {
        let job = job::create(
            &state.db,
            CreateJob {
                ..Default::default()
            },
        )
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

        worker_service
            .push_launch_conversation_job(LaunchConversationJob {
                job_id: job.id,
                conversation,
            })
            .await
            .map_err(|_| WorkerServiceError::BackgroundJobFailedToQueue)?;
    }

    for conversation in due_to_close {
        let job = job::create(
            &state.db,
            CreateJob {
                ..Default::default()
            },
        )
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

        worker_service
            .push_close_conversation_job(CloseConversationJob {
                job_id: job.id,
                conversation,
            })
            .await
            .map_err(|_| WorkerServiceError::BackgroundJobFailedToQueue)?;
    }

    Ok(())
}

#[derive(Serialize, Deserialize, Debug)]
pub struct LaunchConversationJob {
    pub job_id: Uuid,
    pub conversation: Conversation,
}

#[instrument(
    err(Debug),
    skip_all,
    fields(job_id = %req.job_id, conversation_id = %req.conversation.id)
)]
pub async fn launch_conversation(
    req: LaunchConversationJob,
    state: Data<Arc<ComhairleState>>,
) -> Result<()> {
    info!(
        conversation_id = %req.conversation.id,
        job_id = %req.job_id,
        "Launching conversation"
    );

    if req.conversation.is_live {
        log_and_complete(
            req.job_id,
            &state.db,
            &format!("Conversation is already live: {}", req.conversation.id),
        )
        .await?;

        return Ok(());
    }

    conversation::launch(&state.db, req.conversation.id, &state)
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
    pub conversation: Conversation,
}

#[instrument(
    err(Debug),
    skip_all,
    fields(job_id = %req.job_id, conversation_id = %req.conversation.id)
)]
pub async fn close_conversation(
    req: CloseConversationJob,
    state: Data<Arc<ComhairleState>>,
) -> Result<()> {
    info!(
        conversation_id = %req.conversation.id,
        job_id = %req.job_id,
        "Closing conversation"
    );

    conversation::update(
        &state.db,
        &req.conversation.id,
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
