use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use cookie::Cookie;
use hyper::StatusCode;
use moka::future::Cache;
use rand::Rng;
use rand::distributions::Alphanumeric;
use reqwest::Client;
use reqwest::header::{COOKIE, SET_COOKIE};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tracing::{info, instrument, warn};

use crate::tools::polis::PolisError;
use crate::wiki_poll_service::error::WikiPollServiceError;
use crate::wiki_poll_service::{
    ModerationStatus, PostedStatement, ReportScope, WikiPoll, WikiPollComment,
    WikiPollConfigUpdate, WikiPollLogin, WikiPollService, WikiPollXid,
};

// Raw Polis API response structures

#[derive(Deserialize, Debug)]
struct PolisCommentWithVoting {
    /// Polis statement id (Polis calls statements comments; `tid` is its name for their id).
    tid: u32,
    txt: String,
    #[serde(default)]
    agree_count: u32,
    #[serde(default)]
    disagree_count: u32,
    #[serde(default)]
    pass_count: u32,
    is_seed: bool,
    #[serde(rename = "mod")]
    moderation: f64,
}

/// The `math/pca2` response: Polis's opinion-group analysis (principal component analysis
/// of the vote matrix, groups, consensus, and each group's representative statements).
#[derive(Deserialize, Debug)]
struct PolisMathPca {
    /// Polis bumps this every time its math worker publishes a new result. Sent back on
    /// the next fetch so Polis can answer 304 instead of the full blob.
    #[serde(default)]
    math_tick: i64,
    tids: Vec<u32>,
    #[serde(rename = "group-votes")]
    group_votes: BTreeMap<String, GroupVoteData>,
    #[serde(rename = "group-aware-consensus")]
    group_aware_consensus: HashMap<String, f64>,
    pca: PcaData,
    #[serde(rename = "group-clusters")]
    group_clusters: Vec<GroupCluster>,
    repness: HashMap<String, Vec<RepnessEntry>>,
    #[serde(rename = "base-clusters")]
    base_clusters: BaseClusters,
}

#[derive(Deserialize, Debug)]
struct GroupVoteData {
    #[serde(rename = "n-members")]
    n_members: u64,
    votes: HashMap<String, VoteBreakdown>,
}

#[derive(Deserialize, Debug)]
struct VoteBreakdown {
    #[serde(rename = "A")]
    agrees: u32,
    #[serde(rename = "D")]
    disagrees: u32,
    #[serde(rename = "S")]
    saw: u32,
}

#[derive(Deserialize, Debug)]
struct PcaData {
    #[serde(rename = "comment-extremity")]
    comment_extremity: Vec<f64>,
}

#[derive(Deserialize, Debug)]
struct GroupCluster {
    /// Base-cluster ids, not participant ids. Resolve through `BaseClusters::pids_of`.
    members: Vec<u32>,
}

#[derive(Deserialize, Debug)]
struct RepnessEntry {
    tid: u32,
}

/// Polis first buckets participants into many small base clusters, then groups those.
/// Column-wise: `id[i]`, `members[i]` (participant ids), `x[i]` and `y[i]` describe one
/// base cluster.
#[derive(Deserialize, Debug)]
struct BaseClusters {
    #[serde(default)]
    id: Vec<u32>,
    members: Vec<Vec<u32>>,
    x: Vec<f64>,
    y: Vec<f64>,
}

impl BaseClusters {
    /// Participant ids in the given base clusters. Falls back to treating the id as an
    /// index when Polis sent no `id` column.
    fn pids_of(&self, base_cluster_ids: &[u32]) -> Vec<u32> {
        base_cluster_ids
            .iter()
            .filter_map(|&base_id| {
                let index = if self.id.is_empty() {
                    Some(base_id as usize)
                } else {
                    self.id.iter().position(|&id| id == base_id)
                };
                index.and_then(|index| self.members.get(index))
            })
            .flatten()
            .copied()
            .collect()
    }
}

pub struct PolisClient {
    client: reqwest::Client,
    base_url: String,
    /// Raw report inputs per poll id, served for `REPORT_FRESH_FOR` before a refetch.
    /// Every display and admin page polling the same poll shares one upstream fetch.
    report_cache: Cache<String, Arc<RawReport>>,
    /// The last pca2 result per poll id, kept beyond `report_cache`'s TTL so a refresh
    /// can send its `math_tick` and reuse it when Polis answers 304.
    math_memo: Cache<String, Arc<PolisMathPca>>,
}

/// How long a fetched report is served without going back to Polis. The room display
/// polls every 8 seconds and Polis recomputes on its own schedule, so anything in this
/// range costs nothing visible.
const REPORT_FRESH_FOR: Duration = Duration::from_secs(10);

/// Polls that nobody has asked about for this long drop their memoised pca2 result.
const MATH_MEMO_IDLE: Duration = Duration::from_secs(60 * 60);

/// Upper bound on cached polls; well above anything one deployment hosts.
const CACHE_CAPACITY: u64 = 1_000;

/// The two Polis responses a report is built from, cached together so the report is
/// consistent within one cache window.
struct RawReport {
    math: Arc<PolisMathPca>,
    comments: Vec<PolisCommentWithVoting>,
}

// Report data structures
#[derive(Serialize, Deserialize, Debug, JsonSchema)]
pub struct CommentReportData {
    pub tid: u32,
    pub text: String,
    pub overall_votes: VoteCounts,
    pub group_votes: Vec<GroupVoteCounts>,
    pub group_informed_consensus: Option<f64>,
    pub divisiveness: Option<f64>,
    pub is_seed: bool,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone)]
pub struct VoteCounts {
    pub agrees: u32,
    pub disagrees: u32,
    pub passes: u32,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone)]
pub struct GroupVoteCounts {
    pub group_id: u32,
    pub agrees: u32,
    pub disagrees: u32,
    pub passes: u32,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema)]
pub struct GroupReportData {
    pub group_id: u32,
    pub representative_comments: Vec<RepresentativeComment>,
    pub members: Vec<u32>, // pids
    pub total_members: u64,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema)]
pub struct RepresentativeComment {
    pub tid: u32,
    pub text: String,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema)]
pub struct ParticipantReportData {
    pub pid: u32,
    pub group_id: Option<u32>,
    pub pca_position: Option<PcaPosition>,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone)]
pub struct PcaPosition {
    pub x: f64,
    pub y: f64,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema)]
pub struct WikiPollReport {
    pub comments: Vec<CommentReportData>,
    pub groups: Vec<GroupReportData>,
    pub participants: Vec<ParticipantReportData>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct PolisComment {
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

#[derive(Deserialize, Serialize, Debug)]
pub struct PolisPoll {
    pub participant_count: Option<i32>,
    pub is_anon: Option<bool>,
    pub is_active: Option<bool>,
    pub is_draft: Option<bool>,
    pub is_public: Option<bool>,
    pub is_data_open: Option<bool>,
    pub profanity_filter: Option<bool>,
    pub spam_filter: Option<bool>,
    pub strict_moderation: Option<bool>,
    pub prioritize_seed: Option<bool>,
    pub conversation_id: String,
    pub is_mod: Option<bool>,
    pub created: String,
    pub modified: String,
}

impl From<PolisPoll> for WikiPoll {
    fn from(p: PolisPoll) -> Self {
        Self {
            poll_id: p.conversation_id,
            is_active: p.is_active,
        }
    }
}

#[derive(Deserialize, Serialize, Debug, Default)]
pub struct UpdatePollRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strict_moderation: Option<bool>,
}

impl PolisClient {
    pub fn new(base_url: &str) -> Self {
        let client = Client::new();
        Self {
            client,
            base_url: base_url.to_string(),
            report_cache: Cache::builder()
                .max_capacity(CACHE_CAPACITY)
                .time_to_live(REPORT_FRESH_FOR)
                .build(),
            math_memo: Cache::builder()
                .max_capacity(CACHE_CAPACITY)
                .time_to_idle(MATH_MEMO_IDLE)
                .build(),
        }
    }

    async fn get_comments_with_voting(
        &self,
        poll_id: &str,
    ) -> Result<Vec<PolisCommentWithVoting>, PolisError> {
        let url = format!(
            "https://{}/api/v3/comments?conversation_id={}&moderation=true&include_voting_patterns=true",
            self.base_url, poll_id
        );

        info!("Attempting to get comments at {url}");

        let response = self.client.get(&url).send().await.map_err(|e| {
            warn!("Failed to get comments: {e}");
            PolisError::FailedToGetComments(
                e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                format!("Failed to get comments: {e}"),
            )
        })?;

        let data = response
            .json::<Vec<PolisCommentWithVoting>>()
            .await
            .map_err(|e| {
                warn!("Failed to parse comments: {e}");
                PolisError::FailedToGetComments(
                    e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                    format!("Failed to parse comments: {e}"),
                )
            })?;

        Ok(data)
    }

    fn moderation_comments_request(
        &self,
        poll_id: &str,
        auth_cookies: &str,
    ) -> reqwest::RequestBuilder {
        let url = format!(
            "https://{}/api/v3/comments?conversation_id={poll_id}&moderation=true",
            self.base_url
        );
        self.client.get(url).header(COOKIE, auth_cookies)
    }

    pub async fn get_comments(
        &self,
        poll_id: &str,
        auth_cookies: &str,
    ) -> Result<Vec<PolisComment>, PolisError> {
        let comments: Vec<PolisComment> = self
            .moderation_comments_request(poll_id, auth_cookies)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .map_err(|e| {
                PolisError::FailedToGetComments(
                    e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                    e.to_string(),
                )
            })?;

        Ok(comments)
    }

    pub async fn update_poll(
        &self,
        poll_id: &str,
        auth_cookies: &str,
        params: &UpdatePollRequest,
    ) -> Result<PolisPoll, PolisError> {
        let url = format!(
            "https://{}/api/v3/conversations?conversation_id={}",
            self.base_url, poll_id,
        );

        let poll = self
            .client
            .put(url)
            .header(COOKIE, auth_cookies)
            .json(params)
            .send()
            .await
            .map_err(|e| {
                PolisError::FailedPollUpdate(
                    e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                    e.to_string(),
                )
            })?
            .json::<PolisPoll>()
            .await?;

        Ok(poll)
    }

    /// Fetches pca2, sending the memoised `math_tick` so Polis can answer 304 when its
    /// math has not moved. Polis keys conditional fetches on `math_tick` (or an
    /// `If-None-Match` carrying the same value); the older `lastVoteTimestamp` parameter
    /// is ignored.
    async fn get_math_pca(&self, poll_id: &str) -> Result<Arc<PolisMathPca>, PolisError> {
        let previous = self.math_memo.get(poll_id).await;
        let mut url = format!(
            "https://{}/api/v3/math/pca2?conversation_id={}",
            self.base_url, poll_id
        );
        if let Some(previous) = &previous {
            url.push_str(&format!("&math_tick={}", previous.math_tick));
        }

        let response = self.client.get(&url).send().await.map_err(|e| {
            warn!("Failed to get PCA data: {e}");
            PolisError::FailedToGetReport(
                e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                format!("Failed to get PCA data: {e}"),
            )
        })?;

        if response.status() == StatusCode::NOT_MODIFIED {
            return previous.ok_or_else(|| {
                // Polis also answers 304 for a conversation with no math result yet. This
                // used to fail parsing the empty body, so it keeps that status.
                PolisError::FailedToGetReport(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Polis has no PCA data for this conversation yet".to_string(),
                )
            });
        }

        let data = response.json::<PolisMathPca>().await.map_err(|e| {
            warn!("Failed to parse PCA data: {e:#?}");
            PolisError::FailedToGetReport(
                e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                format!("Failed to parse PCA data: {e}"),
            )
        })?;

        let data = Arc::new(data);
        self.math_memo
            .insert(poll_id.to_string(), Arc::clone(&data))
            .await;
        Ok(data)
    }

    async fn fetch_raw_report(&self, poll_id: &str) -> Result<Arc<RawReport>, PolisError> {
        let math = self.get_math_pca(poll_id).await?;
        let comments = self.get_comments_with_voting(poll_id).await?;
        Ok(Arc::new(RawReport { math, comments }))
    }

    fn transform_report_data(
        &self,
        math_pca: &PolisMathPca,
        comments_data: &[PolisCommentWithVoting],
        scope: ReportScope,
    ) -> Result<WikiPollReport, WikiPollServiceError> {
        // Create maps for easy lookup
        let mut comment_texts = HashMap::new();
        let mut comment_votes = HashMap::new();
        let mut comment_is_seed = HashMap::new();

        // Polis sends `mod` as a float holding -1, 0 or 1.
        let is_visible = |moderation: f64| {
            ModerationStatus::try_from(moderation as i32).is_ok_and(|status| scope.includes(status))
        };

        for comment in comments_data.iter() {
            if is_visible(comment.moderation) {
                comment_texts.insert(comment.tid, comment.txt.clone());
                comment_is_seed.insert(comment.tid, comment.is_seed);
                comment_votes.insert(
                    comment.tid,
                    VoteCounts {
                        agrees: comment.agree_count,
                        disagrees: comment.disagree_count,
                        passes: comment.pass_count,
                    },
                );
            }
        }

        // Build comments with vote counts
        let mut comments_report = Vec::new();
        for (idx, &tid) in math_pca.tids.iter().enumerate() {
            let text = comment_texts.get(&tid).cloned().unwrap_or_default();

            // Calculate group votes for this comment
            let mut group_votes_list = Vec::new();
            for (group_id_str, group_data) in math_pca.group_votes.iter() {
                if let Ok(group_id) = group_id_str.parse::<u32>()
                    && let Some(vote_breakdown) = group_data.votes.get(&tid.to_string())
                {
                    let passes = vote_breakdown
                        .saw
                        .saturating_sub(vote_breakdown.agrees)
                        .saturating_sub(vote_breakdown.disagrees);

                    group_votes_list.push(GroupVoteCounts {
                        group_id,
                        agrees: vote_breakdown.agrees,
                        disagrees: vote_breakdown.disagrees,
                        passes,
                    });
                }
            }

            let consensus = math_pca
                .group_aware_consensus
                .get(&tid.to_string())
                .copied();
            let divisiveness = math_pca.pca.comment_extremity.get(idx).copied();

            if let (Some(overall_votes), Some(is_seed)) =
                (comment_votes.get(&tid), comment_is_seed.get(&tid))
            {
                comments_report.push(CommentReportData {
                    tid,
                    text,
                    overall_votes: overall_votes.clone(),
                    group_votes: group_votes_list,
                    group_informed_consensus: consensus,
                    divisiveness,
                    is_seed: *is_seed,
                });
            }
        }

        // Build groups report
        let group_sizes: Vec<u64> = math_pca.group_votes.values().map(|g| g.n_members).collect();

        let mut groups_report = Vec::new();
        for (idx, cluster) in math_pca.group_clusters.iter().enumerate() {
            let group_id = idx as u32;

            // Polis picks representative statements from every statement it has votes on,
            // so drop the ones the scope leaves out of the main list.
            let representative_comments = math_pca
                .repness
                .get(&group_id.to_string())
                .map(|rep_entries| {
                    rep_entries
                        .iter()
                        .filter_map(|entry| {
                            comment_texts
                                .get(&entry.tid)
                                .map(|text| RepresentativeComment {
                                    tid: entry.tid,
                                    text: text.clone(),
                                })
                        })
                        .collect()
                })
                .unwrap_or_default();

            groups_report.push(GroupReportData {
                group_id,
                representative_comments,
                members: math_pca.base_clusters.pids_of(&cluster.members),
                total_members: *group_sizes.get(idx).unwrap_or(&0),
            });
        }

        // Build participants list with group membership
        let mut pid_to_group = HashMap::new();
        for (group_id, cluster) in math_pca.group_clusters.iter().enumerate() {
            for pid in math_pca.base_clusters.pids_of(&cluster.members) {
                pid_to_group.insert(pid, group_id as u32);
            }
        }

        // Build pid to PCA position mapping from base-clusters
        let mut pid_to_pca = HashMap::new();
        for (idx, member_cluster) in math_pca.base_clusters.members.iter().enumerate() {
            for &pid in member_cluster.iter() {
                if let (Some(&x), Some(&y)) = (
                    math_pca.base_clusters.x.get(idx),
                    math_pca.base_clusters.y.get(idx),
                ) {
                    pid_to_pca.insert(pid, PcaPosition { x, y });
                }
            }
        }

        // Create participant report entries
        let participants_report = pid_to_group
            .iter()
            .map(|(&pid, &group_id)| {
                let pca_position = pid_to_pca.get(&pid).cloned();
                ParticipantReportData {
                    pid,
                    group_id: Some(group_id),
                    pca_position,
                }
            })
            .collect();

        Ok(WikiPollReport {
            comments: comments_report,
            groups: groups_report,
            participants: participants_report,
        })
    }
}

#[async_trait]
impl WikiPollService for PolisClient {
    async fn create_random_admin_user(&self) -> Result<(String, String), WikiPollServiceError> {
        let username: String = rand::thread_rng()
            .sample_iter(&Alphanumeric)
            .take(10)
            .map(char::from)
            .collect();

        let email = format!("{username}@comhairle.com");

        let password: String = rand::thread_rng()
            .sample_iter(&Alphanumeric)
            .take(10)
            .map(char::from)
            .collect();

        let new_user = NewAdminUser {
            hname: username.clone(),
            password: password.clone(),
            password2: password,
            email,
            gatekeeper_tos_privacy: true,
        };

        let _res = self
            .client
            .post(format!("https://{}/api/v3/auth/new", self.base_url))
            .json(&new_user)
            .send()
            .await
            .map_err(|e| {
                warn!("{e}");
                PolisError::FailedToCreateNewAdminUser(
                    e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                )
            })?
            .text()
            .await
            .map_err(|e| {
                warn!("{e}");
                PolisError::FailedToCreateNewAdminUser(
                    e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                )
            })?;

        Ok((new_user.email, new_user.password))
    }

    /// Authenticates with the Polis API and returns the session cookies required
    /// for subsequent admin requests.
    ///
    /// The `Set-Cookie` headers returned by the login response are parsed and
    /// reformatted into a single `Cookie` header value, stripping attributes
    /// such as `Max-Age`, `Domain`, and `Expires` which are only valid in
    /// server responses.
    ///
    /// # Example
    ///
    /// Given login response headers:
    /// ```text
    /// set-cookie: token2=abcd; Max-Age=31536000; Domain=...
    /// set-cookie: uid2=abcd; Max-Age=31536000; Domain=...
    /// set-cookie: e=1; Max-Age=31536000; Domain=...
    /// ```
    ///
    /// The returned string will be:
    /// ```text
    /// token2=abcd; uid2=abcd; e=1
    /// ```
    async fn login(&self, login: &WikiPollLogin) -> Result<String, WikiPollServiceError> {
        let url = format!("https://{}/api/v3/auth/login", self.base_url);
        let resp = self
            .client
            .post(url)
            .json(&login)
            .send()
            .await
            .map_err(|err| {
                PolisError::FailedToLogin(err.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
            })?;

        let cookies = resp
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|v| Cookie::parse(v).ok())
            .map(|c| format!("{}={}", c.name(), c.value()))
            .collect::<Vec<_>>()
            .join("; ");

        let _ = resp.json::<LoginResp>().await.map_err(|err| {
            PolisError::FailedToLogin(err.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        })?;

        Ok(cookies)
    }

    async fn create_poll(&self, auth_cookies: &str) -> Result<String, WikiPollServiceError> {
        let new_poll = self
            .client
            .post(format!("https://{}/api/v3/conversations", self.base_url))
            .header(COOKIE, auth_cookies)
            .send()
            .await
            .map_err(|e| {
                warn!("Failed to create new poll: {e:#?}");
                PolisError::FailedToCreateNewPoll(
                    e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                )
            })?
            .json::<NewPollResp>()
            .await
            .map_err(|e| {
                warn!("Failed to create new poll: {e:#?}");
                PolisError::FailedToCreateNewPoll(
                    e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                )
            })?;
        Ok(new_poll.conversation_id.to_owned())
    }

    async fn delete_poll(
        &self,
        poll_id: &str,
        auth_cookies: &str,
    ) -> Result<WikiPoll, WikiPollServiceError> {
        let poll = self
            .update_poll(
                poll_id,
                auth_cookies,
                &UpdatePollRequest {
                    is_active: Some(false),
                    ..Default::default()
                },
            )
            .await?;

        Ok(poll.into())
    }

    async fn update_poll_config(
        &self,
        poll_id: &str,
        auth_cookies: &str,
        config: &WikiPollConfigUpdate,
    ) -> Result<WikiPoll, WikiPollServiceError> {
        let poll = self
            .update_poll(
                poll_id,
                auth_cookies,
                &UpdatePollRequest {
                    is_active: config.is_active,
                    topic: config.topic.clone(),
                    description: config.description.clone(),
                    strict_moderation: config.strict_moderation,
                },
            )
            .await?;

        Ok(poll.into())
    }

    #[instrument(err(Debug), skip(self))]
    async fn post_seed_comment(
        &self,
        comment: &str,
        poll_id: &str,
        auth_cookies: &str,
    ) -> Result<String, WikiPollServiceError> {
        let posted = self
            .post_statement(comment, poll_id, true, auth_cookies)
            .await?;
        Ok(posted.tid.to_string())
    }

    #[instrument(err(Debug), skip(self))]
    async fn post_statement(
        &self,
        comment: &str,
        poll_id: &str,
        is_seed: bool,
        auth_cookies: &str,
    ) -> Result<PostedStatement, WikiPollServiceError> {
        let post_json = json!({
            "txt": comment,
            "pid": "mypid",
            "conversation_id": poll_id,
            "is_seed": is_seed,
        });

        let resp = self
            .client
            .post(format!("https://{}/api/v3/comments", self.base_url))
            .header(COOKIE, auth_cookies)
            .json(&post_json)
            .send()
            .await
            .map_err(|e| {
                PolisError::FailedToPostSeedComment(
                    e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                    e.to_string(),
                )
            })?
            .json::<PolisCommentCreateResponse>()
            .await
            .map_err(|e| {
                PolisError::FailedToPostSeedComment(
                    e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                    e.to_string(),
                )
            })?;

        Ok(PostedStatement {
            tid: resp.tid,
            pid: resp.current_pid,
        })
    }

    async fn get_comments(
        &self,
        poll_id: &str,
        auth_cookies: &str,
    ) -> Result<Vec<WikiPollComment>, WikiPollServiceError> {
        let comments: Vec<WikiPollComment> = self
            .moderation_comments_request(poll_id, auth_cookies)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .map_err(|e| {
                PolisError::FailedToGetComments(
                    e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                    e.to_string(),
                )
            })?;

        Ok(comments)
    }

    async fn get_xids(
        &self,
        poll_id: &str,
        auth_cookies: &str,
    ) -> Result<Vec<WikiPollXid>, WikiPollServiceError> {
        let url = format!(
            "https://{}/api/v3/xids?conversation_id={poll_id}",
            self.base_url
        );

        info!("attempting to get xids at {url}");

        let xids: Vec<WikiPollXid> = self
            .client
            .get(url)
            .header(COOKIE, auth_cookies)
            .send()
            .await?
            .json()
            .await
            .map_err(|e| {
                PolisError::FailedToGetXIDs(
                    e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                    e.to_string(),
                )
            })?;

        Ok(xids)
    }

    #[instrument(err(Debug), skip(self, auth_cookies))]
    async fn get_participant_vote_count(
        &self,
        poll_id: &str,
        pid: u32,
        auth_cookies: &str,
    ) -> Result<u32, WikiPollServiceError> {
        let url = format!(
            "https://{}/api/v3/votes?conversation_id={poll_id}&pid={pid}",
            self.base_url
        );

        // Polis returns one object per vote. We only need the tally, so parse
        // loosely and count rather than modelling every vote field.
        let votes: Vec<serde_json::Value> = self
            .client
            .get(url)
            .header(COOKIE, auth_cookies)
            .send()
            .await?
            .json()
            .await
            .map_err(|e| PolisError::FailedToGetVotes(e.to_string()))?;

        Ok(votes.len() as u32)
    }

    async fn get_report_data(
        &self,
        poll_id: &str,
        scope: ReportScope,
    ) -> Result<WikiPollReport, WikiPollServiceError> {
        // Concurrent misses for the same poll wait on one fetch instead of each going
        // to Polis; that is what keeps upstream load flat as screens are added.
        let raw = self
            .report_cache
            .try_get_with(poll_id.to_string(), self.fetch_raw_report(poll_id))
            .await
            .map_err(|e: Arc<PolisError>| {
                // The error is shared between waiting callers, so it is copied, keeping
                // the status the failed fetch would have returned on its own.
                PolisError::FailedToGetReport(e.as_ref().into(), e.to_string())
            })?;

        // The scope is applied per request so one cache entry serves both scopes.
        self.transform_report_data(&raw.math, &raw.comments, scope)
    }

    #[instrument(err(Debug), skip(self, auth_cookies))]
    async fn moderate_comment(
        &self,
        poll_id: &str,
        tid: i32,
        decision: ModerationStatus,
        auth_cookies: &str,
    ) -> Result<(), WikiPollServiceError> {
        let body = json!({
            "conversation_id": poll_id,
            "tid": tid,
            "active": decision.clone().active(),
            "mod": decision.mod_value(),
            "is_meta": false,
            "velocity": 1,
        });

        let resp = self
            .client
            .put(format!("https://{}/api/v3/comments", self.base_url))
            .header(COOKIE, auth_cookies)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                PolisError::FailedToModerateComment(
                    e.status().unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                    e.to_string(),
                )
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(PolisError::FailedToModerateComment(
                status,
                format!("polis returned {status}: {text}"),
            )
            .into());
        }

        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
struct NewAdminUser {
    pub hname: String,
    pub password: String,
    pub password2: String,
    pub email: String,
    #[serde(rename = "gatekeeperTosPrivacy")]
    pub gatekeeper_tos_privacy: bool,
}

#[derive(Deserialize, Serialize, Debug)]
struct NewPollResp {
    conversation_id: String,
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PolisCommentCreateResponse {
    tid: i32,
    current_pid: i32,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct LoginResp {
    pub uid: u32,
    pub email: String,
    pub token: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wiki_poll_service::polis_service::PolisClient;

    #[test]
    fn moderation_comments_request_includes_admin_session() -> Result<(), Box<dyn std::error::Error>>
    {
        let client = PolisClient::new("polis.example.test");
        let request = client
            .moderation_comments_request("poll-id", "uid2=4; token2=secret")
            .build()?;

        assert_eq!(
            request.url().as_str(),
            "https://polis.example.test/api/v3/comments?conversation_id=poll-id&moderation=true"
        );
        assert_eq!(request.headers()[COOKIE], "uid2=4; token2=secret");
        Ok(())
    }

    #[tokio::test]
    #[ignore]
    async fn login() -> Result<(), Box<dyn std::error::Error>> {
        let client = PolisClient::new("polis.comhairle.scot");
        let login = WikiPollLogin {
            email: "".into(),    // Insert local values
            password: "".into(), // Insert local values
        };
        client.login(&login).await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore]
    async fn create_poll() -> Result<(), Box<dyn std::error::Error>> {
        let client = PolisClient::new("polis.comhairle.scot");

        let login = WikiPollLogin {
            email: "".into(),    // Insert local values
            password: "".into(), // Insert local values
        };
        let cookies = client.login(&login).await?;

        let _result = client.create_poll(&cookies).await?;

        Ok(())
    }

    #[tokio::test]
    #[ignore]
    async fn sign_up_and_create_poll() -> Result<(), Box<dyn std::error::Error>> {
        let client = PolisClient::new("polis.comhairle.scot");
        let (email, password) = client.create_random_admin_user().await?;

        let login = WikiPollLogin { email, password };

        let cookies = client.login(&login).await?;

        let _resp = client.create_poll(&cookies).await?;

        Ok(())
    }

    #[tokio::test]
    #[ignore]
    async fn post_seed_comment() -> Result<(), Box<dyn std::error::Error>> {
        let client = PolisClient::new("polis.comhairle.scot");
        let (email, password) = client.create_random_admin_user().await?;

        let login = WikiPollLogin { email, password };

        let cookies = client.login(&login).await?;

        let poll_id = client.create_poll(&cookies).await?;

        let _response = client
            .post_seed_comment("test_seed_comment", &poll_id, &cookies)
            .await?;

        Ok(())
    }

    #[tokio::test]
    #[ignore]
    async fn get_comments() -> Result<(), Box<dyn std::error::Error>> {
        let client = PolisClient::new("polis.comhairle.scot");
        let (email, password) = client.create_random_admin_user().await?;

        let login = WikiPollLogin { email, password };

        let cookies = client.login(&login).await?;

        let poll_id = client.create_poll(&cookies).await?;

        client
            .post_seed_comment("test_seed_comment_1", &poll_id, &cookies)
            .await?;
        client
            .post_seed_comment("test_seed_comment_2", &poll_id, &cookies)
            .await?;

        let _comments = client.get_comments(&poll_id, &cookies).await?;

        Ok(())
    }

    #[tokio::test]
    #[ignore]
    async fn should_update_poll() -> Result<(), Box<dyn std::error::Error>> {
        let client = PolisClient::new("polis.comhairle.scot");

        let login = WikiPollLogin {
            email: "".into(),    // Insert local values
            password: "".into(), // Insert local values
        };
        let cookies = client.login(&login).await?;

        let poll = client
            .update_poll(
                "", // Insert local values
                &cookies,
                &UpdatePollRequest {
                    is_active: Some(false),
                    ..Default::default()
                },
            )
            .await?;

        assert!(!poll.is_active.unwrap(), "should be false");

        let poll = client
            .update_poll(
                "", // Insert local values
                &cookies,
                &UpdatePollRequest {
                    is_active: Some(true),
                    ..Default::default()
                },
            )
            .await?;

        assert!(poll.is_active.unwrap(), "should be true");

        Ok(())
    }

    fn comment(tid: u32, moderation: f64) -> PolisCommentWithVoting {
        PolisCommentWithVoting {
            tid,
            txt: format!("statement {tid}"),
            agree_count: 1,
            disagree_count: 0,
            pass_count: 0,
            is_seed: false,
            moderation,
        }
    }

    fn math_for(tids: Vec<u32>) -> PolisMathPca {
        PolisMathPca {
            math_tick: 0,
            tids: tids.clone(),
            group_votes: BTreeMap::new(),
            group_aware_consensus: HashMap::new(),
            pca: PcaData {
                comment_extremity: tids.iter().map(|_| 0.5).collect(),
            },
            group_clusters: Vec::new(),
            repness: HashMap::new(),
            base_clusters: BaseClusters {
                id: Vec::new(),
                members: Vec::new(),
                x: Vec::new(),
                y: Vec::new(),
            },
        }
    }

    /// One accepted, one pending, one rejected, all three placed by the math.
    fn reported_tids(scope: ReportScope) -> Vec<u32> {
        let client = PolisClient::new("polis.comhairle.scot");
        let report = client
            .transform_report_data(
                &math_for(vec![1, 2, 3]),
                &[comment(1, 1.0), comment(2, 0.0), comment(3, -1.0)],
                scope,
            )
            .expect("transform should succeed");
        report.comments.iter().map(|c| c.tid).collect()
    }

    #[test]
    fn strict_moderation_reports_accepted_statements_only() {
        assert_eq!(reported_tids(ReportScope::AcceptedOnly), vec![1]);
    }

    #[test]
    fn open_moderation_reports_pending_statements_too() {
        assert_eq!(reported_tids(ReportScope::AcceptedAndPending), vec![1, 2]);
    }

    /// Group 0's representatives are one accepted, one pending and one rejected statement.
    fn representative_tids(scope: ReportScope) -> Vec<u32> {
        let mut math = math_for(vec![1, 2, 3]);
        math.group_clusters = vec![GroupCluster { members: vec![] }];
        math.repness = HashMap::from([(
            "0".to_string(),
            vec![
                RepnessEntry { tid: 1 },
                RepnessEntry { tid: 2 },
                RepnessEntry { tid: 3 },
            ],
        )]);
        let report = PolisClient::new("polis.comhairle.scot")
            .transform_report_data(
                &math,
                &[comment(1, 1.0), comment(2, 0.0), comment(3, -1.0)],
                scope,
            )
            .expect("transform should succeed");
        report.groups[0]
            .representative_comments
            .iter()
            .map(|c| c.tid)
            .collect()
    }

    #[test]
    fn representative_statements_follow_the_report_scope() {
        assert_eq!(representative_tids(ReportScope::AcceptedOnly), vec![1]);
        assert_eq!(
            representative_tids(ReportScope::AcceptedAndPending),
            vec![1, 2]
        );
    }

    #[test]
    fn group_membership_resolves_base_clusters_to_participants() {
        let mut math = math_for(vec![1]);
        math.base_clusters = BaseClusters {
            id: vec![10, 11, 12],
            members: vec![vec![1, 2], vec![3], vec![4, 5]],
            x: vec![0.0, 0.1, 0.2],
            y: vec![0.0, 0.1, 0.2],
        };
        math.group_clusters = vec![
            GroupCluster {
                members: vec![10, 12],
            },
            GroupCluster { members: vec![11] },
        ];

        let report = PolisClient::new("polis.comhairle.scot")
            .transform_report_data(&math, &[comment(1, 1.0)], ReportScope::AcceptedOnly)
            .expect("transform should succeed");

        assert_eq!(report.groups[0].members, vec![1, 2, 4, 5]);
        assert_eq!(report.groups[1].members, vec![3]);
        let group_of = |pid: u32| {
            report
                .participants
                .iter()
                .find(|p| p.pid == pid)
                .and_then(|p| p.group_id)
        };
        assert_eq!(group_of(4), Some(0));
        assert_eq!(group_of(3), Some(1));
    }
}
