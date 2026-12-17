use std::sync::Arc;

use apalis::prelude::*;
use sensemakar::conversation_analysis::ConversationAnalyzer;
use sensemakar_types::{Transcript, Utterance};
use serde::{Deserialize, Serialize};
use tracing::{info, instrument};
use uuid::Uuid;

use super::error::{RecordWorkerError, Result, WorkerServiceError};
use crate::ComhairleState;
use crate::bulk_storage_service::FileMetadata;
use crate::models::job;
use crate::transcription_service::Transcription;

/// Queued independently of the transcription/report chain, right after a
/// recording's transcript is written, so analysis runs even when the report
/// step fails (e.g. the categorization service being out of credits). Also
/// pushed directly by the `/analyze` route, to backfill or retry analysis
/// for a recording whose transcript already exists.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct AnalyzeConversation {
    pub transcription_key: String,
    pub event_id: Uuid,
    pub conversation_id: Uuid,
    pub recording_id: Uuid,
    pub job_id: Uuid,
}

fn to_sensemakar_transcript(recording_id: Uuid, transcription: &Transcription) -> Transcript {
    Transcript {
        id: recording_id.to_string(),
        started_at: jiff::Timestamp::now(),
        parts: transcription
            .events
            .iter()
            .map(|event| Utterance {
                speaker_id: event
                    .speaker_id
                    .clone()
                    .unwrap_or_else(|| "unknown".to_string()),
                text: event.text.clone(),
                started_offset: event.start_time as u32,
                ended_offset: event.end_time as u32,
            })
            .collect(),
    }
}

#[instrument(
    err(Debug),
    skip(req, state),
    fields(job_id = %req.job_id, recording_id = %req.recording_id)
)]
pub async fn analyze_conversation(
    req: AnalyzeConversation,
    state: Data<Arc<ComhairleState>>,
) -> Result<()> {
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
        "Running sensemakar conversation analysis against transcript"
    );

    let bytes = bulk_storage_service
        .get_file(&req.transcription_key)
        .await
        .map_err(|e| WorkerServiceError::BulkStorageServiceError(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    let transcription: Transcription = serde_json::from_slice(&bytes)?;
    let transcript = to_sensemakar_transcript(req.recording_id, &transcription);

    let analyzer = ConversationAnalyzer::builder().build();
    let analysis = analyzer
        .run_with_model(&transcript, model)
        .await
        .map_err(|e| WorkerServiceError::ExternalServiceFailure(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    // `transcription_key` is always `{prefix}/transcript.json` (see
    // `process_video_call_transcriptions.rs`), so the prefix for the sibling
    // analysis file is recovered from it rather than re-fetching the
    // recording row just for its `s3_key_prefix`.
    let prefix = req
        .transcription_key
        .strip_suffix("/transcript.json")
        .unwrap_or(&req.transcription_key);

    let analysis_bytes = serde_json::to_vec(&analysis)?;
    bulk_storage_service
        .upload_file(
            &format!("{prefix}/analysis.json"),
            analysis_bytes,
            FileMetadata {
                is_public: false,
                content_type: "application/json".to_string(),
            },
        )
        .await
        .map_err(|e| WorkerServiceError::BulkStorageServiceError(e.to_string()))
        .ok_or_record_failure(&req.job_id, &state.db)
        .await?;

    job::complete(&state.db, req.job_id, "Conversation analysis completed")
        .await
        .map_err(|e| WorkerServiceError::DbError(e.to_string()))?;

    info!("Conversation analysis job completed");

    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::to_sensemakar_transcript;
    use crate::transcription_service::{TranscriptEvent, Transcription};

    #[test]
    fn maps_every_event_in_order_defaulting_missing_speakers() {
        let transcription = Transcription {
            events: vec![
                TranscriptEvent {
                    text: "hello".to_string(),
                    start_time: 0.0,
                    end_time: 1.5,
                    speaker_id: Some("spk_0".to_string()),
                    is_pending: false,
                },
                TranscriptEvent {
                    text: "unassigned speech".to_string(),
                    start_time: 1.5,
                    end_time: 3.0,
                    speaker_id: None,
                    is_pending: false,
                },
            ],
            start_time: Utc::now(),
            has_speaker_ids: true,
        };

        let transcript = to_sensemakar_transcript(uuid::Uuid::nil(), &transcription);

        // Every event is kept, in order, so `utterance_index` on an analysis
        // finding maps straight back to `transcriptEvents[utterance_index]`
        // on the frontend, with no filtering to account for.
        assert_eq!(transcript.parts.len(), 2);
        assert_eq!(transcript.parts[0].speaker_id, "spk_0");
        assert_eq!(transcript.parts[0].text, "hello");
        assert_eq!(transcript.parts[1].speaker_id, "unknown");
        assert_eq!(transcript.parts[1].text, "unassigned speech");
    }
}
