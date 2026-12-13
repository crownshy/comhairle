use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use sea_query::{
    Expr, JoinType, Keyword, OnConflict, PostgresQueryBuilder, Query, SelectStatement, SimpleExpr,
    enum_def,
};
use sea_query_binder::SqlxBinder;
use serde::{Deserialize, Serialize};
use sqlx::prelude::FromRow;
use sqlx::{PgConnection, PgPool, query_as_with};
use tracing::instrument;
use uuid::Uuid;

use crate::error::ComhairleError;
use crate::models::SqlxResultExt;
use crate::models::pagination::{Order, PageOptions, PaginatedResults};
use crate::models::workflow_step::WorkflowStepIden;

/// Most inactive seconds a pause can subtract. The browser only reports idle
/// once idle logic has waited out its timeouts so the idle period should be
/// subtracted.
const MAX_INACTIVE_SECONDS: i32 = 90;

/// One participant's activity on one workflow step. There is a single row per participant
/// and step, however many times they visit it. Whether the step is done lives in
/// `user_progress`, not here.
#[derive(Debug, Deserialize, Serialize, FromRow, Clone, JsonSchema)]
#[enum_def(table_name = "user_activity")]
pub struct UserActivity {
    pub id: Uuid,
    pub user_id: Uuid,
    pub workflow_step_id: Uuid,
    /// When the participant first opened the step.
    pub started_at: DateTime<Utc>,
    /// When the row was last closed. Null while the participant is on the step.
    pub ended_at: Option<DateTime<Utc>>,
    /// Why the row was last closed. Null while it is open.
    pub end_reason: Option<EndReason>,
    /// Active time across every visit
    pub active_seconds: i32,
    /// When `is_active` last changed: the start of the current stretch while
    /// active or when the participant went idle of left.
    pub activity_changed_at: DateTime<Utc>,
    /// Whether the participant is currently active. False once paused or closed.
    pub is_active: bool,
    /// Visits to the step. Only returning after "finishing" it counts as a new session.
    pub sessions: i32,
}

const DEFAULT_COLUMNS: [UserActivityIden; 10] = [
    UserActivityIden::Id,
    UserActivityIden::UserId,
    UserActivityIden::WorkflowStepId,
    UserActivityIden::StartedAt,
    UserActivityIden::EndedAt,
    UserActivityIden::ActiveSeconds,
    UserActivityIden::ActivityChangedAt,
    UserActivityIden::IsActive,
    UserActivityIden::Sessions,
    UserActivityIden::EndReason,
];

#[derive(PartialEq, Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, sqlx::Type)]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    IdleTimeout,
    Navigation,
    Finished,
    Disconnected,
}

impl From<EndReason> for sea_query::Value {
    fn from(value: EndReason) -> Self {
        sea_query::Value::String(Some(Box::new(value.to_string())))
    }
}

impl std::fmt::Display for EndReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = match self {
            EndReason::IdleTimeout => "idle_timeout",
            EndReason::Navigation => "navigation",
            EndReason::Finished => "finished",
            EndReason::Disconnected => "disconnected",
        };
        write!(f, "{}", value)
    }
}

impl TryFrom<&str> for EndReason {
    type Error = ComhairleError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "idle_timeout" => Ok(EndReason::IdleTimeout),
            "navigation" => Ok(EndReason::Navigation),
            "finished" => Ok(EndReason::Finished),
            "disconnected" => Ok(EndReason::Disconnected),
            _ => Err(ComhairleError::BadRequest("invalid end_reason".to_string())),
        }
    }
}

/// Records that a participant opened a step, creating their row on the first visit.
///
/// On a later visit the existing row is reopened. `sessions` only goes up if the row had been
/// "finished", so a reconnect, return after navigation away or a second tab during
/// an open visit doesn't count as a return.
///
/// Also used to resume after [`pause`]: a paused row starts a new active stretch,
/// while an already active one keeps its stretch so a reconnect doesn't lose the
/// time so far.
#[instrument(err(Debug), skip(db))]
pub async fn start(
    db: &mut PgConnection,
    user_id: Uuid,
    workflow_step_id: Uuid,
) -> Result<UserActivity, ComhairleError> {
    let columns = vec![UserActivityIden::UserId, UserActivityIden::WorkflowStepId];
    let values = vec![user_id.into(), workflow_step_id.into()];

    // Qualified with the table: inside ON CONFLICT a bare column name is ambiguous between
    // the existing row and the proposed one, and Postgres rejects the query.
    let existing = |column| Expr::col((UserActivityIden::Table, column));
    let returned_after_finishing = Expr::case(
        existing(UserActivityIden::EndedAt)
            .is_not_null()
            .and(existing(UserActivityIden::EndReason).eq(EndReason::Finished.to_string())),
        1,
    )
    .finally(0);

    let (sql, values) = Query::insert()
        .into_table(UserActivityIden::Table)
        .columns(columns)
        .values(values)?
        .on_conflict(
            OnConflict::columns([UserActivityIden::UserId, UserActivityIden::WorkflowStepId])
                .value(
                    UserActivityIden::Sessions,
                    existing(UserActivityIden::Sessions).add(returned_after_finishing),
                )
                .value(UserActivityIden::EndedAt, Keyword::Null)
                .value(UserActivityIden::EndReason, Keyword::Null)
                .value(
                    UserActivityIden::ActivityChangedAt,
                    Expr::case(
                        existing(UserActivityIden::IsActive).eq(true),
                        existing(UserActivityIden::ActivityChangedAt),
                    )
                    .finally(Expr::current_timestamp()),
                )
                .value(UserActivityIden::IsActive, true)
                .to_owned(),
        )
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let activity = query_as_with(&sql, values)
        .fetch_one(&mut *db)
        .await
        .resolve_db_err("User Activity")?;

    Ok(activity)
}

/// Ends the current active stretch when the participant goes idle or hides the tab,
/// adding it to `active_seconds`.
///
/// `inactive_seconds` is how long they had already been idle when the browser
/// noticed, and is left out of the stretch. It's clamped to `0..=MAX_INACTIVE_SECONDS`.
/// Only an active, open row is paused, so a repeated idle message adds nothing
/// and returns `None`. [`start`] resumes.
#[instrument(err(Debug), skip(db))]
pub async fn pause(
    db: &mut PgConnection,
    user_id: Uuid,
    workflow_step_id: Uuid,
    inactive_seconds: i32,
) -> Result<Option<UserActivity>, ComhairleError> {
    let inactive_seconds = inactive_seconds.clamp(0, MAX_INACTIVE_SECONDS);

    let (sql, values) = Query::update()
        .table(UserActivityIden::Table)
        .values([
            (
                UserActivityIden::ActiveSeconds,
                Expr::cust_with_values(
                    "active_seconds + GREATEST(0, EXTRACT(EPOCH FROM now() - activity_changed_at)::int - $1)",
                    [inactive_seconds]
                )
            ),
            (
                UserActivityIden::ActivityChangedAt,
                Expr::cust_with_values(
                    "GREATEST(activity_changed_at, now() - make_interval(secs => $1))", [inactive_seconds]
                )
            ),
            (UserActivityIden::IsActive, false.into()),
        ])
        .and_where(Expr::col(UserActivityIden::UserId).eq(user_id))
        .and_where(Expr::col(UserActivityIden::WorkflowStepId).eq(workflow_step_id))
        .and_where(Expr::col(UserActivityIden::IsActive).eq(true))
        .and_where(Expr::col(UserActivityIden::EndedAt).is_null())
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let activity = query_as_with(&sql, values)
        .fetch_optional(&mut *db)
        .await
        .resolve_db_err("User Activity")?;

    Ok(activity)
}

/// Closes a user activity record with an `end_reason`.
///
/// Only an open row is closed: when finishing, the idle sweeper and a disconnect
/// race, the first reason wins and the rest return `None`, preventing cases
/// where a user finishes a step then closes their browser tab resulting in
/// `EndReason::Finished` being overwritten by `EndReason::Disconnected`.
#[instrument(err(Debug), skip(db))]
pub async fn close(
    db: &mut PgConnection,
    user_id: Uuid,
    workflow_step_id: Uuid,
    end_reason: EndReason,
) -> Result<Option<UserActivity>, ComhairleError> {
    let now = Utc::now();

    let (sql, values) = Query::update()
        .table(UserActivityIden::Table)
        .values([
            (
                UserActivityIden::ActiveSeconds,
                Expr::cust_with_values(
                    "active_seconds + CASE \
                        WHEN is_active \
                        THEN GREATEST(0, EXTRACT(EPOCH FROM $1 - activity_changed_at)::int) \
                        ELSE 0 \
                        END",
                    [now],
                ),
            ),
            (
                UserActivityIden::ActivityChangedAt,
                Expr::cust_with_values(
                    "CASE WHEN is_active THEN $1 ELSE activity_changed_at END",
                    [now],
                ),
            ),
            (UserActivityIden::EndedAt, now.into()),
            (UserActivityIden::EndReason, end_reason.into()),
            (UserActivityIden::IsActive, false.into()),
        ])
        .and_where(Expr::col(UserActivityIden::UserId).eq(user_id))
        .and_where(Expr::col(UserActivityIden::WorkflowStepId).eq(workflow_step_id))
        .and_where(Expr::col(UserActivityIden::EndedAt).is_null())
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let activity = query_as_with(&sql, values)
        .fetch_optional(&mut *db)
        .await
        .resolve_db_err("User Activity")?;

    Ok(activity)
}

#[instrument(err(Debug), skip(db))]
pub async fn get_by_id(db: &mut PgConnection, id: Uuid) -> Result<UserActivity, ComhairleError> {
    let (sql, values) = Query::select()
        .columns(DEFAULT_COLUMNS)
        .from(UserActivityIden::Table)
        .and_where(Expr::col(UserActivityIden::Id).eq(id))
        .build_sqlx(PostgresQueryBuilder);

    let activity = query_as_with(&sql, values)
        .fetch_one(&mut *db)
        .await
        .resolve_db_err("User Activity")?;

    Ok(activity)
}

#[instrument(err(Debug), skip(db))]
pub async fn get_for_user_step(
    db: &mut PgConnection,
    user_id: Uuid,
    workflow_step_id: Uuid,
) -> Result<UserActivity, ComhairleError> {
    let (sql, values) = Query::select()
        .columns(DEFAULT_COLUMNS)
        .from(UserActivityIden::Table)
        .and_where(Expr::col(UserActivityIden::UserId).eq(user_id))
        .and_where(Expr::col(UserActivityIden::WorkflowStepId).eq(workflow_step_id))
        .build_sqlx(PostgresQueryBuilder);

    let activity = query_as_with(&sql, values)
        .fetch_one(&mut *db)
        .await
        .resolve_db_err("User Activity")?;

    Ok(activity)
}

#[derive(Deserialize, Debug, Default, JsonSchema)]
pub struct UserActivityFilterOptions {
    pub workflow_step_id: Option<Uuid>,
    pub end_reason: Option<EndReason>,
    pub activity_changed_before: Option<DateTime<Utc>>,
    pub activity_changed_after: Option<DateTime<Utc>>,
}

impl UserActivityFilterOptions {
    fn apply(&self, mut query: SelectStatement) -> SelectStatement {
        if let Some(value) = self.workflow_step_id {
            query = query
                .and_where(
                    Expr::col((UserActivityIden::Table, UserActivityIden::WorkflowStepId))
                        .eq(value),
                )
                .to_owned();
        }
        if let Some(value) = self.end_reason {
            query = query
                .and_where(
                    Expr::col((UserActivityIden::Table, UserActivityIden::EndReason)).eq(value),
                )
                .to_owned();
        }
        if let Some(value) = self.activity_changed_before {
            query = query
                .and_where(
                    Expr::col((UserActivityIden::Table, UserActivityIden::ActivityChangedAt)).lte(
                        SimpleExpr::Value(sea_query::Value::ChronoDateTime(Some(Box::new(
                            value.naive_utc(),
                        )))),
                    ),
                )
                .to_owned();
        }
        if let Some(value) = self.activity_changed_after {
            query = query
                .and_where(
                    Expr::col((UserActivityIden::Table, UserActivityIden::ActivityChangedAt)).gte(
                        SimpleExpr::Value(sea_query::Value::ChronoDateTime(Some(Box::new(
                            value.naive_utc(),
                        )))),
                    ),
                )
                .to_owned();
        }

        query
    }
}

#[derive(Deserialize, Debug, Default, JsonSchema)]
pub struct UserActivityOrderOptions {
    pub started_at: Option<Order>,
    pub activity_changed_at: Option<Order>,
    pub active_seconds: Option<Order>,
    pub user_id: Option<Order>,
}

impl UserActivityOrderOptions {
    fn apply(&self, mut query: SelectStatement) -> SelectStatement {
        if let Some(order) = &self.started_at {
            query = query
                .order_by(
                    (UserActivityIden::Table, UserActivityIden::StartedAt),
                    order.into(),
                )
                .to_owned();
        }
        if let Some(order) = &self.activity_changed_at {
            query = query
                .order_by(
                    (UserActivityIden::Table, UserActivityIden::ActivityChangedAt),
                    order.into(),
                )
                .to_owned();
        }
        if let Some(order) = &self.active_seconds {
            query = query
                .order_by(
                    (UserActivityIden::Table, UserActivityIden::ActiveSeconds),
                    order.into(),
                )
                .to_owned();
        }
        if let Some(order) = &self.user_id {
            query = query
                .order_by(
                    (UserActivityIden::Table, UserActivityIden::UserId),
                    order.into(),
                )
                .to_owned();
        }

        query
    }
}

#[instrument(err(Debug), skip(db))]
pub async fn list_for_user(
    db: &PgPool,
    user_id: Uuid,
    page_options: PageOptions,
    filter_options: UserActivityFilterOptions,
    order_options: UserActivityOrderOptions,
) -> Result<PaginatedResults<UserActivity>, ComhairleError> {
    let query = Query::select()
        .from(UserActivityIden::Table)
        .columns(DEFAULT_COLUMNS)
        .and_where(Expr::col(UserActivityIden::UserId).eq(user_id))
        .to_owned();

    let query = filter_options.apply(query);
    let query = order_options.apply(query);

    let activity = page_options.fetch_paginated_results(db, query).await?;

    Ok(activity)
}

#[instrument(err(Debug), skip(db))]
pub async fn list_for_workflow(
    db: &PgPool,
    workflow_id: Uuid,
    page_options: PageOptions,
    filter_options: UserActivityFilterOptions,
    order_options: UserActivityOrderOptions,
) -> Result<PaginatedResults<UserActivity>, ComhairleError> {
    let query = Query::select()
        .columns(DEFAULT_COLUMNS.map(|c| (UserActivityIden::Table, c)))
        .from(UserActivityIden::Table)
        .join(
            JoinType::InnerJoin,
            WorkflowStepIden::Table,
            Expr::col((UserActivityIden::Table, UserActivityIden::WorkflowStepId))
                .equals((WorkflowStepIden::Table, WorkflowStepIden::Id)),
        )
        .and_where(
            Expr::col((WorkflowStepIden::Table, WorkflowStepIden::WorkflowId)).eq(workflow_id),
        )
        .to_owned();

    let query = filter_options.apply(query);
    let query = order_options.apply(query);

    let results = page_options.fetch_paginated_results(db, query).await?;

    Ok(results)
}

/// Step starts in one hour of one weekday, on the clock of the requested time zone.
/// `weekday` is ISO: 1 is Monday, 7 is Sunday. Hours with no starts are not returned.
#[derive(Serialize, Debug, JsonSchema, FromRow, PartialEq)]
pub struct StepStartsByHour {
    pub weekday: i32,
    pub hour: i32,
    pub count: i32,
}

#[instrument(err(Debug), skip(db))]
pub async fn starts_by_hour(
    db: &PgPool,
    workflow_id: Uuid,
    since: Option<DateTime<Utc>>,
    time_zone: chrono_tz::Tz,
) -> Result<Vec<StepStartsByHour>, ComhairleError> {
    let counts = sqlx::query_as::<_, StepStartsByHour>(
        r#"
        SELECT EXTRACT(ISODOW FROM ua.started_at AT TIME ZONE $3)::int AS weekday,
               EXTRACT(HOUR FROM ua.started_at AT TIME ZONE $3)::int AS hour,
               COUNT(*)::int AS count
        FROM user_activity ua
        JOIN workflow_step ws ON ws.id = ua.workflow_step_id
        WHERE ws.workflow_id = $1
            AND ua.started_at >= COALESCE($2, '-infinity'::timestamptz)
        GROUP BY 1, 2
        ORDER BY 1, 2
    "#,
    )
    .bind(workflow_id)
    .bind(since)
    .bind(time_zone.name())
    .fetch_all(db)
    .await?;

    Ok(counts)
}

#[instrument(err(Debug), skip(db))]
pub async fn delete(db: &mut PgConnection, id: Uuid) -> Result<UserActivity, ComhairleError> {
    let (sql, values) = Query::delete()
        .from_table(UserActivityIden::Table)
        .and_where(Expr::col(UserActivityIden::Id).eq(id))
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let activity = query_as_with(&sql, values)
        .fetch_one(&mut *db)
        .await
        .resolve_db_err("User Activity")?;

    Ok(activity)
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use sqlx::Postgres;
    use sqlx::pool::PoolConnection;

    use super::*;
    use crate::models::model_test_helpers::{
        get_random_conversation_id, get_random_workflow_id, setup_default_app_and_session,
    };
    use crate::models::users;
    use crate::routes::workflow_steps::dto::WorkflowStepDto;
    use crate::test_helpers::UserSession;

    struct ActivityFixture {
        conn: PoolConnection<Postgres>,
        user_id: Uuid,
        workflow_step_id: Uuid,
    }

    impl ActivityFixture {
        async fn new(pool: &PgPool) -> Result<Self, Box<dyn Error>> {
            let (app, mut session) = setup_default_app_and_session(pool).await?;
            let conversation_id = get_random_conversation_id(&app, &mut session).await?;
            let workflow_id = get_random_workflow_id(&app, &mut session, &conversation_id).await?;
            let step = session
                .create_random_workflow_steps(
                    &app,
                    &conversation_id.to_string(),
                    &workflow_id.to_string(),
                    1,
                )
                .await?
                .into_iter()
                .next()
                .ok_or("no workflow steps created")?;
            let step: WorkflowStepDto = serde_json::from_value(step)?;
            let user = users::create_guest_user(pool).await?;

            Ok(Self {
                conn: pool.acquire().await?,
                user_id: user.id,
                workflow_step_id: step.id,
            })
        }

        async fn start(&mut self) -> Result<UserActivity, ComhairleError> {
            start(&mut self.conn, self.user_id, self.workflow_step_id).await
        }

        async fn get(&mut self) -> Result<UserActivity, ComhairleError> {
            get_for_user_step(&mut self.conn, self.user_id, self.workflow_step_id).await
        }

        async fn pause(
            &mut self,
            inactive_seconds: i32,
        ) -> Result<Option<UserActivity>, ComhairleError> {
            pause(
                &mut self.conn,
                self.user_id,
                self.workflow_step_id,
                inactive_seconds,
            )
            .await
        }

        async fn close(
            &mut self,
            reason: EndReason,
        ) -> Result<Option<UserActivity>, ComhairleError> {
            close(&mut self.conn, self.user_id, self.workflow_step_id, reason).await
        }

        /// Moves `activity_changed_at` into the past, as if the current stretch
        /// or idle period began `minutes` ago.
        async fn backdate_activity_change(&mut self, minutes: i32) -> sqlx::Result<DateTime<Utc>> {
            sqlx::query_scalar(
                "UPDATE user_activity SET activity_changed_at = now() - make_interval(mins => $1)
                   WHERE user_id = $2 AND workflow_step_id = $3
                   RETURNING activity_changed_at",
            )
            .bind(minutes)
            .bind(self.user_id)
            .bind(self.workflow_step_id)
            .fetch_one(&mut *self.conn)
            .await
        }
    }

    /// Statements run a few milliseconds apart, so elapsed seconds can round either way.
    fn assert_number_within_margin(actual: i32, expected: i32, message: &str) {
        assert!(
            (expected - 2..=expected + 2).contains(&actual),
            "{message}: expected about {expected}, got {actual}"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_start_an_open_first_session(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;

        let activity = fixture.start().await?;

        assert_eq!(activity.sessions, 1, "first visit should be one session");
        assert_eq!(
            activity.active_seconds, 0,
            "should start with 0 active seconds"
        );
        assert!(activity.ended_at.is_none(), "should be open");
        assert!(activity.end_reason.is_none(), "should have no end_reason");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_not_count_a_new_session_when_started_while_open(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;

        let first = fixture.start().await?;
        let second = fixture.start().await?;

        assert_eq!(second.id, first.id, "should reuse the same row");
        assert_eq!(second.sessions, 1, "a reconnect isn't a return");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_only_count_new_session_on_finished_step(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;

        let first = fixture.start().await?;
        fixture.close(EndReason::Disconnected).await?;

        let second = fixture.start().await?;

        assert_eq!(second.id, first.id, "should reuse the same row");
        assert_eq!(second.sessions, 1, "a reconnect isn't a new session");

        fixture.close(EndReason::Navigation).await?;

        let third = fixture.start().await?;
        assert_eq!(third.sessions, 1, "a navigation isn't a new session");

        fixture.close(EndReason::Finished).await?;

        let fourth = fixture.start().await?;
        assert_eq!(
            fourth.sessions, 2,
            "a finished step return is a new session"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_record_the_reason_on_close(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let mut fixutre = ActivityFixture::new(&pool).await?;
        fixutre.start().await?;

        let closed = fixutre
            .close(EndReason::Disconnected)
            .await?
            .ok_or("no activity")?;

        assert_eq!(closed.end_reason, Some(EndReason::Disconnected));
        assert!(closed.ended_at.is_some());

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_credit_an_active_stretch_on_close(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;
        fixture.start().await?;
        fixture.backdate_activity_change(5).await?;

        let closed = fixture
            .close(EndReason::Finished)
            .await?
            .ok_or("row not closed")?;

        assert_number_within_margin(closed.active_seconds, 300, "the 5 minute stretch");
        assert!(!closed.is_active);
        assert_eq!(Some(closed.activity_changed_at), closed.ended_at);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_keep_current_stretch_when_started_while_active(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;
        fixture.start().await?;
        let stretch_start = fixture.backdate_activity_change(10).await?;

        let activity = fixture.start().await?;

        assert!(activity.is_active);
        assert_eq!(activity.activity_changed_at, stretch_start);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_credit_the_stretch_minus_inactive_time(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;
        fixture.start().await?;
        fixture.backdate_activity_change(10).await?;

        let paused = fixture.pause(60).await?.ok_or("row not paused")?;

        assert_number_within_margin(
            paused.active_seconds,
            540,
            "10 minutes less 60 idle seconds",
        );
        assert!(!paused.is_active);
        assert!(paused.ended_at.is_none(), "pausing doesn't close activity");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_clamp_inactive_seconds(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;
        fixture.start().await?;
        fixture.backdate_activity_change(10).await?;

        let after_huge = fixture.pause(10_000).await?.ok_or("row not paused")?;

        assert_number_within_margin(
            after_huge.active_seconds,
            600 - MAX_INACTIVE_SECONDS,
            "should subtract at most MAX_INACTIVE_SECONDS",
        );

        fixture.start().await?;
        fixture.backdate_activity_change(10).await?;
        let after_negative = fixture.pause(-50).await?.ok_or("row not paused")?;

        assert_number_within_margin(
            after_negative.active_seconds,
            after_huge.active_seconds + 600,
            "negative should add no extract time",
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_count_a_pause_once(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;
        fixture.start().await?;
        fixture.backdate_activity_change(10).await?;

        let first = fixture.pause(0).await?.ok_or("row not paused")?;
        let second = fixture.pause(0).await?;

        assert!(second.is_none(), "an already paused row shouldn't change");
        assert_eq!(
            first.active_seconds,
            fixture.get().await?.active_seconds,
            "active seconds don't match"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_resume_without_new_session_after_pause(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;
        fixture.start().await?;
        fixture.backdate_activity_change(10).await?;

        let paused = fixture.pause(0).await?.ok_or("row not paused")?;
        let resumed = fixture.start().await?;

        assert!(resumed.is_active);
        assert_eq!(resumed.sessions, 1, "coming back from idle isn't a return");
        assert_eq!(
            resumed.active_seconds, paused.active_seconds,
            "active_seconds don't match"
        );
        assert!(resumed.activity_changed_at > paused.activity_changed_at);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_count_new_session_and_reopen_after_close(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;
        let first = fixture.start().await?;
        fixture.backdate_activity_change(5).await?;
        let closed = fixture
            .close(EndReason::Finished)
            .await?
            .ok_or("row not closed")?;

        let returned = fixture.start().await?;

        assert_eq!(returned.sessions, 2, "should count new session");
        assert!(returned.is_active);
        assert!(returned.ended_at.is_none(), "should have re-opened");
        assert!(returned.end_reason.is_none());
        assert_eq!(
            returned.started_at, first.started_at,
            "should keep same started_at"
        );
        assert_eq!(
            returned.active_seconds, closed.active_seconds,
            "should not update active seconds on re-open"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_maintain_the_active_time_when_closing_a_paused_row(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;
        fixture.start().await?;
        fixture.backdate_activity_change(10).await?;
        let paused = fixture.pause(0).await?.ok_or("row not paused")?;

        let closed = fixture
            .close(EndReason::Disconnected)
            .await?
            .ok_or("row not closed")?;

        assert_eq!(
            closed.active_seconds, paused.active_seconds,
            "idle time isn't active"
        );
        assert_eq!(closed.activity_changed_at, paused.activity_changed_at);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_keep_the_first_reason_when_closed_twice(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;
        fixture.start().await?;

        fixture.close(EndReason::Finished).await?;
        let second = fixture.close(EndReason::Disconnected).await?;

        assert!(second.is_none(), "an already closed row shouldn't change");
        assert_eq!(fixture.get().await?.end_reason, Some(EndReason::Finished));

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_not_pause_a_closed_row(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;
        fixture.start().await?;
        fixture.close(EndReason::Navigation).await?;

        assert!(fixture.pause(0).await?.is_none());

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_not_find_a_row_for_a_step_never_opened(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut fixture = ActivityFixture::new(&pool).await?;

        let result = fixture.get().await;

        assert!(matches!(result, Err(ComhairleError::ResourceNotFound(_))));

        Ok(())
    }

    struct TestWorkflow {
        workflow_id: Uuid,
        step_ids: Vec<Uuid>,
    }

    async fn create_workflow_with_steps(
        app: &crate::App,
        session: &mut UserSession,
        step_count: i32,
    ) -> Result<TestWorkflow, Box<dyn Error>> {
        let conversation_id = get_random_conversation_id(app, session).await?;
        let workflow_id = get_random_workflow_id(app, session, &conversation_id).await?;
        let step_ids = session
            .create_random_workflow_steps(
                app,
                &conversation_id.to_string(),
                &workflow_id.to_string(),
                step_count,
            )
            .await?
            .into_iter()
            .map(|step| serde_json::from_value::<WorkflowStepDto>(step).map(|step| step.id))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(TestWorkflow {
            workflow_id,
            step_ids,
        })
    }

    async fn backdate(
        conn: &mut PgConnection,
        user_id: Uuid,
        workflow_step_id: Uuid,
        ago: chrono::Duration,
    ) -> sqlx::Result<DateTime<Utc>> {
        sqlx::query_scalar(
            "UPDATE user_activity SET activity_changed_at = now() - $1
                WHERE user_id = $2 AND workflow_step_id = $3
                RETURNING activity_changed_at",
        )
        .bind(ago)
        .bind(user_id)
        .bind(workflow_step_id)
        .fetch_one(conn)
        .await
    }

    fn ids_for_paginated_results(results: &PaginatedResults<UserActivity>) -> Vec<Uuid> {
        results.records.iter().map(|activity| activity.id).collect()
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_only_activity_for_the_requested_workflow(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let requested = create_workflow_with_steps(&app, &mut session, 1).await?;
        let other = create_workflow_with_steps(&app, &mut session, 1).await?;
        let user = users::create_guest_user(&pool).await?;
        let mut conn = pool.acquire().await?;

        let expected = start(&mut conn, user.id, requested.step_ids[0]).await?;
        start(&mut conn, user.id, other.step_ids[0]).await?;

        let results = list_for_workflow(
            &pool,
            requested.workflow_id,
            PageOptions::default(),
            UserActivityFilterOptions::default(),
            UserActivityOrderOptions::default(),
        )
        .await?;

        assert_eq!(
            results.total, 1,
            "should not count the other workflow's activity"
        );
        assert_eq!(
            ids_for_paginated_results(&results),
            vec![expected.id],
            "should only return the requested workflow"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_activity_across_every_step_and_user(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let workflow = create_workflow_with_steps(&app, &mut session, 2).await?;
        let first_user = users::create_guest_user(&pool).await?;
        let second_user = users::create_guest_user(&pool).await?;
        let mut conn = pool.acquire().await?;

        start(&mut conn, first_user.id, workflow.step_ids[0]).await?;
        start(&mut conn, first_user.id, workflow.step_ids[1]).await?;
        start(&mut conn, second_user.id, workflow.step_ids[0]).await?;

        let results = list_for_workflow(
            &pool,
            workflow.workflow_id,
            PageOptions::default(),
            UserActivityFilterOptions::default(),
            UserActivityOrderOptions::default(),
        )
        .await?;

        assert_eq!(results.total, 3, "should include every step and every user");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_filter_by_activity_changed_after_and_before(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let workflow = create_workflow_with_steps(&app, &mut session, 1).await?;
        let step = workflow.step_ids[0];
        let mut conn = pool.acquire().await?;

        let three_days_ago = users::create_guest_user(&pool).await?;
        let yesterday = users::create_guest_user(&pool).await?;
        let now = users::create_guest_user(&pool).await?;

        let old = start(&mut conn, three_days_ago.id, step).await?;
        let middle = start(&mut conn, yesterday.id, step).await?;
        let recent = start(&mut conn, now.id, step).await?;
        backdate(
            &mut conn,
            three_days_ago.id,
            step,
            chrono::Duration::days(3),
        )
        .await?;
        backdate(&mut conn, yesterday.id, step, chrono::Duration::days(1)).await?;

        let two_days_ago = Utc::now() - chrono::Duration::days(2);
        let twelve_hours_ago = Utc::now() - chrono::Duration::hours(12);

        let list = |filter: UserActivityFilterOptions| {
            list_for_workflow(
                &pool,
                workflow.workflow_id,
                PageOptions::default(),
                filter,
                UserActivityOrderOptions::default(),
            )
        };

        let after = list(UserActivityFilterOptions {
            activity_changed_after: Some(twelve_hours_ago),
            ..Default::default()
        })
        .await?;
        assert_eq!(
            ids_for_paginated_results(&after),
            vec![recent.id],
            "after should only keep recent activity"
        );

        let before = list(UserActivityFilterOptions {
            activity_changed_before: Some(two_days_ago),
            ..Default::default()
        })
        .await?;
        assert_eq!(
            ids_for_paginated_results(&before),
            vec![old.id],
            "before should only keep older activity"
        );

        let window = list(UserActivityFilterOptions {
            activity_changed_after: Some(two_days_ago),
            activity_changed_before: Some(twelve_hours_ago),
            ..Default::default()
        })
        .await?;
        assert_eq!(
            ids_for_paginated_results(&window),
            vec![middle.id],
            "both bounds should form a window"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_combine_the_step_filter_with_the_workflow(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let workflow = create_workflow_with_steps(&app, &mut session, 2).await?;
        let user = users::create_guest_user(&pool).await?;
        let mut conn = pool.acquire().await?;

        start(&mut conn, user.id, workflow.step_ids[0]).await?;
        let second = start(&mut conn, user.id, workflow.step_ids[1]).await?;

        let results = list_for_workflow(
            &pool,
            workflow.workflow_id,
            PageOptions::default(),
            UserActivityFilterOptions {
                workflow_step_id: Some(workflow.step_ids[1]),
                ..Default::default()
            },
            UserActivityOrderOptions::default(),
        )
        .await?;

        assert_eq!(ids_for_paginated_results(&results), vec![second.id]);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_order_and_page_by_activity_changed_at(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let workflow = create_workflow_with_steps(&app, &mut session, 1).await?;
        let step = workflow.step_ids[0];
        let mut conn = pool.acquire().await?;

        let mut rows = Vec::new();
        for minutes_ago in [30, 10, 20] {
            let user = users::create_guest_user(&pool).await?;
            let activity = start(&mut conn, user.id, step).await?;
            backdate(
                &mut conn,
                user.id,
                step,
                chrono::Duration::minutes(minutes_ago),
            )
            .await?;
            rows.push((minutes_ago, activity.id));
        }
        rows.sort_by_key(|(minutes_ago, _)| *minutes_ago);
        let newest_first: Vec<Uuid> = rows.into_iter().map(|(_, id)| id).collect();

        let page = |offset| {
            list_for_workflow(
                &pool,
                workflow.workflow_id,
                PageOptions {
                    offset: Some(offset),
                    limit: Some(2),
                },
                UserActivityFilterOptions::default(),
                UserActivityOrderOptions {
                    activity_changed_at: Some(Order::Desc),
                    ..Default::default()
                },
            )
        };

        let first = page(0).await?;
        let second = page(2).await?;

        assert_eq!(
            first.total, 3,
            "total should count the whole workflow, not the page"
        );
        assert_eq!(second.total, 3);
        assert_eq!(
            ids_for_paginated_results(&first),
            newest_first[..2],
            "first page should be the newest two"
        );
        assert_eq!(
            ids_for_paginated_results(&second),
            newest_first[2..],
            "second page should be the oldest"
        );

        Ok(())
    }

    fn at(timestamp: &str) -> DateTime<Utc> {
        timestamp.parse().expect("test timestamps are valid")
    }

    /// Opens `workflow_step_id` for a new participant, then backdates the start to `started_at`.
    async fn start_at(
        pool: &PgPool,
        conn: &mut PgConnection,
        workflow_step_id: Uuid,
        started_at: DateTime<Utc>,
    ) -> Result<(), Box<dyn Error>> {
        let user = users::create_guest_user(pool).await?;
        let activity = start(conn, user.id, workflow_step_id).await?;
        sqlx::query("UPDATE user_activity SET started_at = $1 where id = $2")
            .bind(started_at)
            .bind(activity.id)
            .execute(&mut *conn)
            .await?;
        Ok(())
    }

    fn start_cells(rows: &[StepStartsByHour]) -> Vec<(i32, i32, i32)> {
        rows.iter()
            .map(|row| (row.weekday, row.hour, row.count))
            .collect()
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_count_starts_by_london_weekday_and_hour(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let workflow = create_workflow_with_steps(&app, &mut session, 1).await?;
        let step = workflow.step_ids[0];
        let mut conn = pool.acquire().await?;

        start_at(&pool, &mut conn, step, at("2026-07-06T18:30:00Z")).await?; // Mon 19:30 BST
        start_at(&pool, &mut conn, step, at("2026-07-06T18:55:00Z")).await?; // Mon 19:55 BST
        start_at(&pool, &mut conn, step, at("2026-12-07T18:30:00Z")).await?; // Mon 18:30 BST

        let rows =
            starts_by_hour(&pool, workflow.workflow_id, None, chrono_tz::Europe::London).await?;

        assert_eq!(
            start_cells(&rows),
            vec![(1, 18, 1), (1, 19, 2)],
            "summer starts shift an hour for BST, winter starts don't"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_bucket_the_same_start_by_the_requested_time_zone(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let workflow = create_workflow_with_steps(&app, &mut session, 1).await?;
        let step = workflow.step_ids[0];
        let mut conn = pool.acquire().await?;

        // Sunday 23:30 UTC is Moday 00:30 London BST
        start_at(&pool, &mut conn, step, at("2026-07-05T23:30:00Z")).await?;

        assert_eq!(
            start_cells(
                &starts_by_hour(&pool, workflow.workflow_id, None, chrono_tz::Europe::London)
                    .await?
            ),
            vec![(1, 0, 1)],
        );
        assert_eq!(
            start_cells(&starts_by_hour(&pool, workflow.workflow_id, None, chrono_tz::UTC).await?),
            vec![(7, 23, 1)],
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_only_count_starts_at_or_after_since(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let workflow = create_workflow_with_steps(&app, &mut session, 1).await?;
        let step = workflow.step_ids[0];
        let mut conn = pool.acquire().await?;
        let launch = at("2026-07-06T09:00:00Z");

        start_at(&pool, &mut conn, step, at("2026-07-01T09:00:00Z")).await?;
        start_at(&pool, &mut conn, step, launch).await?;
        start_at(&pool, &mut conn, step, at("2026-07-07T09:00:00Z")).await?;

        let all = starts_by_hour(&pool, workflow.workflow_id, None, chrono_tz::UTC).await?;
        let since_launch =
            starts_by_hour(&pool, workflow.workflow_id, Some(launch), chrono_tz::UTC).await?;

        let all_count = all.iter().fold(0, |acc, row| acc + row.count);
        let since_launch_count = since_launch.iter().fold(0, |acc, row| acc + row.count);

        assert_eq!(all_count, 3);
        assert_eq!(since_launch_count, 2);

        Ok(())
    }
}
