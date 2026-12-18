use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use sea_query::{Expr, JoinType, LockType, PostgresQueryBuilder, Query, enum_def};
use sea_query_binder::SqlxBinder;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use sqlx::prelude::FromRow;
use tracing::instrument;
use uuid::Uuid;

use crate::error::ComhairleError;
use crate::models::event::EventIden;
use crate::models::pagination::{Order, PageOptions, PaginatedResults};
use crate::models::users::UserIden;
use crate::models::{SqlxResultExt, scheduled_email};

#[derive(Serialize, Deserialize, Debug, FromRow, Clone, JsonSchema)]
#[enum_def(table_name = "event_attendance")]
pub struct EventAttendance {
    pub id: Uuid,
    pub user_id: Uuid,
    pub event_id: Uuid,
    pub role: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

const DEFAULT_COLUMNS: [EventAttendanceIden; 6] = [
    EventAttendanceIden::Id,
    EventAttendanceIden::UserId,
    EventAttendanceIden::EventId,
    EventAttendanceIden::Role,
    EventAttendanceIden::CreatedAt,
    EventAttendanceIden::UpdatedAt,
];

#[derive(JsonSchema, Debug)]
pub struct CreateEventAttendance {
    pub user_id: Uuid,
    pub event_id: Uuid,
    pub role: String,
}

impl CreateEventAttendance {
    fn columns(&self) -> Vec<EventAttendanceIden> {
        vec![
            EventAttendanceIden::UserId,
            EventAttendanceIden::EventId,
            EventAttendanceIden::Role,
        ]
    }

    fn values(&self) -> Vec<sea_query::SimpleExpr> {
        vec![
            self.user_id.into(),
            self.event_id.into(),
            self.role.clone().into(),
        ]
    }
}

#[instrument(err(Debug), skip(db))]
pub async fn create(
    db: &PgPool,
    new_event_attendance: &CreateEventAttendance,
) -> Result<EventAttendance, ComhairleError> {
    let mut tx = db.begin().await?;

    let (sql, values) = Query::select()
        .column(EventIden::Capacity)
        .from(EventIden::Table)
        .and_where(Expr::col(EventIden::Id).eq(new_event_attendance.event_id))
        .lock(LockType::Update)
        .build_sqlx(PostgresQueryBuilder);

    let capacity: Option<i32> = sqlx::query_scalar_with::<_, Option<i32>, _>(&sql, values)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ComhairleError::ResourceNotFound("Event".to_string()))?;

    // Checked before capacity, so an existing attendee of a full event is told
    // they are registered rather than that the event is full.
    let (sql, values) = Query::select()
        .expr(Expr::col(EventAttendanceIden::Id).count())
        .from(EventAttendanceIden::Table)
        .and_where(Expr::col(EventAttendanceIden::EventId).eq(new_event_attendance.event_id))
        .and_where(Expr::col(EventAttendanceIden::UserId).eq(new_event_attendance.user_id))
        .build_sqlx(PostgresQueryBuilder);

    let existing_attendance: i64 = sqlx::query_scalar_with(&sql, values)
        .fetch_one(&mut *tx)
        .await?;

    if existing_attendance > 0 {
        return Err(ComhairleError::UserAlreadyRegisteredForEvent(
            new_event_attendance.event_id.to_string(),
        ));
    }

    let (sql, values) = Query::select()
        .expr(Expr::col(EventAttendanceIden::Id).count())
        .from(EventAttendanceIden::Table)
        .and_where(
            Expr::col((EventAttendanceIden::Table, EventAttendanceIden::EventId))
                .eq(new_event_attendance.event_id),
        )
        // Only check capacity against participant attendees
        .and_where(
            Expr::col((EventAttendanceIden::Table, EventAttendanceIden::Role))
                .eq("participant".to_string()),
        )
        .build_sqlx(PostgresQueryBuilder);

    let current_attendance: i64 = sqlx::query_scalar_with(&sql, values)
        .fetch_one(&mut *tx)
        .await?;

    if let Some(capacity) = capacity {
        // Only disallow creation of new participant attendees if at participant capacity
        if current_attendance >= capacity as i64 && new_event_attendance.role == "participant" {
            return Err(ComhairleError::EventAtCapacity);
        }
    }

    let columns = new_event_attendance.columns();
    let values = new_event_attendance.values();

    let (sql, values) = Query::insert()
        .into_table(EventAttendanceIden::Table)
        .columns(columns)
        .values(values)?
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let event_attendance = sqlx::query_as_with::<_, EventAttendance, _>(&sql, values)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| match e {
            sqlx::Error::Database(db_err) => {
                let pg_err = db_err.downcast_ref::<sqlx::postgres::PgDatabaseError>();
                if pg_err.code() == "23505" {
                    return ComhairleError::UserAlreadyRegisteredForEvent(
                        new_event_attendance.event_id.to_string(),
                    );
                }
                ComhairleError::DatabaseError(sqlx::Error::Database(db_err))
            }
            other => ComhairleError::DatabaseError(other),
        })?;

    tx.commit().await?;
    Ok(event_attendance)
}

#[derive(JsonSchema, Debug)]
pub struct UpdateEventAttendance {
    pub role: Option<String>,
}

impl UpdateEventAttendance {
    pub fn to_values(&self) -> Vec<(EventAttendanceIden, sea_query::SimpleExpr)> {
        let mut values = vec![];
        if let Some(value) = &self.role {
            values.push((EventAttendanceIden::Role, value.into()));
        }

        values
    }
}

#[instrument(err(Debug), skip(db))]
pub async fn update(
    db: &PgPool,
    id: &Uuid,
    update_event_attendance: &UpdateEventAttendance,
) -> Result<EventAttendance, ComhairleError> {
    let values = update_event_attendance.to_values();

    if values.is_empty() {
        return Err(ComhairleError::NoValidUpdates);
    }

    let (sql, values) = Query::update()
        .table(EventAttendanceIden::Table)
        .values(values)
        .and_where(Expr::col(EventAttendanceIden::Id).eq(id.to_owned()))
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let event_attendance = sqlx::query_as_with::<_, EventAttendance, _>(&sql, values)
        .fetch_one(db)
        .await?;

    Ok(event_attendance)
}

#[derive(Serialize, Deserialize, Debug, FromRow, Clone, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EventAttendanceEtx {
    pub id: Uuid,
    pub user_id: Uuid,
    pub event_id: Uuid,
    pub role: String,
    pub email: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Deserialize, Debug, Default, JsonSchema)]
pub struct EventAttendanceOrderOptions {
    created_at: Option<Order>,
}

impl EventAttendanceOrderOptions {
    fn apply(&self, mut query: sea_query::SelectStatement) -> sea_query::SelectStatement {
        if let Some(order) = &self.created_at {
            query = query
                .order_by(
                    (EventAttendanceIden::Table, EventAttendanceIden::CreatedAt),
                    order.into(),
                )
                .to_owned();
        }
        query
    }
}

#[derive(Deserialize, Debug, Default, JsonSchema)]
pub struct EventAttendanceFilterOptions {
    role: Option<String>,
}

impl EventAttendanceFilterOptions {
    fn apply(&self, mut query: sea_query::SelectStatement) -> sea_query::SelectStatement {
        if let Some(value) = &self.role {
            query = query
                .and_where(
                    Expr::col((EventAttendanceIden::Table, EventAttendanceIden::Role)).eq(value),
                )
                .to_owned();
        }

        query.to_owned()
    }
}

#[instrument(err(Debug), skip(db))]
pub async fn list(
    db: &PgPool,
    event_id: Uuid,
    page_options: PageOptions,
    filter_options: EventAttendanceFilterOptions,
    order_options: EventAttendanceOrderOptions,
) -> Result<PaginatedResults<EventAttendanceEtx>, ComhairleError> {
    let query = Query::select()
        .from(EventAttendanceIden::Table)
        .columns(DEFAULT_COLUMNS.map(|col| (EventAttendanceIden::Table, col)))
        .column((UserIden::Table, UserIden::Email))
        .join(
            JoinType::InnerJoin,
            UserIden::Table,
            Expr::col((UserIden::Table, UserIden::Id))
                .equals((EventAttendanceIden::Table, EventAttendanceIden::UserId)),
        )
        .and_where(
            Expr::col((EventAttendanceIden::Table, EventAttendanceIden::EventId)).eq(event_id),
        )
        .to_owned();

    let query = filter_options.apply(query);
    let query = order_options.apply(query);

    let events = page_options.fetch_paginated_results(db, query).await?;

    Ok(events)
}

/// Every attendee of an event (with email), unpaginated. Used to seed the
/// pre-assigned breakout plan.
#[instrument(err(Debug), skip(db))]
pub async fn list_all_for_event(
    db: &PgPool,
    event_id: &Uuid,
) -> Result<Vec<EventAttendanceEtx>, ComhairleError> {
    let (sql, values) = Query::select()
        .columns(DEFAULT_COLUMNS.map(|col| (EventAttendanceIden::Table, col)))
        .column((UserIden::Table, UserIden::Email))
        .from(EventAttendanceIden::Table)
        .join(
            JoinType::InnerJoin,
            UserIden::Table,
            Expr::col((UserIden::Table, UserIden::Id))
                .equals((EventAttendanceIden::Table, EventAttendanceIden::UserId)),
        )
        .and_where(
            Expr::col((EventAttendanceIden::Table, EventAttendanceIden::EventId)).eq(*event_id),
        )
        .build_sqlx(PostgresQueryBuilder);

    let attendances = sqlx::query_as_with::<_, EventAttendanceEtx, _>(&sql, values)
        .fetch_all(db)
        .await?;

    Ok(attendances)
}

#[instrument(err(Debug), skip(db))]
pub async fn get_by_id(db: &PgPool, id: &Uuid) -> Result<EventAttendance, ComhairleError> {
    let (sql, values) = Query::select()
        .columns(DEFAULT_COLUMNS.map(|col| (EventAttendanceIden::Table, col)))
        .from(EventAttendanceIden::Table)
        .and_where(
            Expr::col((EventAttendanceIden::Table, EventAttendanceIden::Id)).eq(id.to_owned()),
        )
        .build_sqlx(PostgresQueryBuilder);

    let event_attendance = sqlx::query_as_with::<_, EventAttendance, _>(&sql, values)
        .fetch_one(db)
        .await
        .resolve_db_err("Event Attendance")?;

    Ok(event_attendance)
}

#[instrument(err(Debug), skip(db))]
pub async fn get_by_event_and_user(
    db: &PgPool,
    event_id: &Uuid,
    user_id: &Uuid,
) -> Result<EventAttendance, ComhairleError> {
    let (sql, values) = Query::select()
        .columns(DEFAULT_COLUMNS.map(|col| (EventAttendanceIden::Table, col)))
        .from(EventAttendanceIden::Table)
        .and_where(
            Expr::col((EventAttendanceIden::Table, EventAttendanceIden::EventId))
                .eq(event_id.to_owned()),
        )
        .and_where(
            Expr::col((EventAttendanceIden::Table, EventAttendanceIden::UserId))
                .eq(user_id.to_owned()),
        )
        .build_sqlx(PostgresQueryBuilder);

    let event_attendance = sqlx::query_as_with::<_, EventAttendance, _>(&sql, values)
        .fetch_one(db)
        .await
        .resolve_db_err("Event Attendance")?;

    Ok(event_attendance)
}

#[instrument(err(Debug), skip(db))]
pub async fn delete(db: &PgPool, id: &Uuid) -> Result<EventAttendance, ComhairleError> {
    let mut transaction = db.begin().await?;

    let (sql, values) = Query::delete()
        .from_table(EventAttendanceIden::Table)
        .and_where(Expr::col(EventAttendanceIden::Id).eq(id.to_owned()))
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let event_attendance = sqlx::query_as_with::<_, EventAttendance, _>(&sql, values)
        .fetch_one(&mut *transaction)
        .await?;

    // Delete scheduled_email records for this user
    scheduled_email::delete_for_event_attendee(
        &mut transaction,
        event_attendance.event_id,
        event_attendance.user_id,
    )
    .await?;

    transaction.commit().await?;

    Ok(event_attendance)
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;
    use crate::models::event::{self, CreateEvent, SignupMode};
    use crate::models::model_test_helpers::{
        get_random_conversation_id, get_random_user_id, setup_default_app_and_session,
    };

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_attendance_for_event_without_capacity(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id = get_random_user_id(&app, &mut session).await?;

        let create_event = CreateEvent {
            name: "test_event".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event = event::create(&pool, &conversation_id, &create_event).await?;

        let create_attendance = CreateEventAttendance {
            event_id: new_event.id,
            user_id,
            role: "participant".to_string(),
        };
        let attendance = create(&pool, &create_attendance).await?;

        assert_eq!(attendance.event_id, new_event.id, "incorrect event_id");
        assert_eq!(attendance.user_id, user_id, "incorrect user_id");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_attendance_for_event_with_capacity(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id = get_random_user_id(&app, &mut session).await?;

        let create_event = CreateEvent {
            name: "test_event".to_string(),
            capacity: Some(10),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event = event::create(&pool, &conversation_id, &create_event).await?;

        let create_attendance = CreateEventAttendance {
            event_id: new_event.id,
            user_id,
            role: "participant".to_string(),
        };
        let attendance = create(&pool, &create_attendance).await?;

        assert_eq!(attendance.event_id, new_event.id, "incorrect event_id");
        assert_eq!(attendance.user_id, user_id, "incorrect user_id");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_only_check_capacity_against_participant_attendees(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id_1 = get_random_user_id(&app, &mut session).await?;
        let user_id_2 = get_random_user_id(&app, &mut session).await?;
        let user_id_3 = get_random_user_id(&app, &mut session).await?;
        let user_id_4 = get_random_user_id(&app, &mut session).await?;
        let user_id_5 = get_random_user_id(&app, &mut session).await?;
        let user_id_6 = get_random_user_id(&app, &mut session).await?;

        let create_event = CreateEvent {
            name: "test_event".to_string(),
            capacity: Some(3),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event = event::create(&pool, &conversation_id, &create_event).await?;

        let create_attendance_1 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_1,
            role: "participant".to_string(),
        };
        let create_attendance_2 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_2,
            role: "participant".to_string(),
        };
        let create_attendance_3 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_3,
            role: "participant".to_string(),
        };
        let create_attendance_4 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_4,
            role: "facilitator".to_string(),
        };
        let create_attendance_5 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_5,
            role: "participant".to_string(),
        };
        let create_attendance_6 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_6,
            role: "something_different".to_string(),
        };
        let _ = create(&pool, &create_attendance_1).await?;
        let _ = create(&pool, &create_attendance_2).await?;
        let _ = create(&pool, &create_attendance_3).await?;
        let attendance_4 = create(&pool, &create_attendance_4).await?;
        let err = create(&pool, &create_attendance_5).await.unwrap_err();
        let attendance_6 = create(&pool, &create_attendance_6).await?;

        assert_eq!(
            attendance_4.event_id, new_event.id,
            "facilitator attendance not successful"
        );
        match err {
            ComhairleError::EventAtCapacity => (),
            _ => panic!("incorrect error type"),
        };
        assert_eq!(
            attendance_6.event_id, new_event.id,
            "post error attendance not successful"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn user_cannot_attend_same_event_twice(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id = get_random_user_id(&app, &mut session).await?;

        let create_event = CreateEvent {
            name: "test_event".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event = event::create(&pool, &conversation_id, &create_event).await?;

        let create_attendance = CreateEventAttendance {
            event_id: new_event.id,
            user_id,
            role: "participant".to_string(),
        };
        let _ = create(&pool, &create_attendance).await?;

        let create_attendance = CreateEventAttendance {
            event_id: new_event.id,
            user_id,
            role: "participant".to_string(),
        };
        let err = create(&pool, &create_attendance).await.unwrap_err();

        match err {
            ComhairleError::UserAlreadyRegisteredForEvent(message) => {
                assert!(
                    message.contains(&new_event.id.to_string()),
                    "missing event_id"
                );
            }
            _ => panic!("Expected UserAlreadyRegisteredForEvent"),
        };

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn transaction_will_not_lock_on_failure(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id_1 = get_random_user_id(&app, &mut session).await?;
        let user_id_2 = get_random_user_id(&app, &mut session).await?;

        let create_event_1 = CreateEvent {
            name: "test_event_1".to_string(),
            capacity: Some(1),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let create_event_2 = CreateEvent {
            name: "test_event_2".to_string(),
            capacity: Some(1),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event_1 = event::create(&pool, &conversation_id, &create_event_1).await?;
        let new_event_2 = event::create(&pool, &conversation_id, &create_event_2).await?;

        let create_attendance_1 = CreateEventAttendance {
            event_id: new_event_1.id,
            user_id: user_id_1,
            role: "participant".to_string(),
        };
        let create_attendance_2 = CreateEventAttendance {
            event_id: new_event_1.id,
            user_id: user_id_2,
            role: "participant".to_string(),
        };
        let create_attendance_3 = CreateEventAttendance {
            event_id: new_event_2.id,
            user_id: user_id_1,
            role: "facilitator".to_string(),
        };

        let _ = create(&pool, &create_attendance_1).await?;
        // Fails because event is at capacity
        let _ = create(&pool, &create_attendance_2).await.unwrap_err();
        // Create attendance for different event to check lock is released
        let attendance = create(&pool, &create_attendance_3).await?;

        assert_eq!(attendance.role, "facilitator".to_string(), "incorrect role");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn existing_attendee_of_a_full_event_is_told_they_are_registered(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id = get_random_user_id(&app, &mut session).await?;

        let create_event = CreateEvent {
            name: "test_event".to_string(),
            capacity: Some(1),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event = event::create(&pool, &conversation_id, &create_event).await?;

        let create_attendance = CreateEventAttendance {
            event_id: new_event.id,
            user_id,
            role: "participant".to_string(),
        };

        let _ = create(&pool, &create_attendance).await?;
        let repeat = create(&pool, &create_attendance).await.unwrap_err();

        assert!(
            matches!(repeat, ComhairleError::UserAlreadyRegisteredForEvent(_)),
            "incorrect error: {repeat}"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_update_attendance(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id = get_random_user_id(&app, &mut session).await?;

        let create_event = CreateEvent {
            name: "test_event".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event = event::create(&pool, &conversation_id, &create_event).await?;

        let create_attendance = CreateEventAttendance {
            event_id: new_event.id,
            user_id,
            role: "participant".to_string(),
        };
        let attendance = create(&pool, &create_attendance).await?;

        let update_attendance = UpdateEventAttendance {
            role: Some("facilitator".to_string()),
        };
        let updated_attendance = update(&pool, &attendance.id, &update_attendance).await?;

        assert_eq!(updated_attendance.id, attendance.id, "ids do not match");
        assert_eq!(
            updated_attendance.role,
            "facilitator".to_string(),
            "role was not updated"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_get_attendance_by_id(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id = get_random_user_id(&app, &mut session).await?;

        let create_event = CreateEvent {
            name: "test_event".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event = event::create(&pool, &conversation_id, &create_event).await?;

        let create_attendance = CreateEventAttendance {
            event_id: new_event.id,
            user_id,
            role: "participant".to_string(),
        };
        let attendance = create(&pool, &create_attendance).await?;

        let get_attendance = get_by_id(&pool, &attendance.id).await?;

        assert_eq!(get_attendance.id, attendance.id, "ids do not match");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_get_attendance_by_user_id(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id = get_random_user_id(&app, &mut session).await?;

        let create_event = CreateEvent {
            name: "test_event".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event = event::create(&pool, &conversation_id, &create_event).await?;

        let create_attendance = CreateEventAttendance {
            event_id: new_event.id,
            user_id,
            role: "participant".to_string(),
        };
        let attendance = create(&pool, &create_attendance).await?;

        let get_attendance = get_by_event_and_user(&pool, &new_event.id, &user_id).await?;

        assert_eq!(get_attendance.id, attendance.id, "ids do not match");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_attendance(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id_1 = get_random_user_id(&app, &mut session).await?;
        let user_id_2 = get_random_user_id(&app, &mut session).await?;
        let user_id_3 = get_random_user_id(&app, &mut session).await?;

        let create_event = CreateEvent {
            name: "test_event".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event = event::create(&pool, &conversation_id, &create_event).await?;

        let create_attendance_1 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_1,
            role: "participant".to_string(),
        };
        let create_attendance_2 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_2,
            role: "participant".to_string(),
        };
        let create_attendance_3 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_3,
            role: "facilitator".to_string(),
        };
        let _ = create(&pool, &create_attendance_1).await?;
        let _ = create(&pool, &create_attendance_2).await?;
        let _ = create(&pool, &create_attendance_3).await?;

        let page_options = PageOptions {
            offset: None,
            limit: None,
        };
        let filter_options = EventAttendanceFilterOptions { role: None };
        let order_options = EventAttendanceOrderOptions { created_at: None };
        let results = list(
            &pool,
            new_event.id,
            page_options,
            filter_options,
            order_options,
        )
        .await?;

        assert_eq!(results.total, 3, "incorrect total");
        assert_eq!(
            results.records[2].role,
            "facilitator".to_string(),
            "incorrect role type"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_filter_attendance_by_role(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id_1 = get_random_user_id(&app, &mut session).await?;
        let user_id_2 = get_random_user_id(&app, &mut session).await?;
        let user_id_3 = get_random_user_id(&app, &mut session).await?;
        let user_id_4 = get_random_user_id(&app, &mut session).await?;

        let create_event = CreateEvent {
            name: "test_event".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event = event::create(&pool, &conversation_id, &create_event).await?;

        let create_attendance_1 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_1,
            role: "participant".to_string(),
        };
        let create_attendance_2 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_2,
            role: "participant".to_string(),
        };
        let create_attendance_3 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_3,
            role: "facilitator".to_string(),
        };
        let create_attendance_4 = CreateEventAttendance {
            event_id: new_event.id,
            user_id: user_id_4,
            role: "facilitator".to_string(),
        };
        let _ = create(&pool, &create_attendance_1).await?;
        let _ = create(&pool, &create_attendance_2).await?;
        let _ = create(&pool, &create_attendance_3).await?;
        let _ = create(&pool, &create_attendance_4).await?;

        let page_options = PageOptions {
            offset: None,
            limit: None,
        };
        let filter_options = EventAttendanceFilterOptions {
            role: Some("facilitator".to_string()),
        };
        let order_options = EventAttendanceOrderOptions { created_at: None };
        let results = list(
            &pool,
            new_event.id,
            page_options,
            filter_options,
            order_options,
        )
        .await?;

        assert_eq!(results.total, 2, "incorrect total");
        assert!(
            results.records.iter().all(|e| e.role == "facilitator"),
            "not all attendances have facilitator role"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_delete_attendance(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id = get_random_user_id(&app, &mut session).await?;

        let create_event = CreateEvent {
            name: "test_event".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event = event::create(&pool, &conversation_id, &create_event).await?;

        let create_attendance = CreateEventAttendance {
            event_id: new_event.id,
            user_id,
            role: "participant".to_string(),
        };
        let attendance = create(&pool, &create_attendance).await?;
        let _ = delete(&pool, &attendance.id).await?;

        let err = get_by_id(&pool, &attendance.id).await.unwrap_err();

        match err {
            ComhairleError::ResourceNotFound(e) => {
                assert_eq!(e, "Event Attendance".to_string(), "incorrect error message");
            }
            _ => panic!("Expected ResourceNotFound error"),
        }

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_delete_attendee_scheduled_emails_with_attendance(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id = get_random_user_id(&app, &mut session).await?;
        let other_user_id = get_random_user_id(&app, &mut session).await?;

        let event = event::create(
            &pool,
            &conversation_id,
            &CreateEvent {
                name: "test_event".to_string(),
                signup_mode: SignupMode::Invite,
                ..Default::default()
            },
        )
        .await?;
        let attendance = create(
            &pool,
            &CreateEventAttendance {
                event_id: event.id,
                user_id,
                role: "participant".to_string(),
            },
        )
        .await?;

        let reminder = scheduled_email::create(
            &pool,
            scheduled_email::test_event_reminder("user@test.com", event.id, user_id),
        )
        .await?;
        let other_attendee_reminder = scheduled_email::create(
            &pool,
            scheduled_email::test_event_reminder("other@test.com", event.id, other_user_id),
        )
        .await?;

        delete(&pool, &attendance.id).await?;

        assert!(
            scheduled_email::get_by_id(&pool, reminder.id)
                .await
                .is_err(),
            "attendee's reminder still exists"
        );
        assert!(
            scheduled_email::get_by_id(&pool, other_attendee_reminder.id)
                .await
                .is_ok(),
            "other attendee's reminder was deleted"
        );

        Ok(())
    }
}
