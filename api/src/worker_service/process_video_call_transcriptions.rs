use std::sync::Arc;

use apalis::prelude::*;
use serde::{Deserialize, Serialize};
use tracing::info;
use uuid::Uuid;

use super::error::{RecordWorkerError, Result, WorkerServiceError};
use super::process_conversation_analysis::AnalyzeConversation;
use crate::ComhairleState;
use crate::categorization_service::Comment;
use crate::models::audio_recording::{self, AudioRecordingStatus};
use crate::models::job;
use crate::transcription_service::Transcription;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct TranscribeRecording {
    pub event_id: Uuid,
    pub conversation_id: Uuid,
    /// The audio recording being processed.
    pub recording_id: Uuid,
    pub job_id: Uuid,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct GenerateReport {
    pub transcription_key: String,
    pub event_id: Uuid,
    pub conversation_id: Uuid,
    /// The audio recording being processed.
    pub recording_id: Uuid,
    pub job_id: Uuid,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct UploadReport {
    pub report_job_id: String,
    pub conversation_id: Uuid,
    pub job_id: Uuid,
}

pub async fn transcribe_recording(
    req: TranscribeRecording,
    state: Data<Arc<ComhairleState>>,
) -> Result<GoTo<GenerateReport>> {
    let recording_id = req.recording_id;
    let db = state.db.clone();
    let outcome = transcribe_recording_inner(req, state).await;
    let status = if outcome.is_ok() {
        AudioRecordingStatus::Categorizing
    } else {
        AudioRecordingStatus::TranscriptionFailed
    };
    let _ = audio_recording::update_status(&db, &recording_id, status).await;
    outcome
}

async fn transcribe_recording_inner(
    req: TranscribeRecording,
    state: Data<Arc<ComhairleState>>,
) -> Result<GoTo<GenerateReport>> {
    let transcription_service = state
        .required_transcription_service()
        .map_err(|_| WorkerServiceError::NoTranscriptionServiceConfigured)
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;
    let bulk_storage_service = state
        .required_bulk_storage_service()
        .map_err(|_| WorkerServiceError::NoBulkStorageServiceConfigured)
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;
    let bulk_storage_config = state
        .config
        .bulk_storage_service
        .as_ref()
        .ok_or(WorkerServiceError::NoBulkStorageServiceConfigured)
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    info!(
        event_id = %req.event_id,
        job_id = %req.job_id,
        "Starting transcription sensemaking pipeline"
    );

    let recording = crate::models::audio_recording::get_by_id(&state.db, &req.recording_id)
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;
    let recording_location = recording.s3_key_prefix.clone();
    let audio_format = recording.file_extension;

    let result = transcription_service
        .transcribe_from_bulk_store(
            &bulk_storage_config.store_name,
            &recording_location,
            audio_format,
            bulk_storage_service,
        )
        .await
        .map_err(|e| WorkerServiceError::TranscriptionServiceError(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    info!(
        event_id = %req.event_id,
        job_id = %req.job_id,
        completed_at = result.completed_at.to_string(),
        "Transcription from bulk storage completed successfully"
    );

    let transcription_key = format!("{recording_location}/transcript.json");

    // Independent of the report chain below: pushed as a side effect so
    // analysis still runs even when the categorization service (the next
    // step) is unavailable or fails. Logged, not propagated, since losing
    // this push shouldn't fail the transcription step itself.
    let analysis_job = job::create(&state.db, job::CreateJob::default())
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()));
    match analysis_job {
        Ok(analysis_job) => match state.required_worker_service() {
            Ok(worker_service) => {
                if let Err(e) = worker_service
                    .push_analyze_conversation_job(AnalyzeConversation {
                        transcription_key: transcription_key.clone(),
                        event_id: req.event_id,
                        conversation_id: req.conversation_id,
                        recording_id: req.recording_id,
                        job_id: analysis_job.id,
                    })
                    .await
                {
                    tracing::warn!(recording_id = %req.recording_id, "Failed to queue conversation analysis: {e}");
                }
            }
            Err(e) => {
                tracing::warn!(recording_id = %req.recording_id, "No worker service configured, skipping conversation analysis: {e}");
            }
        },
        Err(e) => {
            tracing::warn!(recording_id = %req.recording_id, "Failed to create conversation analysis job record: {e}");
        }
    }

    Ok::<_, _>(GoTo::Next(GenerateReport {
        transcription_key,
        event_id: req.event_id,
        conversation_id: req.conversation_id,
        recording_id: req.recording_id,
        job_id: req.job_id,
    }))
}

pub async fn generate_sensemaking_report(
    req: GenerateReport,
    state: Data<Arc<ComhairleState>>,
) -> Result<GoTo<&'static str>> {
    let recording_id = req.recording_id;
    let db = state.db.clone();
    let outcome = generate_sensemaking_report_inner(req, state).await;
    if outcome.is_err() {
        let _ = audio_recording::update_status(
            &db,
            &recording_id,
            AudioRecordingStatus::CategorizationFailed,
        )
        .await;
    }
    outcome
}

async fn generate_sensemaking_report_inner(
    req: GenerateReport,
    state: Data<Arc<ComhairleState>>,
) -> Result<GoTo<&'static str>> {
    let categorization_service = state
        .required_categorization_service()
        .map_err(|_| WorkerServiceError::NoCategorizationServiceError)
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;
    let webhook_secret = &state
        .config
        .categorization_service
        .as_ref()
        .ok_or(WorkerServiceError::NoCategorizationServiceError)
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?
        .webhook_secret;
    let bulk_storage_service = state
        .required_bulk_storage_service()
        .map_err(|_| WorkerServiceError::NoBulkStorageServiceConfigured)
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    info!(
        transcription_key = %req.transcription_key,
        job_id = %req.job_id,
        "Sending audio transcription to categorization service"
    );

    let bytes = bulk_storage_service
        .get_file(&req.transcription_key)
        .await
        .map_err(|e| WorkerServiceError::BulkStorageServiceError(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    let transcription: Transcription = serde_json::from_slice(&bytes)?;

    // `idx` is the event's position in the original transcript, taken before
    // filtering out speakerless events, so a claim's `commentId` can be
    // mapped straight back to `transcriptEvents[idx]` on the frontend.
    let comments: Vec<Comment> = transcription
        .events
        .iter()
        .enumerate()
        .filter_map(|(idx, event)| {
            event.speaker_id.as_ref().map(|speaker| Comment {
                id: idx.to_string(),
                comment: event.text.clone(),
                speaker: speaker.to_owned(),
            })
        })
        .collect();

    let analysis_job = categorization_service
        .create_analysis_job(
            comments,
            format!(
                "{}/api/conversation/{}/events/{}/audio_recordings/{}/report",
                state.config.domain, req.conversation_id, req.event_id, req.recording_id
            ),
            webhook_secret.to_string(),
        )
        .await
        .map_err(|e| WorkerServiceError::CategorizationServiceError(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    info!(
        job_id = %req.job_id,
        categorization_job_id = %analysis_job.id,
        "Report job created in categorization service"
    );

    job::complete(
        &state.db,
        req.job_id,
        "Transcription sensemaking pipeline completed successfully",
    )
    .await
    .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

    Ok::<_, _>(GoTo::Done(
        "Transcription sensemaking pipeline completed successfully",
    ))
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::str::FromStr;

    use aws_config::BehaviorVersion;
    use sqlx::PgPool;

    use super::*;
    use crate::bulk_storage_service::BulkStorageService;
    use crate::bulk_storage_service::s3_storage::S3StorageService;
    use crate::categorization_service::CategorizationService;
    use crate::categorization_service::tttc_categorizer::TttcCategorizer;
    use crate::config::TranscriptionServiceConfig;
    use crate::test_helpers::{test_config, test_state};
    use crate::transcription_service::amazon_transcriber::AmazonTranscriber;

    async fn worker_state(
        pool: PgPool,
    ) -> std::result::Result<Data<Arc<ComhairleState>>, Box<dyn Error>> {
        let config = test_config().unwrap();

        let s3_config = aws_config::load_defaults(BehaviorVersion::latest()).await;
        let bulk_storage_service = Arc::new(S3StorageService::new(
            &s3_config,
            "comhairle-media-test".to_owned(),
        )) as Arc<dyn BulkStorageService>;

        let categorization_service = config.categorization_service.as_ref().map(|config| {
            Arc::new(TttcCategorizer::new(&config.server_url, &config.api_key))
                as Arc<dyn CategorizationService>
        });

        let transcription_service = match &config.transcription_service {
            Some(TranscriptionServiceConfig::AmazonTranscribe(_)) => {
                Some(Arc::new(AmazonTranscriber::new().await)
                    as Arc<dyn crate::transcription_service::Transcriber>)
            }
            None => None,
        };

        let state = test_state()
            .db(pool)
            .bulk_storage_service(bulk_storage_service)
            .categorization_service(categorization_service.unwrap())
            .transcription_service(transcription_service.unwrap())
            .call()?;

        Ok(Data::new(Arc::new(state)))
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    #[ignore]
    async fn should_transcribe_audio_recording(
        pool: PgPool,
    ) -> std::result::Result<(), Box<dyn Error>> {
        let state = worker_state(pool).await?;

        let request = TranscribeRecording {
            event_id: Uuid::from_str("3c22d53d-07df-4d46-802e-486b79dd1a80").unwrap(),
            conversation_id: Uuid::new_v4(),
            recording_id: Uuid::new_v4(),
            job_id: Uuid::new_v4(),
        };

        let _result = transcribe_recording(request, state).await?;

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    #[ignore]
    async fn should_generate_sense_making_report_from_transcript(
        pool: PgPool,
    ) -> std::result::Result<(), Box<dyn Error>> {
        let state = worker_state(pool).await?;

        let request = GenerateReport {
            transcription_key: "events/3c22d53d-07df-4d46-802e-486b79dd1a80/transcript.json"
                .to_string(),
            event_id: Uuid::from_str("3c22d53d-07df-4d46-802e-486b79dd1a80").unwrap(),
            conversation_id: Uuid::new_v4(),
            recording_id: Uuid::new_v4(),
            job_id: Uuid::new_v4(),
        };

        let _result = generate_sensemaking_report(request, state).await?;

        Ok(())
    }
}
