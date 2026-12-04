pub mod config;

pub mod conversation_schedule;
pub mod error;
pub mod process_documents;
pub mod process_theme_extraction;
pub mod process_video_call_transcriptions;
pub mod process_wiki_poll_summary;
pub mod scheduled_emails;
pub mod wiki_poll_moderation_notify;

use std::future::Future;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use apalis::prelude::*;
use apalis_cron::{CronStream, Schedule};
use apalis_redis::{ConnectionManager, RedisStorage};
use async_trait::async_trait;
use error::{Result as WorkerResult, WorkerServiceError};
#[cfg(test)]
use mockall::{automock, predicate::*};
use sensemakar_jobs::WikiPollSummaryJob;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::PgPool;
use tokio::sync::Mutex;
use tokio::time::timeout;
use tracing::{info, instrument};
use uuid::Uuid;

use crate::ComhairleState;
use crate::config::WorkerConfig;
use crate::error::ComhairleError;
use crate::models::job;
use crate::worker_service::conversation_schedule::{
    CloseConversationJob, ConversationScheduleRequest, LaunchConversationJob, close_conversation,
    launch_conversation, retrieve_and_enqueue_scheduled_conversations,
};
use crate::worker_service::process_documents::{DocumentJob, process_document_handler};
use crate::worker_service::process_theme_extraction::{
    ThemeExtractionJob, theme_extraction_handler,
};
use crate::worker_service::process_video_call_transcriptions::{
    TranscribeRecording, generate_sensemaking_report, transcribe_recording,
};
use crate::worker_service::process_wiki_poll_summary::wiki_poll_summary_handler;
use crate::worker_service::scheduled_emails::{
    ScheduledEmailsRequest, SendScheduledEmailJob, retrieve_and_enqueue_scheduled_emails,
    send_scheduled_email,
};
use crate::worker_service::wiki_poll_moderation_notify::{
    SendWikiPollModerationNotifyJob, WikiPollModerationNotifyRequest,
    retrieve_and_enqueue_wiki_poll_moderation_notify_jobs, send_wiki_poll_moderation_notify_emails,
};

/// How often job queues move due scheduled jobs into the active queue. The
/// apalis default is 30 seconds, which can run jobs up 30 seconds late.
const SCHEDULED_JOB_POLL_INTERVAL: Duration = Duration::from_secs(5);

#[async_trait]
#[cfg_attr(test, automock)]
pub trait WorkerService: Send + Sync {
    async fn push_document_job(&self, job: DocumentJob) -> Result<(), ComhairleError>;

    async fn push_transcription_job(&self, job: TranscribeRecording) -> Result<(), ComhairleError>;

    async fn push_send_scheduled_email_job(
        &self,
        job: SendScheduledEmailJob,
    ) -> Result<(), ComhairleError>;

    async fn push_wiki_poll_summary_job(
        &self,
        job: WikiPollSummaryJob,
    ) -> Result<(), ComhairleError>;

    async fn push_theme_extraction_job(
        &self,
        job: ThemeExtractionJob,
    ) -> Result<(), ComhairleError>;

    async fn push_send_wiki_poll_moderation_notify_job(
        &self,
        job: SendWikiPollModerationNotifyJob,
    ) -> Result<(), ComhairleError>;

    async fn schedule_launch_conversation_job(
        &self,
        job: LaunchConversationJob,
        on: i64,
    ) -> Result<(), ComhairleError>;

    async fn schedule_close_conversation_job(
        &self,
        job: CloseConversationJob,
        on: i64,
    ) -> Result<(), ComhairleError>;
}

#[derive(Clone, Debug)]
pub struct ComhairleWorkerService {
    pub process_documents: Arc<Mutex<RedisStorage<DocumentJob>>>,
    pub process_transcriptions: Arc<Mutex<RedisStorage<StepRequest<Vec<u8>>>>>,
    pub send_scheduled_email: Arc<Mutex<RedisStorage<SendScheduledEmailJob>>>,
    pub wiki_poll_summary: Arc<Mutex<RedisStorage<WikiPollSummaryJob>>>,
    pub theme_extraction: Arc<Mutex<RedisStorage<ThemeExtractionJob>>>,
    pub send_wiki_poll_moderation_notify: Arc<Mutex<RedisStorage<SendWikiPollModerationNotifyJob>>>,
    pub launch_conversation: Arc<Mutex<RedisStorage<LaunchConversationJob>>>,
    pub close_conversation: Arc<Mutex<RedisStorage<CloseConversationJob>>>,
}

#[async_trait]
impl WorkerService for ComhairleWorkerService {
    #[instrument(err(Debug), skip(self))]
    async fn push_document_job(&self, job: DocumentJob) -> Result<(), ComhairleError> {
        let mut lock = self.process_documents.lock().await;
        lock.push(job)
            .await
            .map_err(|_| ComhairleError::BackgroundJobFailedToQueue)?;

        Ok(())
    }

    #[instrument(err(Debug), skip(self))]
    async fn push_transcription_job(&self, job: TranscribeRecording) -> Result<(), ComhairleError> {
        let mut lock = self.process_transcriptions.lock().await;
        lock.start_stepped(job)
            .await
            .map_err(|_| ComhairleError::BackgroundJobFailedToQueue)?;

        Ok(())
    }

    #[instrument(err(Debug), skip(self))]
    async fn push_send_scheduled_email_job(
        &self,
        job: SendScheduledEmailJob,
    ) -> Result<(), ComhairleError> {
        let mut lock = self.send_scheduled_email.lock().await;
        lock.push(job)
            .await
            .map_err(|_| ComhairleError::BackgroundJobFailedToQueue)?;

        Ok(())
    }

    #[instrument(err(Debug), skip(self))]
    async fn push_wiki_poll_summary_job(
        &self,
        job: WikiPollSummaryJob,
    ) -> Result<(), ComhairleError> {
        let mut lock = self.wiki_poll_summary.lock().await;
        lock.push(job)
            .await
            .map_err(|_| ComhairleError::BackgroundJobFailedToQueue)?;

        Ok(())
    }

    #[instrument(err(Debug), skip(self))]
    async fn push_theme_extraction_job(
        &self,
        job: ThemeExtractionJob,
    ) -> Result<(), ComhairleError> {
        let mut lock = self.theme_extraction.lock().await;
        lock.push(job)
            .await
            .map_err(|_| ComhairleError::BackgroundJobFailedToQueue)?;

        Ok(())
    }

    #[instrument(err(Debug), skip(self))]
    async fn push_send_wiki_poll_moderation_notify_job(
        &self,
        job: SendWikiPollModerationNotifyJob,
    ) -> Result<(), ComhairleError> {
        let mut lock = self.send_wiki_poll_moderation_notify.lock().await;
        lock.push(job)
            .await
            .map_err(|_| ComhairleError::BackgroundJobFailedToQueue)?;

        Ok(())
    }

    #[instrument(err(Debug), skip(self))]
    async fn schedule_launch_conversation_job(
        &self,
        job: LaunchConversationJob,
        on: i64,
    ) -> Result<(), ComhairleError> {
        let mut lock = self.launch_conversation.lock().await;
        lock.schedule(job, on)
            .await
            .map_err(|_| ComhairleError::BackgroundJobFailedToQueue)?;

        Ok(())
    }

    #[instrument(err(Debug), skip(self))]
    async fn schedule_close_conversation_job(
        &self,
        job: CloseConversationJob,
        on: i64,
    ) -> Result<(), ComhairleError> {
        let mut lock = self.close_conversation.lock().await;
        lock.schedule(job, on)
            .await
            .map_err(|_| ComhairleError::BackgroundJobFailedToQueue)?;

        Ok(())
    }
}

pub struct WorkerStorage {
    pub documents: RedisStorage<DocumentJob>,
    pub transcriptions: RedisStorage<StepRequest<Vec<u8>>>,
    pub scheduled_emails: RedisStorage<ScheduledEmailsRequest>,
    pub send_scheduled_email: RedisStorage<SendScheduledEmailJob>,
    pub wiki_poll_summary: RedisStorage<WikiPollSummaryJob>,
    pub theme_extraction: RedisStorage<ThemeExtractionJob>,
    pub wiki_poll_moderation_notify: RedisStorage<WikiPollModerationNotifyRequest>,
    pub send_wiki_poll_moderation_notify: RedisStorage<SendWikiPollModerationNotifyJob>,
    pub conversation_schedule: RedisStorage<ConversationScheduleRequest>,
    pub launch_conversation: RedisStorage<LaunchConversationJob>,
    pub close_conversation: RedisStorage<CloseConversationJob>,
}

/// Connects to Redis and creates a storage for each background job queue.
///
/// Returns the [`WorkerService`] the API uses to push jobs, and the [`WorkerStorage`] that
/// [`init_monitor`] needs to start the workers. Both hold clones of the same storages, so a
/// job pushed through the service is picked up by its worker.
///
/// Fails if Redis can't be reached within 10 seconds.
pub async fn init_worker_service(
    config: &WorkerConfig,
) -> Result<(Arc<dyn WorkerService>, WorkerStorage), ComhairleError> {
    // Manually handle connection timeout as apalis default too long
    let redis_connection = timeout(
        Duration::from_secs(10),
        apalis_redis::connect(config.redis_url.clone()),
    )
    .await
    .map_err(|_| ComhairleError::RedisError("Timed out conncecting to Redis after 10s".into()))?
    .map_err(|e| ComhairleError::RedisError(e.to_string()))?;

    let storage = WorkerStorage {
        documents: namespaced_storage(&redis_connection, "documents"),
        transcriptions: namespaced_storage(&redis_connection, "transcriptions"),
        scheduled_emails: namespaced_storage(&redis_connection, "scheduled_emails"),
        send_scheduled_email: namespaced_storage(&redis_connection, "send_scheduled_email"),
        wiki_poll_summary: namespaced_storage(&redis_connection, "wiki_poll_summary"),
        theme_extraction: namespaced_storage(&redis_connection, "theme_extraction"),
        wiki_poll_moderation_notify: namespaced_storage(
            &redis_connection,
            "wiki_poll_moderation_notify",
        ),
        send_wiki_poll_moderation_notify: namespaced_storage(
            &redis_connection,
            "send_wiki_poll_moderation_notify",
        ),
        conversation_schedule: namespaced_storage(&redis_connection, "conversation_schedule"),
        launch_conversation: RedisStorage::new_with_config(
            redis_connection.clone(),
            namespaced_config("launch_conversation")
                .set_enqueue_scheduled(SCHEDULED_JOB_POLL_INTERVAL),
        ),
        close_conversation: RedisStorage::new_with_config(
            redis_connection.clone(),
            namespaced_config("close_conversation")
                .set_enqueue_scheduled(SCHEDULED_JOB_POLL_INTERVAL),
        ),
    };

    let worker_service = Arc::new(ComhairleWorkerService {
        process_documents: Arc::new(Mutex::new(storage.documents.clone())),
        process_transcriptions: Arc::new(Mutex::new(storage.transcriptions.clone())),
        send_scheduled_email: Arc::new(Mutex::new(storage.send_scheduled_email.clone())),
        wiki_poll_summary: Arc::new(Mutex::new(storage.wiki_poll_summary.clone())),
        theme_extraction: Arc::new(Mutex::new(storage.theme_extraction.clone())),
        send_wiki_poll_moderation_notify: Arc::new(Mutex::new(
            storage.send_wiki_poll_moderation_notify.clone(),
        )),
        launch_conversation: Arc::new(Mutex::new(storage.launch_conversation.clone())),
        close_conversation: Arc::new(Mutex::new(storage.close_conversation.clone())),
    });

    Ok((worker_service, storage))
}

/// The default apalis Redis config, namespaced as `worker_service_{name}`.
///
/// The namespace is the queue's Redis key prefix.
fn namespaced_config(name: &str) -> apalis_redis::Config {
    apalis_redis::Config::default().set_namespace(&format!("worker_service_{name}"))
}

/// A Redis storage for job type `T` with the default config from [`namespaced_config`].
/// For a queue that needs other settings, pass a modified [`namespaced_config`] to
/// [`RedisStorage::new_with_config`] instead.
fn namespaced_storage<T: Serialize + DeserializeOwned>(
    conn: &ConnectionManager,
    name: &str,
) -> RedisStorage<T> {
    RedisStorage::new_with_config(conn.clone(), namespaced_config(name))
}

/// Builds a worker for each job queue and returns a future that runs them all, to be awaited
/// alongside the HTTP server.
///
/// Returns `None` when `storage` is `None`, meaning no worker service is configured, so the
/// API can run without background jobs. The cron workers (scheduled emails, wiki poll
/// moderation notifications and the conversation schedule) are fed by their cron schedules
/// rather than by pushes through [`WorkerService`].
pub fn init_monitor(
    storage: Option<WorkerStorage>,
    state: &Arc<ComhairleState>,
) -> Option<impl Future<Output = std::io::Result<()>>> {
    if let Some(storage) = storage {
        let mut monitor = Monitor::new();

        let process_documents_worker = WorkerBuilder::new("process_document_worker")
            .data(state.clone())
            .data(())
            .enable_tracing()
            .backend(storage.documents.clone())
            .build_fn(process_document_handler);

        let transcription_worker_steps = StepBuilder::new()
            .step_fn(transcribe_recording)
            .step_fn(generate_sensemaking_report);

        let process_transcriptions_worker = WorkerBuilder::new("process_transcriptions_worker")
            .data(state.clone())
            .data(())
            .enable_tracing()
            .backend(storage.transcriptions.clone())
            .build_stepped(transcription_worker_steps);

        #[allow(
            clippy::expect_used,
            reason = "hardcoded cron expression, validated on every startup"
        )]
        let scheduled_emails_schedule = Schedule::from_str("0 */5 * * * *")
            .expect("Unable to create cron schedule for background worker");
        let scheduled_emails_cron_stream = CronStream::new(scheduled_emails_schedule);
        let scheduled_emails_backend =
            scheduled_emails_cron_stream.pipe_to_storage(storage.scheduled_emails.clone());

        let scheduled_emails_worker = WorkerBuilder::new("scheduled_emails_worker")
            .data(state.clone())
            .data(())
            .enable_tracing()
            .backend(scheduled_emails_backend)
            .build_fn(retrieve_and_enqueue_scheduled_emails);

        let send_scheduled_email_worker = WorkerBuilder::new("send_scheduled_email_worker")
            .data(state.clone())
            .data(())
            .enable_tracing()
            .backend(storage.send_scheduled_email.clone())
            .build_fn(send_scheduled_email);

        let wiki_poll_summary_worker = WorkerBuilder::new("wiki_poll_summary_worker")
            .data(state.clone())
            .data(())
            .enable_tracing()
            .backend(storage.wiki_poll_summary.clone())
            .build_fn(wiki_poll_summary_handler);

        let theme_extraction_worker = WorkerBuilder::new("theme_extraction_worker")
            .data(state.clone())
            .data(())
            .enable_tracing()
            .backend(storage.theme_extraction.clone())
            .build_fn(theme_extraction_handler);

        #[allow(
            clippy::expect_used,
            reason = "hardcoded cron expression, validated on every startup"
        )]
        let wp_mod_notify_schedule = Schedule::from_str("0 0 12 * * *")
            .expect("Unable to create cron schedule for background worker");
        let wp_mod_notify_cron_stream =
            CronStream::new_with_timezone(wp_mod_notify_schedule, chrono_tz::Europe::London);
        let wp_mod_notify_backend =
            wp_mod_notify_cron_stream.pipe_to_storage(storage.wiki_poll_moderation_notify.clone());

        let wiki_poll_moderation_notify_worker =
            WorkerBuilder::new("wiki_poll_moderation_notify_worker")
                .data(state.clone())
                .data(())
                .enable_tracing()
                .backend(wp_mod_notify_backend)
                .build_fn(retrieve_and_enqueue_wiki_poll_moderation_notify_jobs);

        let send_wiki_poll_moderation_notify_worker =
            WorkerBuilder::new("send_wiki_poll_moderation_notify_worker")
                .data(state.clone())
                .data(())
                .enable_tracing()
                .backend(storage.send_wiki_poll_moderation_notify.clone())
                .build_fn(send_wiki_poll_moderation_notify_emails);

        #[allow(
            clippy::expect_used,
            reason = "hardcoded cron expression, validated on every startup"
        )]
        let conversation_schedule_schedule = Schedule::from_str("0 */5 * * * *")
            .expect("Unable to create cron schedule for background worker");
        let conversation_schedule_cron_stream = CronStream::new(conversation_schedule_schedule);
        let conversation_schedule_backend = conversation_schedule_cron_stream
            .pipe_to_storage(storage.conversation_schedule.clone());

        let conversation_schedule_worker = WorkerBuilder::new("conversation_schedule_worker")
            .data(state.clone())
            .data(())
            .enable_tracing()
            .backend(conversation_schedule_backend)
            .build_fn(retrieve_and_enqueue_scheduled_conversations);

        let launch_conversation_worker = WorkerBuilder::new("launch_conversation_worker")
            .concurrency(1)
            .data(state.clone())
            .data(())
            .enable_tracing()
            .backend(storage.launch_conversation.clone())
            .build_fn(launch_conversation);

        let close_conversation_worker = WorkerBuilder::new("close_conversation_worker")
            .data(state.clone())
            .data(())
            .enable_tracing()
            .backend(storage.close_conversation.clone())
            .build_fn(close_conversation);

        monitor = monitor
            .register(process_documents_worker)
            .register(process_transcriptions_worker)
            .register(scheduled_emails_worker)
            .register(send_scheduled_email_worker)
            .register(wiki_poll_summary_worker)
            .register(theme_extraction_worker)
            .register(wiki_poll_moderation_notify_worker)
            .register(send_wiki_poll_moderation_notify_worker)
            .register(conversation_schedule_worker)
            .register(launch_conversation_worker)
            .register(close_conversation_worker);

        Some(monitor.run())
    } else {
        None
    }
}

#[cfg(test)]
impl MockWorkerService {
    pub fn base() -> MockWorkerService {
        let mut worker_service = MockWorkerService::new();

        worker_service
            .expect_push_document_job()
            .returning(|_| Box::pin(async move { Ok(()) }));

        worker_service
            .expect_push_transcription_job()
            .returning(|_| Box::pin(async move { Ok(()) }));

        worker_service
            .expect_push_send_scheduled_email_job()
            .returning(|_| Box::pin(async move { Ok(()) }));

        worker_service
            .expect_push_wiki_poll_summary_job()
            .returning(|_| Box::pin(async move { Ok(()) }));

        worker_service
            .expect_push_theme_extraction_job()
            .returning(|_| Box::pin(async move { Ok(()) }));

        worker_service
            .expect_push_send_wiki_poll_moderation_notify_job()
            .returning(|_| Box::pin(async move { Ok(()) }));

        worker_service
    }
}

/// Logs `message` and marks the job complete. For jobs that finish early without doing
/// their work, for example a launch job for a conversation that is already live.
pub async fn log_and_complete(job_id: Uuid, db: &PgPool, message: &str) -> WorkerResult<()> {
    info!(job_id = %job_id, message);

    job::complete(db, job_id, message)
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

    Ok(())
}
