use std::error::Error;
use std::sync::Arc;

use aws_config::BehaviorVersion;
use comhairle::bot_service::{ComhairleBotService, ComhairleRagBotService};
use comhairle::bulk_storage_service::BulkStorageService;
use comhairle::bulk_storage_service::s3_storage::S3StorageService;
use comhairle::categorization_service::CategorizationService;
use comhairle::categorization_service::tttc_categorizer::TttcCategorizer;
use comhairle::config::{TranscriptionServiceConfig, TranslatorConfig};
use comhairle::db::setup_db;
use comhairle::mailer::Mailer;
use comhairle::redis_connection::RedisImpl;
use comhairle::transcription_service::amazon_transcriber::AmazonTranscriber;
use comhairle::translation_service::GoogleTranslateService;
use comhairle::websockets::ComhairleWebSocketService;
use comhairle::websockets::handlers::video_call::VideoCallMessageHandler;
use comhairle::wiki_poll_service::polis_service::PolisClient;
use comhairle::worker_service::{init_monitor, init_worker_service};
use comhairle::{ComhairleState, setup_server};
use redis::aio::ConnectionManagerConfig;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

#[tokio::main]
async fn main() {
    if let Err(err) = run().await {
        tracing::error!("A fatal error occurred: {err}");
        std::process::exit(1);
    }
}

fn base_fmt_layer<S>() -> tracing_subscriber::fmt::Layer<S> {
    tracing_subscriber::fmt::layer()
        .with_file(true)
        .with_line_number(true)
        .with_thread_ids(true)
        .with_thread_names(true)
        .with_target(true)
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
}

async fn run() -> Result<(), Box<dyn Error>> {
    // Load .env files
    //
    dotenvy::dotenv().ok();

    let use_pretty = dotenvy::var("LOG_FORMAT")
        .map(|v| v == "pretty")
        .unwrap_or(false);

    let pretty_layer = use_pretty.then(|| base_fmt_layer().pretty());
    let json_layer = (!use_pretty).then(|| base_fmt_layer().json());

    // initialize tracing
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                "debug,sqlx=debug,tower_http=info,axum::rejection=trace".into()
            }),
        )
        .with(pretty_layer)
        .with(json_layer)
        .init();

    // Capture top-level panics and log them using tracing
    std::panic::set_hook(Box::new(tracing_panic::panic_hook));

    // Load Config
    let config = comhairle::config::load()?;

    // Setup DB
    let db = setup_db(&config.database_url).await?;

    // Setup Mailer
    let mailer = Arc::new(Mailer::new(
        &config.mailer.host,
        &config.mailer.user,
        &config.mailer.password,
        config.logo_url.clone().as_deref(),
        config.logo_url.clone().as_deref(),
        config.email_background_color.as_deref(),
    ));

    // Setup Websocket service
    let websocket_redis = if let Some(config) = &config.websocket_service {
        let client = redis::Client::open(config.redis_pubsub_url.as_str())?;
        let connection = client.get_connection_manager().await?;
        Some(Arc::new(RedisImpl::new(connection, client))
            as Arc<dyn comhairle::redis_connection::RedisConnection>)
    } else {
        None
    };
    let websockets = Arc::new(ComhairleWebSocketService::new(websocket_redis));

    // Setup Translation Service
    let translation_service =
        config
            .translator
            .as_ref()
            .map(|TranslatorConfig::Google(google_config)| {
                Arc::new(GoogleTranslateService::new(
                    google_config.api_key.to_owned(),
                )) as Arc<dyn comhairle::translation_service::TranslationService>
            });

    // Setup Bulk Storage Service
    let bulk_storage_service = if let Some(bulk_storage_config) = &config.bulk_storage_service {
        let s3_config = aws_config::load_defaults(BehaviorVersion::latest()).await;
        Some(Arc::new(S3StorageService::new(
            &s3_config,
            bulk_storage_config.store_name.to_owned(),
        )) as Arc<dyn BulkStorageService>)
    } else {
        None
    };

    // Setup Transcription Service
    let transcription_service = match &config.transcription_service {
        Some(TranscriptionServiceConfig::AmazonTranscribe(_)) => {
            Some(Arc::new(AmazonTranscriber::new().await)
                as Arc<dyn comhairle::transcription_service::Transcriber>)
        }
        None => None,
    };

    // Setup bot service

    let bot_service = config.bot_service.as_ref().map(|config| {
        Arc::new(ComhairleRagBotService::new(&config.host, &config.api_key))
            as Arc<dyn ComhairleBotService>
    });

    let wiki_poll_service = Arc::new(PolisClient::new(&config.polis_url));

    let workers = match &config.worker_service {
        Some(ws_config) => {
            let (worker_service, storage) = init_worker_service(ws_config).await?;
            Some((worker_service, storage))
        }
        _ => None,
    };

    let categorization_service = config.categorization_service.as_ref().map(|config| {
        Arc::new(TttcCategorizer::new(&config.server_url, &config.api_key))
            as Arc<dyn CategorizationService>
    });

    // Setup Redis connection for permissions cache
    let redis_conn = if let Some(ref redis_url) = config.redis_cache_url {
        match redis::Client::open(redis_url.as_str()) {
            Ok(client) => {
                let timeout = std::time::Duration::from_secs(5);
                let config =
                    ConnectionManagerConfig::default().set_connection_timeout(Some(timeout));
                match client.get_connection_manager_lazy(config) {
                    Ok(manager) => {
                        tracing::info!("Redis permissions cache connected");
                        Some(Arc::new(RedisImpl::new(manager, client))
                            as Arc<dyn comhairle::redis_connection::RedisConnection>)
                    }
                    Err(e) => {
                        tracing::warn!("Redis permissions cache unavailable: {e}");
                        None
                    }
                }
            }
            Err(e) => {
                tracing::warn!("Invalid Redis URL for permissions cache: {e}");
                None
            }
        }
    } else {
        None
    };

    let video_call_handler = Arc::new(VideoCallMessageHandler::new());

    let state = Arc::new(ComhairleState {
        db,
        mailer,
        config,
        websockets,
        video_call_handler,
        translation_service,
        transcription_service,
        bot_service,
        wiki_poll_service,
        worker_service: workers.as_ref().map(|w| w.0.clone()),
        bulk_storage_service,
        categorization_service,
        redis_conn,
    });

    // Register WebSocket message handlers
    comhairle::websockets::setup::register_handlers(&state);

    let app = setup_server(state.clone()).await?;

    let server_future = async move {
        // run our app with hyper
        let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await?;
        tracing::info!("listening on {}", listener.local_addr()?);
        // `App` wraps the router in `NormalizePath`, so the method comes from
        // `axum::ServiceExt` rather than `Router`
        axum::serve(
            listener,
            axum::ServiceExt::<axum::extract::Request>::into_make_service_with_connect_info::<
                std::net::SocketAddr,
            >(app),
        )
        .await
    };

    let worker_future = init_monitor(workers.map(|w| w.1), &state);

    if let Some(worker_future) = worker_future {
        let _ = tokio::try_join!(server_future, worker_future)?;
    } else {
        server_future.await?;
    }

    Ok(())
}
