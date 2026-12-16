use std::collections::HashMap;
use std::sync::Arc;

use apalis::prelude::*;
use language_tags::LanguageTag;
use sensemakar::statement_extraction::StatementExtractor;
use sensemakar::statement_theme_assigner::StatementThemeAssigner;
use sensemakar::theme_extraction::ThemeExtractor;
use sensemakar_types::statement_extraction::ExtractedStatement;
use sensemakar_types::{Statement as SensemakarStatement, Theme as SensemakarTheme};
use serde::{Deserialize, Serialize};
use tracing::info;
use uuid::Uuid;

use super::error::{RecordWorkerError, Result, WorkerServiceError};
use super::process_conversation_analysis::AnalyzeConversation;
use crate::ComhairleState;
use crate::bulk_storage_service::FileMetadata;
use crate::models::audio_recording::{self, AudioRecordingStatus};
use crate::models::job;
use crate::transcription_service::Transcription;

/// Statements per model call for claim extraction, theme discovery and
/// assignment. Keeps each call's context small so a slow/oversized response
/// can't stall the whole job. Mirrors `process_theme_extraction.rs`'s
/// constant of the same name/value.
const SENSEMAKER_BATCH_SIZE: usize = 50;

#[derive(Debug, Serialize)]
struct SensemakarReportTheme {
    id: String,
    title: String,
    description: String,
}

#[derive(Debug, Serialize)]
struct SensemakarReportStatement {
    id: String,
    text: String,
    speaker_id: String,
    theme_ids: Vec<String>,
    /// Indices into the transcript's `events` array this claim was drawn
    /// from - the frontend seeks the audio by indexing directly into the
    /// transcript it already has, the same way conversation analysis's
    /// `utterance_index` works.
    source_utterance_indices: Vec<usize>,
}

#[derive(Debug, Serialize)]
struct SensemakarReport {
    themes: Vec<SensemakarReportTheme>,
    statements: Vec<SensemakarReportStatement>,
}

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
    // Unlike the old webhook-driven categorization service, this pipeline
    // runs synchronously within the job itself, so success needs to flip
    // the recording to `Complete` here - nothing else will.
    let status = if outcome.is_ok() {
        AudioRecordingStatus::Complete
    } else {
        AudioRecordingStatus::CategorizationFailed
    };
    let _ = audio_recording::update_status(&db, &recording_id, status).await;
    outcome
}

/// Standalone entry point for regenerating a report from an already-existing
/// transcript, skipping transcription entirely. Runs the same core as the
/// stepped pipeline's report stage, just outside a `GoTo` chain.
pub async fn regenerate_report(
    req: GenerateReport,
    state: Data<Arc<ComhairleState>>,
) -> Result<()> {
    let recording_id = req.recording_id;
    let db = state.db.clone();
    let outcome = generate_sensemaking_report_inner(req, state).await;
    let status = if outcome.is_ok() {
        AudioRecordingStatus::Complete
    } else {
        AudioRecordingStatus::CategorizationFailed
    };
    let _ = audio_recording::update_status(&db, &recording_id, status).await;
    outcome.map(|_| ())
}

fn new_english_statement(
    id: String,
    speaker_id: Option<String>,
    text: String,
) -> SensemakarStatement {
    #[expect(clippy::expect_used, reason = "'en' is a valid language tag")]
    let lang = LanguageTag::parse("en").expect("'en' is a valid language tag");
    SensemakarStatement {
        id,
        speaker_id,
        statement_type: None,
        text,
        lang,
    }
}

async fn generate_sensemaking_report_inner(
    req: GenerateReport,
    state: Data<Arc<ComhairleState>>,
) -> Result<GoTo<&'static str>> {
    let model_cfg = state
        .config
        .sensemaker_model
        .as_ref()
        .ok_or(WorkerServiceError::NoSensemakerModelConfigured)
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;
    let model_config = crate::sensemakar_service::build_model_config(model_cfg)
        .map_err(WorkerServiceError::ExternalServiceFailure)
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;
    let model = sensemakar::model_config::build_model(&model_config);

    let bulk_storage_service = state
        .required_bulk_storage_service()
        .map_err(|_| WorkerServiceError::NoBulkStorageServiceConfigured)
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    info!(
        transcription_key = %req.transcription_key,
        job_id = %req.job_id,
        "Running sensemakar statement/theme pipeline against transcript"
    );

    let bytes = bulk_storage_service
        .get_file(&req.transcription_key)
        .await
        .map_err(|e| WorkerServiceError::BulkStorageServiceError(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    let transcription: Transcription = serde_json::from_slice(&bytes)?;

    // Every event is kept, index-keyed - no filtering, unlike the old TTTC
    // `Comment` mapping - so a claim's `source_statement_ids` always map
    // straight back to `transcriptEvents[idx]` on the frontend.
    let raw_statements: Vec<SensemakarStatement> = transcription
        .events
        .iter()
        .enumerate()
        .map(|(idx, event)| {
            new_english_statement(
                idx.to_string(),
                event.speaker_id.clone(),
                event.text.clone(),
            )
        })
        .collect();

    let extractor = StatementExtractor::builder().build();
    let extracted_claims = extractor
        .run_in_batches_with_model(raw_statements, model.clone(), SENSEMAKER_BATCH_SIZE)
        .await
        .map_err(|e| WorkerServiceError::ExternalServiceFailure(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    // Fresh ids for the extracted claims, discarding whatever the model put
    // in that field - same philosophy as `theme_extraction_handler`
    // discarding model-invented theme ids.
    let claims_with_ids: Vec<(String, ExtractedStatement)> = extracted_claims
        .into_iter()
        .map(|claim| (Uuid::new_v4().to_string(), claim))
        .collect();

    let claim_statements: Vec<SensemakarStatement> = claims_with_ids
        .iter()
        .map(|(id, claim)| {
            new_english_statement(
                id.clone(),
                Some(claim.speaker_id.clone()),
                claim.text.clone(),
            )
        })
        .collect();

    let mut theme_extractor = ThemeExtractor::builder()
        .allow_additional_themes(true)
        .build();
    let themes = theme_extractor
        .run_in_batches_with_model(
            claim_statements.clone(),
            model.clone(),
            SENSEMAKER_BATCH_SIZE,
        )
        .await
        .map_err(|e| WorkerServiceError::ExternalServiceFailure(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    let themes_with_ids: Vec<SensemakarTheme> = themes
        .into_iter()
        .map(|theme| SensemakarTheme {
            id: Uuid::new_v4().to_string(),
            name: theme.name,
            description: theme.description,
        })
        .collect();

    let mut theme_ids_by_statement: HashMap<String, Vec<String>> = HashMap::new();
    if !themes_with_ids.is_empty() {
        let assigner = StatementThemeAssigner::builder()
            .themes(themes_with_ids.clone().into())
            .build();
        let assignment_result = assigner
            .run_in_batches_with_model(claim_statements, model, SENSEMAKER_BATCH_SIZE)
            .await
            .map_err(|e| WorkerServiceError::ExternalServiceFailure(e.to_string()))
            .ok_or_record_failure(&req.job_id, &state.db)
            .await?;

        for assignment in assignment_result.statement_assignments {
            theme_ids_by_statement
                .entry(assignment.statement_id)
                .or_default()
                .push(assignment.theme_id);
        }
    }

    let report = SensemakarReport {
        themes: themes_with_ids
            .into_iter()
            .map(|theme| SensemakarReportTheme {
                id: theme.id,
                title: theme.name,
                description: theme.description,
            })
            .collect(),
        statements: claims_with_ids
            .into_iter()
            .map(|(id, claim)| {
                let theme_ids = theme_ids_by_statement.get(&id).cloned().unwrap_or_default();
                SensemakarReportStatement {
                    source_utterance_indices: claim
                        .source_statement_ids
                        .iter()
                        .filter_map(|raw_id| raw_id.parse().ok())
                        .collect(),
                    id,
                    text: claim.text,
                    speaker_id: claim.speaker_id,
                    theme_ids,
                }
            })
            .collect(),
    };

    // `transcription_key` is always `{prefix}/transcript.json` (see
    // `transcribe_recording_inner` above), so the prefix for the report is
    // recovered from it rather than re-fetching the recording row.
    let prefix = req
        .transcription_key
        .strip_suffix("/transcript.json")
        .unwrap_or(&req.transcription_key);

    let report_bytes = serde_json::to_vec(&report)?;
    bulk_storage_service
        .upload_file(
            &format!("{prefix}/report.json"),
            report_bytes,
            FileMetadata {
                is_public: false,
                content_type: "application/json".to_string(),
            },
        )
        .await
        .map_err(|e| WorkerServiceError::BulkStorageServiceError(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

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
