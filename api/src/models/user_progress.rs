use core::fmt;

use chrono::{DateTime, Utc};
use partially::Partial;
use schemars::JsonSchema;
use sea_query::{
    Expr, Func, JoinType, PostgresQueryBuilder, Query, SelectStatement, SimpleExpr, enum_def,
};
use sea_query_binder::SqlxBinder;
use serde::{Deserialize, Serialize};
use sqlx::prelude::FromRow;
use sqlx::{PgConnection, PgPool};
use tracing::instrument;
use uuid::Uuid;

use super::user_participation::UserParticipationIden;
use super::workflow::WorkflowIden;
use super::workflow_step::WorkflowStepIden;
use crate::error::ComhairleError;
use crate::models::pagination::{Order, PageOptions, PaginatedResults};

/// Defines the type of authentication has been used to create
/// The user
#[derive(Debug, Deserialize, Serialize, PartialEq, PartialOrd, sqlx::Type, Clone, JsonSchema)]
#[sqlx(type_name = "TEXT")]
#[serde(rename_all = "snake_case")]
pub enum ProgressStatus {
    #[sqlx(rename = "not_started")]
    NotStarted,
    #[sqlx(rename = "in_progress")]
    InProgress,
    #[sqlx(rename = "done")]
    Done,
}

impl From<ProgressStatus> for sea_query::Value {
    fn from(val: ProgressStatus) -> Self {
        sea_query::Value::String(Some(Box::new(val.to_string())))
    }
}

impl fmt::Display for ProgressStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match self {
            ProgressStatus::NotStarted => "not_started",
            ProgressStatus::InProgress => "in_progress",
            ProgressStatus::Done => "done",
        };
        write!(f, "{}", value)
    }
}

#[derive(Partial, Debug, Deserialize, Serialize, FromRow, Clone, JsonSchema)]
#[enum_def(table_name = "user_progress")]
pub struct UserProgress {
    pub id: Uuid,
    pub user_id: Uuid,
    pub workflow_step_id: Uuid,
    pub status: ProgressStatus,
    pub permission_to_share_with_organizers: bool,
    pub permission_to_share_with_other_participants: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

const DEFAULT_COLUMNS: [(UserProgressIden, UserProgressIden); 8] = [
    (UserProgressIden::Table, UserProgressIden::Id),
    (UserProgressIden::Table, UserProgressIden::UserId),
    (UserProgressIden::Table, UserProgressIden::WorkflowStepId),
    (UserProgressIden::Table, UserProgressIden::Status),
    (
        UserProgressIden::Table,
        UserProgressIden::PermissionToShareWithOrganizers,
    ),
    (
        UserProgressIden::Table,
        UserProgressIden::PermissionToShareWithOtherParticipants,
    ),
    (UserProgressIden::Table, UserProgressIden::CreatedAt),
    (UserProgressIden::Table, UserProgressIden::UpdatedAt),
];

#[instrument(err(Debug), skip(db))]
pub async fn create(
    db: &PgPool,
    user_id: &Uuid,
    workflow_step_id: &Uuid,
    status: ProgressStatus,
) -> Result<UserProgress, ComhairleError> {
    let (sql, values) = Query::insert()
        .into_table(UserProgressIden::Table)
        .columns([
            UserProgressIden::UserId,
            UserProgressIden::WorkflowStepId,
            UserProgressIden::Status,
        ])
        .values([
            user_id.to_owned().into(),
            workflow_step_id.to_owned().into(),
            status.to_owned().into(),
        ])?
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let result = sqlx::query_as_with::<_, UserProgress, _>(&sql, values)
        .fetch_one(db)
        .await?;

    Ok(result)
}

/// Create a NotStarted user_progress row for every user already registered
/// on a workflow, for the given workflow_step. Used when a step is added
/// after users have registered, so they aren't stranded without a progress
/// row for the new step. Takes a `&mut PgConnection` so it can be run
/// inside a wider transaction (e.g. with the step insert) or standalone
/// against a connection acquired from a pool.
#[instrument(err(Debug), skip(db))]
pub async fn create_for_workflow_participants(
    db: &mut PgConnection,
    workflow_step_id: &Uuid,
    workflow_id: &Uuid,
) -> Result<(), ComhairleError> {
    let select = Query::select()
        .column(UserParticipationIden::UserId)
        .expr(Expr::val(*workflow_step_id))
        .expr(Expr::val(ProgressStatus::NotStarted))
        .from(UserParticipationIden::Table)
        .and_where(Expr::col(UserParticipationIden::WorkflowId).eq(*workflow_id))
        .to_owned();

    let (sql, values) = Query::insert()
        .into_table(UserProgressIden::Table)
        .columns([
            UserProgressIden::UserId,
            UserProgressIden::WorkflowStepId,
            UserProgressIden::Status,
        ])
        .select_from(select)?
        .build_sqlx(PostgresQueryBuilder);

    sqlx::query_with(&sql, values).execute(db).await?;

    Ok(())
}

#[derive(Deserialize, Debug, JsonSchema, Default)]
pub struct UpdateUserProgress {
    pub status: Option<ProgressStatus>,
    pub permission_to_share_with_organizers: Option<bool>,
    pub permission_to_share_with_other_participants: Option<bool>,
}

impl UpdateUserProgress {
    /// Would applying this payload to `current` leave it unchanged? Used by the sealed gate
    /// to let a duplicate write through as a no-op instead of erroring. An absent field is
    /// not an update, so it can never make the payload a change.
    pub fn is_noop_for(&self, current: &UserProgress) -> bool {
        self.status.as_ref().is_none_or(|s| *s == current.status)
            && self
                .permission_to_share_with_organizers
                .is_none_or(|v| v == current.permission_to_share_with_organizers)
            && self
                .permission_to_share_with_other_participants
                .is_none_or(|v| v == current.permission_to_share_with_other_participants)
    }

    fn to_values(&self) -> Vec<(UserProgressIden, SimpleExpr)> {
        let mut values = vec![];
        if let Some(value) = &self.status {
            values.push((UserProgressIden::Status, value.clone().into()));
        }
        if let Some(value) = &self.permission_to_share_with_organizers {
            values.push((
                UserProgressIden::PermissionToShareWithOrganizers,
                (*value).into(),
            ));
        }
        if let Some(value) = &self.permission_to_share_with_other_participants {
            values.push((
                UserProgressIden::PermissionToShareWithOtherParticipants,
                (*value).into(),
            ));
        }

        values
    }
}

#[instrument(err(Debug), skip(db))]
pub async fn update(
    db: &PgPool,
    user_id: &Uuid,
    workflow_step_id: &Uuid,
    update_progress: &UpdateUserProgress,
) -> Result<UserProgress, ComhairleError> {
    let values = update_progress.to_values();

    if values.is_empty() {
        return Err(ComhairleError::NoValidUpdates);
    }

    let (sql, values) = Query::update()
        .table(UserProgressIden::Table)
        .values(values)
        .and_where(Expr::col(UserProgressIden::UserId).eq(user_id.to_owned()))
        .and_where(Expr::col(UserProgressIden::WorkflowStepId).eq(workflow_step_id.to_owned()))
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let result = sqlx::query_as_with::<_, UserProgress, _>(&sql, values)
        .fetch_one(db)
        .await?;

    Ok(result)
}

/// A single participant's progress row for one step, if they have one at all. A step added
/// after they registered leaves them with no row, hence the `Option`.
#[instrument(err(Debug), skip(db))]
pub async fn get(
    db: &PgPool,
    user_id: &Uuid,
    workflow_step_id: &Uuid,
) -> Result<Option<UserProgress>, ComhairleError> {
    let (sql, values) = Query::select()
        .from(UserProgressIden::Table)
        .columns(DEFAULT_COLUMNS)
        .and_where(
            Expr::col((UserProgressIden::Table, UserProgressIden::UserId)).eq(user_id.to_owned()),
        )
        .and_where(
            Expr::col((UserProgressIden::Table, UserProgressIden::WorkflowStepId))
                .eq(workflow_step_id.to_owned()),
        )
        .build_sqlx(PostgresQueryBuilder);

    let result = sqlx::query_as_with::<_, UserProgress, _>(&sql, values)
        .fetch_optional(db)
        .await?;

    Ok(result)
}

#[instrument(err(Debug), skip(db))]
pub async fn list_for_user_on_workflow(
    db: &PgPool,
    user_id: &Uuid,
    workflow_id: &Uuid,
) -> Result<Vec<UserProgress>, ComhairleError> {
    let (sql, values) = Query::select()
        .from(UserProgressIden::Table)
        .columns(DEFAULT_COLUMNS)
        .and_where(
            Expr::col((UserProgressIden::Table, UserProgressIden::UserId)).eq(user_id.to_owned()),
        )
        .and_where(
            Expr::col((WorkflowStepIden::Table, WorkflowStepIden::WorkflowId))
                .eq(workflow_id.to_owned()),
        )
        .join(
            JoinType::InnerJoin,
            WorkflowStepIden::Table,
            Expr::col((UserProgressIden::Table, UserProgressIden::WorkflowStepId))
                .equals((WorkflowStepIden::Table, WorkflowStepIden::Id)),
        )
        .to_owned()
        .build_sqlx(PostgresQueryBuilder);

    let result = sqlx::query_as_with::<_, UserProgress, _>(&sql, values)
        .fetch_all(db)
        .await;

    match result {
        Ok(result) => Ok(result),
        Err(sqlx::Error::Database(db_err)) => {
            let pg_err = db_err.downcast_ref::<sqlx::postgres::PgDatabaseError>();
            if pg_err.code() == "23505" {
                return Err(ComhairleError::UserAlreadyParticipatingInWorkflow(
                    workflow_id.to_string(),
                ));
            }
            Err(ComhairleError::DatabaseError(sqlx::Error::Database(db_err)))
        }
        Err(e) => Err(ComhairleError::DatabaseError(e)),
    }
}

#[derive(Deserialize, Debug, JsonSchema, Default)]
pub struct UserProgressFilterOptions {
    pub status: Option<ProgressStatus>,
}

impl UserProgressFilterOptions {
    fn apply(&self, mut query: SelectStatement) -> SelectStatement {
        if let Some(value) = &self.status {
            query = query
                .and_where(
                    Expr::col((UserProgressIden::Table, UserProgressIden::Status))
                        .eq(value.to_string()),
                )
                .to_owned();
        }

        query
    }
}

#[derive(Deserialize, Debug, JsonSchema, Default)]
pub struct UserProgressOrderOptions {
    pub user_id: Option<Order>,
    pub created_at: Option<Order>,
}

impl UserProgressOrderOptions {
    fn apply(&self, mut query: SelectStatement) -> SelectStatement {
        if let Some(order) = &self.user_id {
            query = query
                .order_by(
                    (UserProgressIden::Table, UserProgressIden::UserId),
                    order.into(),
                )
                .to_owned();
        }
        if let Some(order) = &self.created_at {
            query = query
                .order_by(
                    (UserProgressIden::Table, UserProgressIden::CreatedAt),
                    order.into(),
                )
                .to_owned();
        }

        query
    }
}

#[instrument(err(Debug), skip(db))]
pub async fn list_for_workflow(
    db: &PgPool,
    workflow_id: Uuid,
    page_options: PageOptions,
    filter_options: UserProgressFilterOptions,
    order_options: UserProgressOrderOptions,
) -> Result<PaginatedResults<UserProgress>, ComhairleError> {
    let query = Query::select()
        .columns(DEFAULT_COLUMNS)
        .from(UserProgressIden::Table)
        .join(
            JoinType::InnerJoin,
            WorkflowStepIden::Table,
            Expr::col((UserProgressIden::Table, UserProgressIden::WorkflowStepId))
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

/// Has this participant finished, i.e. does every step in the workflow have a `done`
/// progress row for them?
///
/// A workflow with no steps is never finished - "you completed all zero of them" is not a
/// meaningful thing to seal on.
#[instrument(err(Debug), skip(db))]
pub async fn has_finished(
    db: &PgPool,
    user_id: &Uuid,
    workflow_id: &Uuid,
) -> Result<bool, ComhairleError> {
    // Deliberately the same predicate `/next` uses to decide whether to send a participant to
    // the thank-you page (`get_current_active_step_for_user` returning nothing). Sealing on a
    // separately-written rule would let the two drift, and then a participant could be shown
    // the thank-you page while not counting as finished, or the reverse.
    //
    // That helper left-joins progress, so a step with no progress row at all (one added after
    // the participant registered) correctly reads as unfinished rather than as absent.
    if super::workflow_step::count_for_workflow(db, workflow_id).await? == 0 {
        return Ok(false);
    }

    let next_step =
        super::workflow_step::get_current_active_step_for_user(db, user_id, workflow_id).await?;

    Ok(next_step.is_none())
}

/// Is this participant sealed: have they finished a conversation whose
/// `allow_revisit_after_finishing` is off?
///
/// This is the single definition of sealed in the system. It backs both the flag shipped to
/// the frontend and the write gates on participant contribution routes, so the two can never
/// disagree. Sealed is derived on every call rather than stored; see ADR-0016 for why, and
/// for the consequence that adding a step to a live workflow un-seals everyone who had
/// already finished.
///
/// Event workflows (no `conversation_id`) are never sealed: the setting lives on the
/// conversation and there is nothing to read.
#[instrument(err(Debug), skip(db))]
pub async fn is_sealed(
    db: &PgPool,
    user_id: &Uuid,
    workflow_id: &Uuid,
) -> Result<bool, ComhairleError> {
    let workflow = super::workflow::get_by_id(db, workflow_id).await?;
    let Some(conversation_id) = workflow.conversation_id else {
        return Ok(false);
    };

    let conversation = super::conversation::get_by_id(db, &conversation_id).await?;
    if conversation.allow_revisit_after_finishing {
        return Ok(false);
    }

    has_finished(db, user_id, workflow_id).await
}

/// How many distinct people have taken part: they have a `done` progress row for at least
/// one step in any workflow of this conversation. Registering alone does not count. See
/// ADR-0057.
#[instrument(err(Debug), skip(db))]
pub async fn count_people_who_have_taken_part(
    db: &PgPool,
    conversation_id: &Uuid,
) -> Result<u64, ComhairleError> {
    let (sql, values) = Query::select()
        .expr(Func::count_distinct(Expr::col((
            UserProgressIden::Table,
            UserProgressIden::UserId,
        ))))
        .from(UserProgressIden::Table)
        .join(
            JoinType::InnerJoin,
            WorkflowStepIden::Table,
            Expr::col((WorkflowStepIden::Table, WorkflowStepIden::Id))
                .equals((UserProgressIden::Table, UserProgressIden::WorkflowStepId)),
        )
        .join(
            JoinType::InnerJoin,
            WorkflowIden::Table,
            Expr::col((WorkflowIden::Table, WorkflowIden::Id))
                .equals((WorkflowStepIden::Table, WorkflowStepIden::WorkflowId)),
        )
        .and_where(
            Expr::col((WorkflowIden::Table, WorkflowIden::ConversationId)).eq(*conversation_id),
        )
        .and_where(
            Expr::col((UserProgressIden::Table, UserProgressIden::Status)).eq(ProgressStatus::Done),
        )
        .build_sqlx(PostgresQueryBuilder);

    // Postgres has no unsigned integers, so COUNT comes back as a signed BIGINT.
    let count: i64 = sqlx::query_scalar_with(&sql, values).fetch_one(db).await?;

    Ok(u64::try_from(count).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;
    use crate::models::conversation::{self, PartialConversation};
    use crate::models::model_test_helpers::{
        get_random_conversation_id, setup_default_app_and_session,
    };
    use crate::models::users::User;
    use crate::models::{users, workflow};
    use crate::routes::workflow_steps::dto::WorkflowStepDto;
    use crate::routes::workflows::dto::WorkflowDto;

    /// A conversation with one workflow of `step_count` steps and one participant. The app and
    /// session are kept so a test can add more steps afterwards.
    struct Fixture {
        app: crate::App,
        session: crate::test_helpers::UserSession,
        conversation_id: Uuid,
        workflow: WorkflowDto,
        steps: Vec<WorkflowStepDto>,
        user: User,
    }

    impl Fixture {
        async fn new(pool: &PgPool, step_count: i32) -> Result<Self, Box<dyn Error>> {
            let (app, mut session) = setup_default_app_and_session(pool).await?;
            let conversation_id = get_random_conversation_id(&app, &mut session).await?;
            let (_, value, _) = session
                .create_random_workflow(&app, &conversation_id.to_string())
                .await?;
            let workflow: WorkflowDto = serde_json::from_value(value)?;

            let steps =
                add_steps(&app, &mut session, &conversation_id, &workflow, step_count).await?;
            let user = users::create_guest_user(pool).await?;

            Ok(Self {
                app,
                session,
                conversation_id,
                workflow,
                steps,
                user,
            })
        }

        /// Turn off `allow_revisit_after_finishing`, the only configuration under which
        /// finishing seals anyone.
        async fn disallow_revisits(&self, pool: &PgPool) -> Result<(), Box<dyn Error>> {
            conversation::update(
                pool,
                &self.conversation_id,
                &PartialConversation {
                    allow_revisit_after_finishing: Some(false),
                    ..Default::default()
                },
            )
            .await?;

            Ok(())
        }

        async fn add_steps(&mut self, count: i32) -> Result<Vec<WorkflowStepDto>, Box<dyn Error>> {
            add_steps(
                &self.app,
                &mut self.session,
                &self.conversation_id,
                &self.workflow,
                count,
            )
            .await
        }

        async fn is_sealed(&self, pool: &PgPool) -> Result<bool, Box<dyn Error>> {
            Ok(is_sealed(pool, &self.user.id, &self.workflow.id).await?)
        }
    }

    async fn add_steps(
        app: &crate::App,
        session: &mut crate::test_helpers::UserSession,
        conversation_id: &Uuid,
        workflow: &WorkflowDto,
        count: i32,
    ) -> Result<Vec<WorkflowStepDto>, Box<dyn Error>> {
        let values = session
            .create_random_workflow_steps(
                app,
                &conversation_id.to_string(),
                &workflow.id.to_string(),
                count,
            )
            .await?;

        Ok(values
            .into_iter()
            .map(serde_json::from_value)
            .collect::<Result<_, _>>()?)
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_user_progress(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let f = Fixture::new(&pool, 2).await?;

        let user_progress = create(
            &pool,
            &f.user.id,
            &f.steps[0].id,
            ProgressStatus::InProgress,
        )
        .await?;

        assert_eq!(user_progress.user_id, f.user.id, "user_ids don't match");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_update_user_progress(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let f = Fixture::new(&pool, 2).await?;

        let user_progress = create(
            &pool,
            &f.user.id,
            &f.steps[0].id,
            ProgressStatus::NotStarted,
        )
        .await?;

        assert_eq!(
            user_progress.status,
            ProgressStatus::NotStarted,
            "incorrect status before update"
        );
        assert!(
            user_progress.permission_to_share_with_organizers,
            "incorrect permission before update"
        );

        let update_params = UpdateUserProgress {
            status: Some(ProgressStatus::Done),
            permission_to_share_with_organizers: Some(false),
            ..Default::default()
        };

        let user_progress = update(&pool, &f.user.id, &f.steps[0].id, &update_params).await?;

        assert_eq!(
            user_progress.status,
            ProgressStatus::Done,
            "incorrect status after update"
        );
        assert!(
            !user_progress.permission_to_share_with_organizers,
            "incorrect permission after update"
        );

        Ok(())
    }

    /// Walks a participant through a two-step workflow and checks the seal at each stage,
    /// with `allow_revisit_after_finishing` off. The interesting assertion is the middle one:
    /// finishing *some* steps must not seal, or a participant gets locked out mid-flow.
    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_seal_a_participant_only_once_every_step_is_done(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let f = Fixture::new(&pool, 2).await?;
        f.disallow_revisits(&pool).await?;

        for step in &f.steps {
            create(&pool, &f.user.id, &step.id, ProgressStatus::NotStarted).await?;
        }

        assert!(
            !f.is_sealed(&pool).await?,
            "a participant who has done nothing must not be sealed"
        );

        let done = UpdateUserProgress {
            status: Some(ProgressStatus::Done),
            ..Default::default()
        };
        update(&pool, &f.user.id, &f.steps[0].id, &done).await?;

        assert!(
            !f.is_sealed(&pool).await?,
            "a participant part-way through must not be sealed"
        );

        update(&pool, &f.user.id, &f.steps[1].id, &done).await?;

        assert!(
            f.is_sealed(&pool).await?,
            "a participant who has finished every step must be sealed"
        );

        Ok(())
    }

    /// The default. Existing conversations must behave exactly as they did before the seal
    /// existed, which means finishing everything still seals nobody.
    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_never_seal_when_revisits_are_allowed(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let f = Fixture::new(&pool, 1).await?;

        create(&pool, &f.user.id, &f.steps[0].id, ProgressStatus::Done).await?;

        assert!(
            has_finished(&pool, &f.user.id, &f.workflow.id).await?,
            "every step is done, so they have finished"
        );
        assert!(
            !f.is_sealed(&pool).await?,
            "finishing must not seal while the conversation allows revisits"
        );

        Ok(())
    }

    /// A workflow with no steps must not read as finished. Otherwise "you completed all zero
    /// of them" would seal a participant out of a conversation before it had any content.
    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_not_treat_an_empty_workflow_as_finished(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let f = Fixture::new(&pool, 0).await?;

        assert!(
            !has_finished(&pool, &f.user.id, &f.workflow.id).await?,
            "an empty workflow must never count as finished"
        );

        Ok(())
    }

    /// A step added after a participant finished leaves them with no progress row for it. The
    /// left join has to read that as unfinished, which is what un-seals them (ADR-0016).
    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_unseal_when_a_step_is_added_after_finishing(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut f = Fixture::new(&pool, 1).await?;
        f.disallow_revisits(&pool).await?;

        create(&pool, &f.user.id, &f.steps[0].id, ProgressStatus::Done).await?;
        assert!(
            f.is_sealed(&pool).await?,
            "sealed after finishing the only step"
        );

        f.add_steps(1).await?;

        assert!(
            !f.is_sealed(&pool).await?,
            "adding a step un-seals a participant who had already finished"
        );

        Ok(())
    }

    async fn register(pool: &PgPool, workflow_id: &Uuid) -> Result<User, Box<dyn Error>> {
        let user = users::create_guest_user(pool).await?;
        workflow::register_user(pool, workflow_id, &user).await?;
        Ok(user)
    }

    async fn mark_done(
        pool: &PgPool,
        user: &User,
        step_id: &Uuid,
    ) -> Result<UserProgress, Box<dyn Error>> {
        let update_params = UpdateUserProgress {
            status: Some(ProgressStatus::Done),
            ..Default::default()
        };
        Ok(update(pool, &user.id, step_id, &update_params).await?)
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_progress_only_for_the_requested_workflow(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut fixture = Fixture::new(&pool, 2).await?;
        let other_conversation_id =
            get_random_conversation_id(&fixture.app, &mut fixture.session).await?;
        let (_, value, _) = fixture
            .session
            .create_random_workflow(&fixture.app, &other_conversation_id.to_string())
            .await?;
        let other_workflow: WorkflowDto = serde_json::from_value(value)?;
        add_steps(
            &fixture.app,
            &mut fixture.session,
            &other_conversation_id,
            &other_workflow,
            1,
        )
        .await?;

        let participant = register(&pool, &fixture.workflow.id).await?;
        workflow::register_user(&pool, &other_workflow.id, &participant).await?;

        let results = list_for_workflow(
            &pool,
            fixture.workflow.id,
            PageOptions::default(),
            UserProgressFilterOptions::default(),
            UserProgressOrderOptions::default(),
        )
        .await?;

        let step_ids: Vec<Uuid> = fixture.steps.iter().map(|step| step.id).collect();
        assert_eq!(
            results.total, 2,
            "should not count the other workflow's progress"
        );
        assert!(
            results
                .records
                .iter()
                .all(|row| step_ids.contains(&row.workflow_step_id)),
            "every row should belong to a step in the requested workflow"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_a_row_per_step_for_every_registered_participant(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let fixture = Fixture::new(&pool, 3).await?;
        register(&pool, &fixture.workflow.id).await?;
        register(&pool, &fixture.workflow.id).await?;

        let results = list_for_workflow(
            &pool,
            fixture.workflow.id,
            PageOptions::default(),
            UserProgressFilterOptions::default(),
            UserProgressOrderOptions::default(),
        )
        .await?;

        assert_eq!(
            results.total, 6,
            "registration creates one row per step per participant"
        );
        assert!(
            results
                .records
                .iter()
                .all(|row| row.status == ProgressStatus::NotStarted),
            "nobody has started yet"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_filter_progress_by_status(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let fixture = Fixture::new(&pool, 2).await?;
        let participant = register(&pool, &fixture.workflow.id).await?;
        let done = mark_done(&pool, &participant, &fixture.steps[0].id).await?;

        let results = list_for_workflow(
            &pool,
            fixture.workflow.id,
            PageOptions::default(),
            UserProgressFilterOptions {
                status: Some(ProgressStatus::Done),
            },
            UserProgressOrderOptions::default(),
        )
        .await?;

        assert_eq!(results.total, 1);
        assert_eq!(results.records[0].id, done.id);

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_order_and_page_progress_by_user_id(pool: PgPool) -> Result<(), Box<dyn Error>> {
        // One step, so each participant has exactly one row and user_id ordering has no ties.
        let fixture = Fixture::new(&pool, 1).await?;
        let mut user_ids = Vec::new();
        for _ in 0..3 {
            user_ids.push(register(&pool, &fixture.workflow.id).await?.id);
        }
        user_ids.sort();

        let page = |offset| {
            list_for_workflow(
                &pool,
                fixture.workflow.id,
                PageOptions {
                    offset: Some(offset),
                    limit: Some(2),
                },
                UserProgressFilterOptions::default(),
                UserProgressOrderOptions {
                    user_id: Some(Order::Asc),
                    ..Default::default()
                },
            )
        };

        let first = page(0).await?;
        let second = page(2).await?;
        let user_ids_of = |results: &PaginatedResults<UserProgress>| {
            results
                .records
                .iter()
                .map(|row| row.user_id)
                .collect::<Vec<_>>()
        };

        assert_eq!(
            first.total, 3,
            "total should count the whole workflow, not the page"
        );
        assert_eq!(user_ids_of(&first), user_ids[..2]);
        assert_eq!(user_ids_of(&second), user_ids[2..]);

        Ok(())
    }
}
