pub mod config;

pub mod conversation_schedule;
pub mod error;
pub mod process_conversation_analysis;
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

use apalis::layers::tracing::TraceLayer;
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
use tower::layer::util::{Identity, Stack};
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
use crate::worker_service::process_conversation_analysis::{
    AnalyzeConversation, analyze_conversation,
};
use crate::worker_service::process_documents::{DocumentJob, process_document_handler};
use crate::worker_service::process_theme_extraction::{
    ThemeExtractionJob, theme_extraction_handler,
};
use crate::worker_service::process_video_call_transcriptions::{
    GenerateReport, TranscribeRecording, generate_sensemaking_report, regenerate_report,
    transcribe_recording,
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

    async fn push_analyze_conversation_job(
        &self,
        job: AnalyzeConversation,
    ) -> Result<(), ComhairleError>;

    async fn push_regenerate_report_job(&self, job: GenerateReport) -> Result<(), ComhairleError>;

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
    pub analyze_conversation: Arc<Mutex<RedisStorage<AnalyzeConversation>>>,
    pub regenerate_report: Arc<Mutex<RedisStorage<GenerateReport>>>,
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
    async fn push_analyze_conversation_job(
        &self,
        job: AnalyzeConversation,
    ) -> Result<(), ComhairleError> {
        let mut lock = self.analyze_conversation.lock().await;
        lock.push(job)
            .await
            .map_err(|_| ComhairleError::BackgroundJobFailedToQueue)?;

        Ok(())
    }

    #[instrument(err(Debug), skip(self))]
    async fn push_regenerate_report_job(&self, job: GenerateReport) -> Result<(), ComhairleError> {
        let mut lock = self.regenerate_report.lock().await;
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
    pub analyze_conversation: RedisStorage<AnalyzeConversation>,
    pub regenerate_report: RedisStorage<GenerateReport>,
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
        analyze_conversation: namespaced_storage(&redis_connection, "analyze_conversation"),
        regenerate_report: namespaced_storage(&redis_connection, "regenerate_report"),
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
        analyze_conversation: Arc::new(Mutex::new(storage.analyze_conversation.clone())),
        regenerate_report: Arc::new(Mutex::new(storage.regenerate_report.clone())),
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
    let storage = storage?;

    let transcription_worker_steps = StepBuilder::new()
        .step_fn(transcribe_recording)
        .step_fn(generate_sensemaking_report);

    let scheduled_emails_backend = CronStream::new(cron_schedule("0 */5 * * * *"))
        .pipe_to_storage(storage.scheduled_emails.clone());

    let wp_mod_notify_backend =
        CronStream::new_with_timezone(cron_schedule("0 0 12 * * *"), chrono_tz::Europe::London)
            .pipe_to_storage(storage.wiki_poll_moderation_notify.clone());

    let conversation_schedule_backend = CronStream::new(cron_schedule("0 */5 * * * *"))
        .pipe_to_storage(storage.conversation_schedule.clone());

    let monitor = Monitor::new()
        .register(
            base_worker("process_document_worker", state)
                .backend(storage.documents.clone())
                .build_fn(process_document_handler),
        )
        .register(
            base_worker("process_transcriptions_worker", state)
                .backend(storage.transcriptions.clone())
                .build_stepped(transcription_worker_steps),
        )
        .register(
            base_worker("scheduled_emails_worker", state)
                .backend(scheduled_emails_backend)
                .build_fn(retrieve_and_enqueue_scheduled_emails),
        )
        .register(
            base_worker("send_scheduled_email_worker", state)
                .backend(storage.send_scheduled_email.clone())
                .build_fn(send_scheduled_email),
        )
        .register(
            base_worker("wiki_poll_summary_worker", state)
                .backend(storage.wiki_poll_summary.clone())
                .build_fn(wiki_poll_summary_handler),
        )
        .register(
            base_worker("theme_extraction_worker", state)
                .backend(storage.theme_extraction.clone())
                .build_fn(theme_extraction_handler),
        )
        .register(
            base_worker("analyze_conversation_worker", state)
                .backend(storage.analyze_conversation.clone())
                .build_fn(analyze_conversation),
        )
        .register(
            base_worker("regenerate_report_worker", state)
                .backend(storage.regenerate_report.clone())
                .build_fn(regenerate_report),
        )
        .register(
            base_worker("wiki_poll_moderation_notify_worker", state)
                .backend(wp_mod_notify_backend)
                .build_fn(retrieve_and_enqueue_wiki_poll_moderation_notify_jobs),
        )
        .register(
            base_worker("send_wiki_poll_moderation_notify_worker", state)
                .backend(storage.send_wiki_poll_moderation_notify.clone())
                .build_fn(send_wiki_poll_moderation_notify_emails),
        )
        .register(
            base_worker("conversation_schedule_worker", state)
                .backend(conversation_schedule_backend)
                .build_fn(retrieve_and_enqueue_scheduled_conversations),
        )
        .register(
            base_worker("launch_conversation_worker", state)
                .concurrency(1)
                .backend(storage.launch_conversation.clone())
                .build_fn(launch_conversation),
        )
        .register(
            base_worker("close_conversation_worker", state)
                .concurrency(1)
                .backend(storage.close_conversation.clone())
                .build_fn(close_conversation),
        );

    Some(monitor.run())
}

/// The middleware every worker shares: app state, unit data and tracing.
type BaseWorkerLayers =
    Stack<TraceLayer, Stack<Data<()>, Stack<Data<Arc<ComhairleState>>, Identity>>>;

fn base_worker<Service>(
    name: &str,
    state: &Arc<ComhairleState>,
) -> WorkerBuilder<(), (), (), BaseWorkerLayers, Service> {
    WorkerBuilder::new(name)
        .data(state.clone())
        .data(())
        .enable_tracing()
}

#[allow(
    clippy::expect_used,
    reason = "callers pass literal cron expressions, so an invalid one is a bug that fails every startup"
)]
fn cron_schedule(schedule: &str) -> Schedule {
    Schedule::from_str(schedule).expect("Unable to create cron schedule for background worker")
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
            .expect_push_analyze_conversation_job()
            .returning(|_| Box::pin(async move { Ok(()) }));

        worker_service
            .expect_push_regenerate_report_job()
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
