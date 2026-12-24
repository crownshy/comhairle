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
use apalis_core::backend::BackendConfig;
use apalis_cron::{CronScheduler, Tick};
use apalis_redis::{ConnectionManager, RedisStorage};
use apalis_workflow::{SteppedFlow, WorkflowSink};
use async_trait::async_trait;
use chrono_tz::Tz;
use cron::Schedule;
use error::{Result as WorkerResult, WorkerServiceError};
#[cfg(test)]
use mockall::{automock, predicate::*};
use sensemakar_jobs::WikiPollSummaryJob;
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
    CloseConversationJob, LaunchConversationJob, close_conversation, launch_conversation,
    retrieve_and_enqueue_scheduled_conversations,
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
    SendScheduledEmailJob, retrieve_and_enqueue_scheduled_emails, send_scheduled_email,
};
use crate::worker_service::wiki_poll_moderation_notify::{
    SendWikiPollModerationNotifyJob, retrieve_and_enqueue_wiki_poll_moderation_notify_jobs,
    send_wiki_poll_moderation_notify_emails,
};

/// How often an idle worker checks its Redis queue for new and due scheduled jobs.
/// Pushes don't wake idle workers, so without this they only check on their 30 second
/// heartbeat.
const QUEUE_POLL_INTERVAL: Duration = Duration::from_secs(1);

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
    pub process_transcriptions: Arc<Mutex<RedisStorage<TranscribeRecording>>>,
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
        lock.push_start(job)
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
        lock.push_task(scheduled_task(job, on))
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
        lock.push_task(scheduled_task(job, on))
            .await
            .map_err(|_| ComhairleError::BackgroundJobFailedToQueue)?;

        Ok(())
    }
}

/// Runs `job` at the unix timestamp `on`, or straight away if `on` is in the past.
fn scheduled_task<T>(job: T, on: i64) -> Task<T> {
    TaskBuilder::new(job)
        .run_at_timestamp(u64::try_from(on).unwrap_or_default())
        .build()
}

pub struct WorkerStorage {
    pub documents: RedisStorage<DocumentJob>,
    pub transcriptions: RedisStorage<TranscribeRecording>,
    pub scheduled_emails: RedisStorage<Tick<Tz>>,
    pub send_scheduled_email: RedisStorage<SendScheduledEmailJob>,
    pub wiki_poll_summary: RedisStorage<WikiPollSummaryJob>,
    pub theme_extraction: RedisStorage<ThemeExtractionJob>,
    pub analyze_conversation: RedisStorage<AnalyzeConversation>,
    pub regenerate_report: RedisStorage<GenerateReport>,
    pub wiki_poll_moderation_notify: RedisStorage<Tick<Tz>>,
    pub send_wiki_poll_moderation_notify: RedisStorage<SendWikiPollModerationNotifyJob>,
    pub conversation_schedule: RedisStorage<Tick<Tz>>,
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
        launch_conversation: namespaced_storage(&redis_connection, "launch_conversation"),
        close_conversation: namespaced_storage(&redis_connection, "close_conversation"),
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

/// A Redis storage for job type `T` using the default apalis config, on the queue
/// `worker_service_{name}`. The queue name is the Redis key prefix.
fn namespaced_storage<T>(conn: &ConnectionManager, name: &str) -> RedisStorage<T> {
    RedisStorage::new(conn.clone())
        .with_config(apalis_redis::Config::default().queue(format!("worker_service_{name}")))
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

    let monitor = Monitor::new()
        .register(worker(
            "process_document_worker",
            state,
            queued(&storage.documents),
            |w| w.build(process_document_handler),
        ))
        .register(worker(
            "process_transcriptions_worker",
            state,
            queued(&storage.transcriptions),
            |w| {
                w.build(
                    SteppedFlow::new("process_transcriptions")
                        .and_then(transcribe_recording)
                        .and_then(generate_sensemaking_report),
                )
            },
        ))
        .register(worker(
            "scheduled_emails_worker",
            state,
            cron_ticks(&storage.scheduled_emails, "0 */5 * * * *", chrono_tz::UTC),
            |w| w.build(retrieve_and_enqueue_scheduled_emails),
        ))
        .register(worker(
            "send_scheduled_email_worker",
            state,
            queued(&storage.send_scheduled_email),
            |w| w.build(send_scheduled_email),
        ))
        .register(worker(
            "wiki_poll_summary_worker",
            state,
            queued(&storage.wiki_poll_summary),
            |w| w.build(wiki_poll_summary_handler),
        ))
        .register(worker(
            "theme_extraction_worker",
            state,
            queued(&storage.theme_extraction),
            |w| w.build(theme_extraction_handler),
        ))
        .register(worker(
            "analyze_conversation_worker",
            state,
            queued(&storage.analyze_conversation),
            |w| w.build(analyze_conversation),
        ))
        .register(worker(
            "regenerate_report_worker",
            state,
            queued(&storage.regenerate_report),
            |w| w.build(regenerate_report),
        ))
        .register(worker(
            "wiki_poll_moderation_notify_worker",
            state,
            cron_ticks(
                &storage.wiki_poll_moderation_notify,
                "0 0 12 * * *",
                chrono_tz::Europe::London,
            ),
            |w| w.build(retrieve_and_enqueue_wiki_poll_moderation_notify_jobs),
        ))
        .register(worker(
            "send_wiki_poll_moderation_notify_worker",
            state,
            queued(&storage.send_wiki_poll_moderation_notify),
            |w| w.build(send_wiki_poll_moderation_notify_emails),
        ))
        .register(worker(
            "conversation_schedule_worker",
            state,
            cron_ticks(
                &storage.conversation_schedule,
                "0 */5 * * * *",
                chrono_tz::UTC,
            ),
            |w| w.build(retrieve_and_enqueue_scheduled_conversations),
        ))
        .register(worker(
            "launch_conversation_worker",
            state,
            queued(&storage.launch_conversation),
            |w| w.concurrency(1).build(launch_conversation),
        ))
        .register(worker(
            "close_conversation_worker",
            state,
            queued(&storage.close_conversation),
            |w| w.concurrency(1).build(close_conversation),
        ));

    Some(async { monitor.run().await.map_err(std::io::Error::other) })
}

/// The middleware every worker shares: app state and tracing.
type BaseWorkerLayers = Stack<TraceLayer, Stack<Data<Arc<ComhairleState>>, Identity>>;

/// A factory the [`Monitor`] calls to (re)start the worker `name`. `backend` makes a fresh
/// job source for each start and `build` attaches the job handler.
fn worker<B, W>(
    name: &'static str,
    state: &Arc<ComhairleState>,
    backend: impl Fn() -> B + Send + Sync + 'static,
    build: impl Fn(WorkerBuilder<B::Args, B, BaseWorkerLayers>) -> W + Send + Sync + 'static,
) -> impl Fn(usize) -> W + Send + Sync + 'static
where
    B: Backend + BackendConfig,
{
    let state = state.clone();
    move |_restarts| {
        build(
            WorkerBuilder::new(name)
                .backend(backend())
                .data(state.clone())
                .enable_tracing(),
        )
    }
}

/// A job source for jobs pushed to `storage`, checked every [`QUEUE_POLL_INTERVAL`].
fn queued<T: Send + Sync + 'static>(
    storage: &RedisStorage<T>,
) -> impl Fn() -> PollWith<RedisStorage<T>, IntervalStrategy> + Send + Sync + 'static {
    let storage = storage.clone();
    move || storage.clone().poll_with_interval(QUEUE_POLL_INTERVAL)
}

/// A job source that queues a [`Tick`] in `storage` on each `schedule` tick in `timezone`,
/// then runs the queued ticks.
fn cron_ticks(
    storage: &RedisStorage<Tick<Tz>>,
    schedule: &str,
    timezone: Tz,
) -> impl Fn() -> Pipe<RedisStorage<Tick<Tz>>, CronScheduler<Schedule, Tz>> + Send + Sync + 'static
{
    let storage = storage.clone();
    let schedule = cron_schedule(schedule);
    move || {
        CronScheduler::new(schedule.clone())
            .with_timezone(timezone)
            .pipe_to(storage.clone())
    }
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
