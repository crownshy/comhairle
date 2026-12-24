use config::{Config, Environment, File};
use serde::Deserialize;
use url::{ParseError, Url};

pub use crate::bot_service::config::BotServiceConfig;
pub use crate::bulk_storage_service::config::BulkStorageServiceConfig;
use crate::categorization_service::config::CategorizationConfig;
pub use crate::error::ComhairleError;
pub use crate::sensemakar_service::config::SensemakarModelConfig;
pub use crate::transcription_service::config::TranscriptionServiceConfig;
pub use crate::translation_service::config::TranslatorConfig;
use crate::websockets::config::WebsocketConfig;
pub use crate::worker_service::config::WorkerConfig;

/// An empty signing key is trivially forgeable, so never keep one. Dev builds
/// get an explicit derivation from `jwt_secret` as a convenience; release
/// builds fail fast instead of failing silently.
fn resolve_refresh_jwt_secret(
    jwt_secret: &str,
    refresh_jwt_secret: &str,
) -> Result<String, ComhairleError> {
    if !refresh_jwt_secret.is_empty() {
        return Ok(refresh_jwt_secret.to_string());
    }

    if cfg!(debug_assertions) {
        Ok(format!("{jwt_secret}:refresh"))
    } else {
        Err(ComhairleError::ConfigError(config::ConfigError::Message(
            "REFRESH_JWT_SECRET must be set when building in release mode".into(),
        )))
    }
}

fn get_password_reset_url(
    domain: String,
    password_reset_url_raw: String,
) -> Result<Url, ParseError> {
    let domain_url = Url::parse(&domain)?;

    match Url::options()
        .base_url(Some(&domain_url))
        .parse(&password_reset_url_raw)
    {
        Ok(url) => Ok(url),
        Err(ParseError::RelativeUrlWithoutBase) => Ok(Url::parse(&format!(
            "{}{}",
            domain, password_reset_url_raw
        ))?),
        Err(e) => Err(e),
    }
}

pub fn load() -> Result<ComhairleConfig, ComhairleError> {
    let mut config_builder = Config::builder()
        .add_source(
            Environment::default()
                .list_separator(",")
                .separator("__")
                .with_list_parse_key("admin_users")
                .with_list_parse_key("whitelisted_domains")
                .try_parsing(true),
        )
        .add_source(File::with_name("config.toml").required(false))
        .set_default("domain", "http://localhost:5173")?;

    let built_config = config_builder.build_cloned()?;
    let domain = built_config.get_string("domain")?;

    config_builder = config_builder.set_default(
        "password_reset_url",
        format!("{}/auth/password-reset/update", domain),
    )?;

    let built_config = config_builder.build_cloned()?;
    let password_reset_url_raw = built_config.get_string("password_reset_url")?;

    config_builder = config_builder.set_override(
        "password_reset_url",
        get_password_reset_url(domain, password_reset_url_raw)?.as_str(),
    )?;

    let config = config_builder
        .set_default(
            "jwt_secret",
            "ababa039cc54b5df83e8899c3c5839e096379d507263c732eb54c52477bf8087",
        )?
        .set_default("refresh_jwt_secret", "")?
        .set_default("redis_cache_ttl_secs", 300)?
        .set_default("default_conversation_image_url", "https://comhairle-media.s3.amazonaws.com/images/comhairle-conversation-placeholder.png")?
        .set_default("enable_rate_limiting", true)?
        .set_default("mailer.host", "")?
        .set_default("mailer.user", "")?
        .set_default("mailer.password", "")?
        .set_default("mailer.from_email", "invites@comhairle.scot")?
        .set_default("heyform_url", "forms.comhairle.scot")?
        .set_default("polis_url", "polis.comhairle.scot")?
        .build()?;

    let mut config: ComhairleConfig = config.try_deserialize()?;
    config.refresh_jwt_secret =
        resolve_refresh_jwt_secret(&config.jwt_secret, &config.refresh_jwt_secret)?;
    Ok(config)
}

#[derive(Clone, Debug, Deserialize, Default)]
pub struct MailerConfig {
    pub host: String,
    pub user: String,
    pub password: String,
    pub from_email: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct VideoCallConfig {
    pub jwt_app_id: String,
    pub jwt_app_secret: String,
    pub jwt_sub: String,
    pub jwt_accepted_issuers: String,
    pub jwt_accepted_audiences: String,
}

/// Config for calling the jitsi-recorder service directly (instead of relying
/// on the Prosody event_sync webhook, which can't address a specific tenant's
/// API). See `crate::jitsi_recorder`.
#[derive(Clone, Debug, Deserialize)]
pub struct JitsiRecorderConfig {
    /// Base URL of the jitsi-recorder service, e.g.
    /// `http://jitsi-recorder.jitsi-recorder.svc.cluster.local:3001`.
    pub base_url: String,
    /// MUC domain for the main (plenary) room, e.g. `muc.meet.jitsi`. Breakout
    /// rooms carry their own MUC domain in the JID reported by the frontend,
    /// so this is only needed for the main room.
    pub main_muc_domain: String,
    /// Master secret used to derive a per-recording webhook signing secret
    /// (`hmac_sha256(master, recording_id)`), so the shared recorder
    /// singleton only ever sees a request-scoped derived secret, never this
    /// value itself.
    pub webhook_secret: String,
    /// Password-authenticated XMPP account (registered directly on Prosody,
    /// admin-listed) used for breakout-room recordings instead of a bot JWT.
    /// mod_muc_breakout_rooms.lua rejects any breakout join whose session
    /// didn't already join the main room first; is_admin() is the only
    /// exemption, and anonymous+JWT sessions can't be made admins. Optional
    /// so tenants that haven't provisioned the account yet keep working -
    /// breakout recording is simply unavailable for them until they do.
    pub recorder_xmpp_username: Option<String>,
    pub recorder_xmpp_password: Option<String>,
    /// e.g. `focus@auth.meet.jitsi/focus`. gst-meet would otherwise default
    /// this to `focus@auth.<xmpp-domain>`, which resolves wrong once
    /// xmpp-domain is set to the recorder account's own auth domain
    /// (hidden.meet.jitsi) rather than the deployment's real one.
    pub recorder_focus_jid: Option<String>,
    /// e.g. `hidden.meet.jitsi` - the recorder account's own auth domain.
    /// gst-meet's --xmpp-domain defaults to the deployment's main domain
    /// (meet.jitsi), which is token-auth only and doesn't have this account
    /// registered, so SASL PLAIN there fails.
    pub recorder_xmpp_domain: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ComhairleConfig {
    pub database_url: String,
    pub redis_cache_url: Option<String>,
    pub redis_cache_ttl_secs: u64,
    pub jwt_secret: String,
    pub refresh_jwt_secret: String,
    pub password_reset_url: String,
    pub resource_bucket: String,
    pub default_conversation_image_url: String,
    pub admin_users: Option<Vec<String>>,
    pub logo_url: Option<String>,
    pub email_background_color: Option<String>,
    pub mailer: MailerConfig,
    pub domain: String,
    pub translator: Option<TranslatorConfig>,
    pub bot_service: Option<BotServiceConfig>,
    pub whitelisted_domains: Option<Vec<String>>,
    pub enable_rate_limiting: bool,
    pub heyform_url: String,
    pub polis_url: String,
    pub video_call_service: Option<VideoCallConfig>,
    pub jitsi_recorder: Option<JitsiRecorderConfig>,
    pub transcription_service: Option<TranscriptionServiceConfig>,
    pub worker_service: Option<WorkerConfig>,
    pub sensemaker_model: Option<SensemakarModelConfig>,
    pub categorization_service: Option<CategorizationConfig>,
    pub bulk_storage_service: Option<BulkStorageServiceConfig>,
    pub websocket_service: Option<WebsocketConfig>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_set_relative_password_reset_url() {
        let url = get_password_reset_url(
            String::from("http://localhost:5173"),
            String::from("/set-password"),
        )
        .unwrap();

        assert_eq!(url.as_str(), "http://localhost:5173/set-password");
    }

    #[test]
    fn should_set_absolute_password_reset_url() {
        let url = get_password_reset_url(
            String::from("http://localhost:5173"),
            String::from("https://stage.comhairle.com/update-password"),
        )
        .unwrap();

        assert_eq!(url.as_str(), "https://stage.comhairle.com/update-password");
    }

    #[test]
    fn should_keep_explicit_refresh_secret() {
        assert_eq!(
            resolve_refresh_jwt_secret("jwt", "refresh").unwrap(),
            "refresh"
        );
    }

    #[test]
    fn should_derive_refresh_secret_in_dev_builds() {
        // cargo test builds in debug, so an empty secret is derived from
        // jwt_secret rather than kept as an empty, forgeable key.
        assert_eq!(
            resolve_refresh_jwt_secret("jwt", "").unwrap(),
            "jwt:refresh"
        );
    }
}
