pub mod error;
pub mod polis_service;

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::wiki_poll_service::error::WikiPollServiceError;
use crate::wiki_poll_service::polis_service::WikiPollReport;

#[derive(Debug, Deserialize, Serialize, PartialEq, sqlx::Type, Clone, JsonSchema, Default)]
#[sqlx(type_name = "TEXT")]
#[serde(rename_all = "snake_case")]
pub enum ModerationStatus {
    #[sqlx(rename = "accepted")]
    Accepted,
    #[sqlx(rename = "rejected")]
    Rejected,
    #[sqlx(rename = "pending")]
    #[default]
    Pending,
}

impl std::fmt::Display for ModerationStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = match self {
            ModerationStatus::Accepted => "accepted",
            ModerationStatus::Rejected => "rejected",
            ModerationStatus::Pending => "pending",
        };
        write!(f, "{}", value)
    }
}

impl TryFrom<i32> for ModerationStatus {
    type Error = WikiPollServiceError;
    fn try_from(value: i32) -> Result<Self, WikiPollServiceError> {
        match value {
            -1 => Ok(ModerationStatus::Rejected),
            1 => Ok(ModerationStatus::Accepted),
            0 => Ok(ModerationStatus::Pending),
            _ => Err(WikiPollServiceError::UnknownModerationStatus),
        }
    }
}

#[cfg(test)]
use mockall::automock;

#[async_trait]
#[cfg_attr(test, automock)]
pub trait WikiPollService: Send + Sync {
    async fn create_random_admin_user(&self) -> Result<(String, String), WikiPollServiceError>;

    async fn login(&self, login: &WikiPollLogin) -> Result<String, WikiPollServiceError>;

    async fn create_poll(&self, auth_cookies: &str) -> Result<String, WikiPollServiceError>;

    async fn post_seed_comment(
        &self,
        comment: &str,
        poll_id: &str,
        auth_cookies: &str,
    ) -> Result<String, WikiPollServiceError>;

    /// Post a host-authored statement, choosing whether it is a seed.
    /// `is_seed = true` matches `post_seed_comment`: the poll service
    /// auto-approves the statement. `is_seed = false` posts a genuine non-seed
    /// statement, which the poll service leaves pending until moderated. Returns
    /// the new statement id (`tid`) and the participant id (`pid`) the service
    /// assigned the author (the admin's participant slot).
    async fn post_statement(
        &self,
        comment: &str,
        poll_id: &str,
        is_seed: bool,
        auth_cookies: &str,
    ) -> Result<PostedStatement, WikiPollServiceError>;

    async fn get_comments(
        &self,
        poll_id: &str,
        auth_cookies: &str,
    ) -> Result<Vec<WikiPollComment>, WikiPollServiceError>;

    async fn get_xids(
        &self,
        poll_id: &str,
        auth_cookies: &str,
    ) -> Result<Vec<WikiPollXid>, WikiPollServiceError>;

    /// Number of votes a single participant has cast in a poll. Used to gate the
    /// participant "required votes" threshold on server data instead of a
    /// per-device local counter.
    async fn get_participant_vote_count(
        &self,
        poll_id: &str,
        pid: u32,
        auth_cookies: &str,
    ) -> Result<u32, WikiPollServiceError>;

    /// Report data for a poll, limited to the statements `scope` admits.
    async fn get_report_data(
        &self,
        poll_id: &str,
        scope: ReportScope,
    ) -> Result<WikiPollReport, WikiPollServiceError>;

    async fn moderate_comment(
        &self,
        poll_id: &str,
        tid: i32,
        decision: ModerationStatus,
        auth_cookies: &str,
    ) -> Result<(), WikiPollServiceError>;

    async fn delete_poll(
        &self,
        poll_id: &str,
        auth_cookies: &str,
    ) -> Result<WikiPoll, WikiPollServiceError>;

    async fn update_poll_config(
        &self,
        poll_id: &str,
        auth_cookies: &str,
        config: &WikiPollConfigUpdate,
    ) -> Result<WikiPoll, WikiPollServiceError>;
}

impl ModerationStatus {
    pub fn mod_value(self) -> i32 {
        match self {
            ModerationStatus::Accepted => 1,
            ModerationStatus::Rejected => -1,
            ModerationStatus::Pending => 0,
        }
    }

    pub fn active(self) -> bool {
        matches!(self, ModerationStatus::Accepted)
    }
}

/// Which statements a report covers. It should match what participants are shown, or the
/// report and the voting interface disagree about what is in the conversation. Rejected
/// statements are always left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportScope {
    /// For polls that only show participants statements a moderator has accepted.
    AcceptedOnly,
    /// For polls that show participants everything a moderator has not rejected.
    AcceptedAndPending,
}

impl ReportScope {
    pub fn includes(self, status: ModerationStatus) -> bool {
        match status {
            ModerationStatus::Accepted => true,
            ModerationStatus::Pending => self == ReportScope::AcceptedAndPending,
            ModerationStatus::Rejected => false,
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct WikiPollLogin {
    pub email: String,
    pub password: String,
}

#[derive(Deserialize, Serialize, Debug, Default)]
pub struct WikiPollComment {
    pub tid: u32,
    pub txt: String,
    pub is_seed: bool,
    pub is_meta: bool,
    pub lang: Option<String>,
    pub pid: u32,
    pub quote_src_url: Option<String>,
    pub created: String,
    #[serde(alias = "mod")]
    pub moderation: i32,
}

/// The result of posting a statement to a poll: the new statement id and the
/// participant id Polis attributed it to.
#[derive(Debug, Clone, Copy, Default)]
pub struct PostedStatement {
    pub tid: i32,
    pub pid: i32,
}

#[derive(Deserialize, Serialize, Debug, Default)]
pub struct WikiPollXid {
    pub pid: u32,
    pub xid: String,
}

#[derive(Deserialize, Serialize, Debug, Default, JsonSchema)]
pub struct WikiPoll {
    pub poll_id: String,
    pub is_active: Option<bool>,
}

/// Abstract, poll-provider-agnostic conversation-config update. Only the
/// `Some` fields are written through to the underlying poll.
#[derive(Deserialize, Serialize, Debug, Default)]
pub struct WikiPollConfigUpdate {
    pub is_active: Option<bool>,
    pub topic: Option<String>,
    pub description: Option<String>,
    pub strict_moderation: Option<bool>,
}

#[cfg(test)]
impl MockWikiPollService {
    pub fn base() -> MockWikiPollService {
        let mut wiki_poll_service = MockWikiPollService::new();

        wiki_poll_service
            .expect_create_random_admin_user()
            .returning(|| {
                Box::pin(async move {
                    Ok(("test_poll_user@mock.com".to_string(), "test_pw".to_string()))
                })
            });
        wiki_poll_service
            .expect_login()
            .returning(|_| Box::pin(async move { Ok("wiki_poll_auth_cookie".to_string()) }));
        wiki_poll_service
            .expect_create_poll()
            .returning(|_| Box::pin(async move { Ok("test_poll_id".to_string()) }));
        wiki_poll_service.expect_get_comments().returning(|_, _| {
            Box::pin(async move {
                Ok(vec![WikiPollComment {
                    ..Default::default()
                }])
            })
        });
        wiki_poll_service
            .expect_get_xids()
            .returning(|_, _| Box::pin(async move { Ok(vec![]) }));
        wiki_poll_service
            .expect_get_participant_vote_count()
            .returning(|_, _, _| Box::pin(async move { Ok(0) }));
        wiki_poll_service
            .expect_moderate_comment()
            .returning(|_, _, _, _| Box::pin(async move { Ok(()) }));
        wiki_poll_service
            .expect_post_statement()
            .returning(|_, _, _, _| Box::pin(async move { Ok(PostedStatement::default()) }));
        wiki_poll_service.expect_delete_poll().returning(|_, _| {
            Box::pin(async move {
                Ok(WikiPoll {
                    ..Default::default()
                })
            })
        });
        wiki_poll_service
            .expect_update_poll_config()
            .returning(|_, _, _| {
                Box::pin(async move {
                    Ok(WikiPoll {
                        ..Default::default()
                    })
                })
            });

        wiki_poll_service
    }
}
