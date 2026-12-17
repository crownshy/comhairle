use std::sync::Arc;

use apalis::prelude::*;
use serde::{Deserialize, Serialize};
use tracing::info;
use uuid::Uuid;

use super::error::{RecordWorkerError, Result, WorkerServiceError};
use crate::ComhairleState;
use crate::models::job::{self, CreateJob};
use crate::models::scheduled_email::{self, EmailStatus, list_due_scheduled_emails};
use crate::worker_service::log_and_complete;

#[derive(Serialize, Deserialize, Debug)]
pub struct SendScheduledEmailJob {
    pub job_id: Uuid,
    pub scheduled_email_id: Uuid,
}

pub async fn send_scheduled_email(
    req: SendScheduledEmailJob,
    state: Data<Arc<ComhairleState>>,
) -> Result<()> {
    info!(
        scheduled_email_id = %req.scheduled_email_id,
        job_id = %req.job_id,
        "Sending scheduled email to recipient"
    );

    let Some(scheduled) = scheduled_email::claim_for_sending(&state.db, req.scheduled_email_id)
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?
    else {
        return log_and_complete(
            req.job_id,
            &state.db,
            &format!(
                "Scheduled email already claimed or no longer pending. scheduled_email: {}",
                req.scheduled_email_id
            ),
        )
        .await;
    };

    let outcome = match scheduled
        .email_config
        .template
        .mailer_send(&scheduled.user_email, &state)
        .await
    {
        Ok(status) => status,
        Err(e) => {
            // If email failed to send mark as failed and fail job.
            scheduled
                .set_status(&state.db, EmailStatus::Failed)
                .await
                .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;
            return Err(WorkerServiceError::MailerError(e.to_string()))
                .ok_or_record_failure(&req.job_id, &state.db)
                .await?;
        }
    };

    // Mark scheduled_email as sent / skipped depending on outcome of `mailer_send`.
    scheduled
        .set_status(&state.db, outcome)
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

    let complete_message = "Scheduled email processed";
    job::complete(&state.db, req.job_id, complete_message)
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

    info!(
        scheduled_email_id = %req.scheduled_email_id,
        job_id = %req.job_id,
        complete_message
    );

    Ok(())
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct ScheduledEmailsRequest;

pub async fn retrieve_and_enqueue_scheduled_emails(
    _req: ScheduledEmailsRequest,
    state: Data<Arc<ComhairleState>>,
) -> Result<()> {
    info!("Checking for upcoming scheduled_emails");

    let worker_service = state
        .required_worker_service()
        .map_err(|_| WorkerServiceError::NoWorkerServiceConfigured)?;

    let scheduled_emails = list_due_scheduled_emails(&state.db, chrono::Duration::minutes(5))
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

    if scheduled_emails.is_empty() {
        info!("Currently no upcoming scheduled emails. Exiting.");
        return Ok(());
    }

    for scheduled_email in scheduled_emails {
        let job = job::create(
            &state.db,
            CreateJob {
                ..Default::default()
            },
        )
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

        let run_on = scheduled_email.send_at.timestamp();
        worker_service
            .schedule_send_scheduled_email_job(
                SendScheduledEmailJob {
                    job_id: job.id,
                    scheduled_email_id: scheduled_email.id,
                },
                run_on,
            )
            .await
            .map_err(|_| WorkerServiceError::BackgroundJobFailedToQueue)?;
    }

    Ok(())
}
