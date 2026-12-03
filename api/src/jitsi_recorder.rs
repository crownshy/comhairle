//! Triggers the jitsi-recorder service directly from comhairle-api's own live
//! conversation state (see `websockets::handlers::video_call`), instead of
//! relying on Prosody's event_sync webhook. That webhook has exactly one
//! configurable target, so it can never address a specific tenant's API when
//! one Jitsi cluster serves many comhairle-api deployments.

use std::sync::Arc;

use chrono::Utc;
use jsonwebtoken::{EncodingKey, Header, encode};
use serde::Serialize;
use uuid::Uuid;

use crate::ComhairleState;
use crate::config::VideoCallConfig;
use crate::error::ComhairleError;
use crate::models::audio_recording::{self, AudioFormat, CreateAudioRecording};
use crate::routes::auth::derive_recorder_webhook_secret;

const BOT_NAME: &str = "recorder-bot";

#[derive(Serialize)]
struct BotJwtClaims<'a> {
    iss: &'a str,
    aud: &'a str,
    sub: &'a str,
    room: &'a str,
    nbf: i64,
    exp: i64,
    context: BotJwtContext<'a>,
}

#[derive(Serialize)]
struct BotJwtContext<'a> {
    user: BotJwtUser<'a>,
}

#[derive(Serialize)]
struct BotJwtUser<'a> {
    name: &'a str,
    id: &'a str,
    moderator: bool,
}

/// Mints a short-lived Jitsi JWT for the recorder bot, non-moderator, scoped
/// to a single room. Mirrors the claims shape `routes::events::get_jwt`
/// builds for human participants, minus the comhairle `User`-centric wrapper
/// that call reuses (`generate_jwt`) — the bot has no comhairle user row.
fn mint_bot_jwt(config: &VideoCallConfig, room: &str) -> Result<String, ComhairleError> {
    let now = Utc::now().timestamp();
    let claims = BotJwtClaims {
        iss: &config.jwt_app_id,
        aud: &config.jwt_app_id,
        sub: &config.jwt_sub,
        room,
        nbf: now,
        // Comfortably longer than any single recording session.
        exp: now + 60 * 60 * 6,
        context: BotJwtContext {
            user: BotJwtUser {
                name: BOT_NAME,
                id: BOT_NAME,
                moderator: false,
            },
        },
    };

    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(config.jwt_app_secret.as_bytes()),
    )
    .map_err(|e| ComhairleError::AuthJWTError(e.to_string()))
}

#[derive(Serialize)]
struct StartRecordingRequest<'a> {
    room_name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    muc_domain: Option<&'a str>,
    webhook_url: String,
    webhook_secret: String,
    nickname: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    jwt_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xmpp_username: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xmpp_password: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    focus_jid: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    xmpp_auth_domain: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    main_room_jid: Option<&'a str>,
}

/// Starts a jitsi-recorder session for `room_name`.
///
/// For the main room, `room_name` is the event's bare `video_meeting_id` and
/// `muc_domain` is the deployment's fixed main MUC domain
/// (`jitsi_recorder.main_muc_domain`). For a breakout room, both come from
/// splitting the real JID the frontend reported over the live-call
/// WebSocket (breakout rooms live under their own MUC component, which the
/// browser already knows and the API otherwise never sees).
///
/// Creates the `audio_recording` row up front, in the same shape/location
/// `routes::audio_recordings::create_recording` uses for a manually-uploaded
/// recording, so the recorder's completion webhook
/// (`routes::audio_recordings::recorder_webhook`) has a row to fill in and
/// the result flows through the existing transcription/categorization
/// pipeline unchanged.
pub async fn trigger_recording(
    state: &Arc<ComhairleState>,
    conversation_id: Uuid,
    event_id: Uuid,
    room_name: &str,
    muc_domain: Option<&str>,
    recording_name: &str,
    // Some(_) => use the password-authenticated recorder account rather
    // than minting a bot JWT (now the case for both the main room and
    // breakout rooms, for consistency - see jitsi-recorder-breakout-rooms-
    // working memory/git history for why breakout needed this in the first
    // place). The JID value itself is no longer read by jitsi-recorder - it
    // used to be the target for a since-removed custom affiliation grant -
    // but is still threaded through since `None` is the signal
    // `start_recording_for_room` uses to fall back to minting a JWT.
    main_room_jid: Option<&str>,
) -> Result<(), ComhairleError> {
    let recorder_config = state.required_jitsi_recorder_config()?;

    let recording_id = Uuid::new_v4();
    let s3_key_prefix = format!("events/{event_id}/recordings/{recording_id}");

    let create_params = CreateAudioRecording {
        id: recording_id,
        event_id,
        name: recording_name.to_string(),
        s3_key_prefix,
        // jitsi-recorder now records Opus-in-Ogg, not WAV (20-40x smaller
        // for speech at comparable clarity) - AWS Transcribe already
        // understands AudioFormat::Ogg as OGG_OPUS, so this is a drop-in
        // swap, no transcription-side changes needed.
        file_extension: AudioFormat::Ogg,
    };

    // `recording_name` is only round-qualified for breakout rooms, and even
    // that doesn't help if a session is ended and restarted without a fresh
    // `assign_breakout_rooms` call (round never bumps) - the main room's name
    // is always just "Main room" with no qualifier at all, so a second
    // recording for the same event after a full hangup-and-rejoin collides
    // with the first on the `(event_id, name)` unique constraint. Rather than
    // threading an attempt counter through every caller, retry once here with
    // a timestamp-disambiguated name so the recording still happens instead
    // of silently failing before jitsi-recorder is ever called.
    match audio_recording::create(&state.db, &create_params).await {
        Ok(_) => {}
        Err(ComhairleError::DuplicateRecordingName(_)) => {
            audio_recording::create(
                &state.db,
                &CreateAudioRecording {
                    name: format!("{recording_name} ({})", Utc::now().format("%H:%M:%S")),
                    ..create_params
                },
            )
            .await?;
        }
        Err(e) => return Err(e),
    }

    let (jwt_token, xmpp_username, xmpp_password, focus_jid, xmpp_auth_domain, main_room_jid) =
        if let Some(main_room_jid) = main_room_jid {
            let username = recorder_config
                .recorder_xmpp_username
                .as_deref()
                .ok_or_else(|| {
                    ComhairleError::JitsiRecorderError(
                        "breakout recording requires recorder_xmpp_username/password to be configured"
                            .to_string(),
                    )
                })?;
            let password = recorder_config
                .recorder_xmpp_password
                .as_deref()
                .ok_or_else(|| {
                    ComhairleError::JitsiRecorderError(
                        "breakout recording requires recorder_xmpp_username/password to be configured"
                            .to_string(),
                    )
                })?;
            let focus_jid = recorder_config
                .recorder_focus_jid
                .as_deref()
                .ok_or_else(|| {
                    ComhairleError::JitsiRecorderError(
                        "breakout recording requires recorder_focus_jid to be configured"
                            .to_string(),
                    )
                })?;
            let auth_domain = recorder_config
                .recorder_xmpp_domain
                .as_deref()
                .ok_or_else(|| {
                    ComhairleError::JitsiRecorderError(
                        "breakout recording requires recorder_xmpp_domain to be configured"
                            .to_string(),
                    )
                })?;
            (
                None,
                Some(username),
                Some(password),
                Some(focus_jid),
                Some(auth_domain),
                Some(main_room_jid),
            )
        } else {
            let video_call_config = state
                .config
                .video_call_service
                .as_ref()
                .ok_or(ComhairleError::NoVideoServiceConfigured)?;
            (
                Some(mint_bot_jwt(video_call_config, room_name)?),
                None,
                None,
                None,
                None,
                None,
            )
        };
    let webhook_secret =
        derive_recorder_webhook_secret(&recorder_config.webhook_secret, &recording_id)?;
    let webhook_url = format!(
        "{}/api/conversation/{conversation_id}/events/{event_id}/audio_recordings/{recording_id}/recorder_webhook",
        state.config.domain
    );

    let request = StartRecordingRequest {
        room_name,
        muc_domain,
        webhook_url,
        webhook_secret,
        nickname: BOT_NAME,
        jwt_token,
        xmpp_username,
        xmpp_password,
        focus_jid,
        xmpp_auth_domain,
        main_room_jid,
    };

    let response = reqwest::Client::new()
        .post(format!("{}/recordings", recorder_config.base_url))
        .json(&request)
        .send()
        .await
        .map_err(|e| ComhairleError::JitsiRecorderError(e.to_string()))?;

    if !response.status().is_success() {
        return Err(ComhairleError::JitsiRecorderError(format!(
            "jitsi-recorder returned {}",
            response.status()
        )));
    }

    Ok(())
}

/// Stops a jitsi-recorder session for `room_name`, if one is active. There's
/// no Prosody room/destroyed webhook wired up for this comhairle-triggered
/// path (unlike `trigger_recording`'s start side, nothing here replaces that
/// old integration) - this is comhairle-api's own hangup detection, called
/// from `websockets::handlers::video_call` whenever a room's last
/// participant leaves, a breakout session ends, or the call itself ends.
///
/// Idempotent: a 404 (no active session for that room) is treated the same
/// as success, since stop requests race the recording's own natural
/// completion (e.g. gst-meet already exited on its own) by design.
pub async fn stop_recording(
    state: &Arc<ComhairleState>,
    room_name: &str,
) -> Result<(), ComhairleError> {
    let recorder_config = state.required_jitsi_recorder_config()?;

    let response = reqwest::Client::new()
        .post(format!(
            "{}/recordings/room/{room_name}/stop",
            recorder_config.base_url
        ))
        .send()
        .await
        .map_err(|e| ComhairleError::JitsiRecorderError(e.to_string()))?;

    if !response.status().is_success() {
        return Err(ComhairleError::JitsiRecorderError(format!(
            "jitsi-recorder returned {}",
            response.status()
        )));
    }

    Ok(())
}
