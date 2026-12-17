use std::sync::Arc;

use chrono::{DateTime, Utc};
#[cfg(test)]
use fake::Dummy;
use schemars::JsonSchema;
use sea_query::{Expr, PostgresQueryBuilder, Query, SelectStatement, SimpleExpr, enum_def};
use sea_query_binder::SqlxBinder;
use serde::{Deserialize, Serialize};
use sqlx::encode::IsNull;
use sqlx::prelude::{FromRow, Type};
use sqlx::{Decode, Encode, PgConnection, PgPool, Postgres, query_as_with};
use sqlx_postgres::{PgArgumentBuffer, PgTypeInfo, PgValueRef};
use tracing::{info, instrument};
use uuid::Uuid;

use crate::ComhairleState;
use crate::error::ComhairleError;
use crate::models::invites::{self, InviteStatus};
use crate::models::pagination::{Order, PageOptions, PaginatedResults};
use crate::models::{SqlxResultExt, event, event_attendance, users};

#[derive(Serialize, Deserialize, Debug, FromRow, Clone, JsonSchema)]
#[enum_def(table_name = "scheduled_email")]
pub struct ScheduledEmail {
    pub id: Uuid,
    pub user_email: String,
    pub email_config: ScheduledEmailConfig,
    pub status: EmailStatus,
    pub send_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone)]
pub struct ScheduledEmailConfig {
    pub template: EmailTemplate,
}

#[derive(Serialize, Deserialize, JsonSchema, Debug, Clone)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EmailTemplate {
    /// Reminders sent to registered event attendees
    EventReminder {
        event_id: Uuid,
        recipient_id: Uuid,
        owner_id: Uuid,
        locale: String,
    },
    /// Reminders for invitees who have not accepted their invite or registered
    /// for the event.
    EventInviteReminder {
        event_id: Uuid,
        invite_id: Uuid,
        owner_id: Uuid,
        locale: String,
    },
}

impl EmailTemplate {
    pub async fn mailer_send(
        &self,
        email: &str,
        state: &Arc<ComhairleState>,
    ) -> Result<EmailStatus, ComhairleError> {
        match self {
            EmailTemplate::EventReminder {
                event_id,
                recipient_id,
                owner_id,
                locale,
            } => {
                let event = event::get_by_id(&state.db, event_id).await?;
                if event.has_started() {
                    return Ok(EmailStatus::Skipped);
                }

                state
                    .mailer
                    .send_event_reminder(state, email, *event_id, *recipient_id, *owner_id, locale)
                    .await?;

                Ok(EmailStatus::Sent)
            }
            EmailTemplate::EventInviteReminder {
                event_id,
                invite_id,
                owner_id,
                locale,
            } => {
                // Skip if the event has started, invite is no longer pending
                // or the invitee has registered, since attendees get their own
                // reminders. See ADR-0076.
                let event = event::get_by_id(&state.db, event_id).await?;
                if event.has_started() {
                    return Ok(EmailStatus::Skipped);
                }
                let invite = invites::get_by_id(&state.db, invite_id).await?;

                if invite.status != InviteStatus::Pending {
                    info!(
                        invite_id = %invite.id,
                        status = %invite.status,
                        "Invite no longer pending, skipping reminder"
                    );
                    return Ok(EmailStatus::Skipped);
                }

                if let Ok(user) = users::get_user_by_email(email, &state.db).await
                    && let Ok(attendance) =
                        event_attendance::get_by_event_and_user(&state.db, event_id, &user.id).await
                {
                    info!(attendance_id = %attendance.id, "User already registered for event, skipping invite reminder");
                    return Ok(EmailStatus::Skipped);
                }

                state
                    .mailer
                    .send_event_invite_reminder(
                        state, email, *event_id, invite.id, *owner_id, locale,
                    )
                    .await?;

                Ok(EmailStatus::Sent)
            }
        }
    }
}

impl std::fmt::Display for EmailTemplate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = match self {
            EmailTemplate::EventReminder { .. } | EmailTemplate::EventInviteReminder { .. } => {
                "event_reminder.html"
            }
        };
        write!(f, "{}", value)
    }
}

impl Type<Postgres> for ScheduledEmailConfig {
    fn type_info() -> PgTypeInfo {
        <serde_json::Value as Type<Postgres>>::type_info()
    }
}

impl<'q> Encode<'q, Postgres> for EmailTemplate {
    fn encode_by_ref(
        &self,
        buf: &mut PgArgumentBuffer,
    ) -> Result<IsNull, sqlx::error::BoxDynError> {
        let json = serde_json::to_value(self)?;
        <serde_json::Value as Encode<Postgres>>::encode(json, buf)
    }
}

impl<'r> Decode<'r, Postgres> for ScheduledEmailConfig {
    fn decode(value: PgValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        let json: serde_json::Value = Decode::<Postgres>::decode(value)?;
        Ok(serde_json::from_value(json)?)
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq, PartialOrd, sqlx::Type, Clone, JsonSchema)]
#[sqlx(type_name = "TEXT")]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(Dummy))]
pub enum EmailStatus {
    #[sqlx(rename = "pending")]
    Pending,
    #[sqlx(rename = "sent")]
    Sent,
    #[sqlx(rename = "failed")]
    Failed,
    #[sqlx(rename = "skipped")]
    Skipped,
    #[sqlx(rename = "sending")]
    Sending,
}

impl From<EmailStatus> for sea_query::Value {
    fn from(val: EmailStatus) -> Self {
        sea_query::Value::String(Some(Box::new(val.to_string())))
    }
}

impl std::fmt::Display for EmailStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = match self {
            EmailStatus::Pending => "pending",
            EmailStatus::Sent => "sent",
            EmailStatus::Failed => "failed",
            EmailStatus::Skipped => "skipped",
            EmailStatus::Sending => "sending",
        };
        write!(f, "{}", value)
    }
}

const DEFAULT_COLUMNS: [ScheduledEmailIden; 7] = [
    ScheduledEmailIden::Id,
    ScheduledEmailIden::UserEmail,
    ScheduledEmailIden::EmailConfig,
    ScheduledEmailIden::Status,
    ScheduledEmailIden::SendAt,
    ScheduledEmailIden::CreatedAt,
    ScheduledEmailIden::UpdatedAt,
];

impl ScheduledEmail {
    /// Convenience method for updating the status of a scheduled_email.
    pub async fn set_status(
        &self,
        db: &PgPool,
        status: EmailStatus,
    ) -> Result<Self, ComhairleError> {
        let (sql, values) = Query::update()
            .table(ScheduledEmailIden::Table)
            .value(ScheduledEmailIden::Status, status.to_string())
            .and_where(Expr::col(ScheduledEmailIden::Id).eq(self.id))
            .returning(Query::returning().columns(DEFAULT_COLUMNS))
            .build_sqlx(PostgresQueryBuilder);

        let scheduled_email = query_as_with(&sql, values).fetch_one(db).await?;

        Ok(scheduled_email)
    }
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct CreateScheduledEmail {
    pub user_email: String,
    pub send_at: DateTime<Utc>,
    pub email_config: ScheduledEmailConfig,
}

#[instrument(err(Debug), skip(db))]
pub async fn create(
    db: &PgPool,
    email: CreateScheduledEmail,
) -> Result<ScheduledEmail, ComhairleError> {
    let mut columns = vec![ScheduledEmailIden::UserEmail, ScheduledEmailIden::SendAt];
    let mut values: Vec<SimpleExpr> = vec![email.user_email.into(), email.send_at.into()];

    let email_config = serde_json::to_value(email.email_config)?;
    columns.push(ScheduledEmailIden::EmailConfig);
    values.push(email_config.into());

    let (sql, values) = Query::insert()
        .into_table(ScheduledEmailIden::Table)
        .columns(columns)
        .values(values)?
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let scheduled_email = query_as_with(&sql, values).fetch_one(db).await?;

    Ok(scheduled_email)
}

#[derive(Serialize, Deserialize, JsonSchema, Debug)]
pub struct UpdateScheduledEmail {
    status: Option<EmailStatus>,
}

impl UpdateScheduledEmail {
    fn to_values(&self) -> Vec<(ScheduledEmailIden, SimpleExpr)> {
        let mut values = vec![];

        if let Some(value) = &self.status {
            values.push((ScheduledEmailIden::Status, value.clone().into()))
        }

        values
    }
}

#[instrument(err(Debug), skip(db))]
pub async fn update(
    db: &PgPool,
    id: Uuid,
    update_email: UpdateScheduledEmail,
) -> Result<ScheduledEmail, ComhairleError> {
    let values = update_email.to_values();

    if values.is_empty() {
        return Err(ComhairleError::NoValidUpdates);
    }

    let (sql, values) = Query::update()
        .table(ScheduledEmailIden::Table)
        .values(values)
        .and_where(Expr::col(ScheduledEmailIden::Id).eq(id))
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let email = query_as_with(&sql, values).fetch_one(db).await?;

    Ok(email)
}

#[instrument(err(Debug), skip(db))]
pub async fn reschedule_for_event(
    db: &mut PgConnection,
    event_id: Uuid,
    old_start_time: DateTime<Utc>,
    new_start_time: DateTime<Utc>,
) -> Result<Vec<ScheduledEmail>, ComhairleError> {
    let (sql, values) = Query::update()
        .table(ScheduledEmailIden::Table)
        .value(
            ScheduledEmailIden::SendAt,
            Expr::cust_with_values(
                "send_at + ($1::timestamptz - $2::timestamptz)",
                [new_start_time, old_start_time],
            ),
        )
        .and_where(Expr::cust_with_values(
            "email_config @> $1",
            [serde_json::json!({ "template": { "event_id": event_id } })],
        ))
        .and_where(Expr::col(ScheduledEmailIden::Status).eq(EmailStatus::Pending.to_string()))
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let emails = query_as_with(&sql, values).fetch_all(&mut *db).await?;

    Ok(emails)
}

#[instrument(err(Debug), skip(db))]
pub async fn get_by_id(db: &PgPool, id: Uuid) -> Result<ScheduledEmail, ComhairleError> {
    let (sql, values) = Query::select()
        .from(ScheduledEmailIden::Table)
        .columns(DEFAULT_COLUMNS)
        .and_where(Expr::col(ScheduledEmailIden::Id).eq(id))
        .build_sqlx(PostgresQueryBuilder);

    let email = query_as_with(&sql, values)
        .fetch_one(db)
        .await
        .resolve_db_err("Scheduled Email")?;

    Ok(email)
}

/// Claims a scheduled_email for processing by marking as `sending`, preventing
/// scheduled_emails picked up by multiple worker jobs being sent more than once.
#[instrument(err(Debug), skip(db))]
pub async fn claim_for_sending(
    db: &PgPool,
    id: Uuid,
) -> Result<Option<ScheduledEmail>, ComhairleError> {
    let (sql, values) = Query::update()
        .table(ScheduledEmailIden::Table)
        .value(ScheduledEmailIden::Status, EmailStatus::Sending.to_string())
        .and_where(Expr::col(ScheduledEmailIden::Id).eq(id))
        .and_where(Expr::col(ScheduledEmailIden::Status).eq(EmailStatus::Pending.to_string()))
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let email = query_as_with(&sql, values)
        .fetch_optional(db)
        .await
        .resolve_db_err("Scheduled Email")?;

    Ok(email)
}

#[derive(Deserialize, Debug, Default, JsonSchema)]
pub struct ScheduledEmailFilterOptions {
    pub user_email: Option<String>,
}

impl ScheduledEmailFilterOptions {
    fn apply(&self, mut query: SelectStatement) -> SelectStatement {
        if let Some(user_email) = &self.user_email {
            query = query
                .and_where(
                    Expr::col((ScheduledEmailIden::Table, ScheduledEmailIden::UserEmail))
                        .eq(user_email.to_owned()),
                )
                .to_owned();
        }

        query
    }
}

#[derive(Deserialize, Debug, Default, JsonSchema)]
pub struct ScheduledEmailOrderOptions {
    pub created_at: Option<Order>,
    pub send_at: Option<Order>,
}

impl ScheduledEmailOrderOptions {
    fn apply(&self, mut query: SelectStatement) -> SelectStatement {
        if let Some(order) = &self.created_at {
            query = query
                .order_by(
                    (ScheduledEmailIden::Table, ScheduledEmailIden::CreatedAt),
                    order.into(),
                )
                .to_owned();
        }
        if let Some(order) = &self.send_at {
            query = query
                .order_by(
                    (ScheduledEmailIden::Table, ScheduledEmailIden::SendAt),
                    order.into(),
                )
                .to_owned();
        }

        query
    }
}

#[instrument(err(Debug), skip(db))]
pub async fn list(
    db: &PgPool,
    page_options: PageOptions,
    filter_options: ScheduledEmailFilterOptions,
    order_options: ScheduledEmailOrderOptions,
) -> Result<PaginatedResults<ScheduledEmail>, ComhairleError> {
    let query = Query::select()
        .from(ScheduledEmailIden::Table)
        .columns(DEFAULT_COLUMNS.map(|col| (ScheduledEmailIden::Table, col)))
        .to_owned();

    let query = filter_options.apply(query);
    let query = order_options.apply(query);

    let emails = page_options.fetch_paginated_results(db, query).await?;

    Ok(emails)
}

/// Pedning emails due before now + look_ahead, including overdue ones, so
/// emails missed between pools are still sent.
#[instrument(err(Debug), skip(db))]
pub async fn list_due_scheduled_emails(
    db: &PgPool,
    look_ahead: chrono::Duration,
) -> Result<Vec<ScheduledEmail>, ComhairleError> {
    let (sql, values) = Query::select()
        .from(ScheduledEmailIden::Table)
        .columns(DEFAULT_COLUMNS)
        .and_where(Expr::col(ScheduledEmailIden::Status).eq(EmailStatus::Pending.to_string()))
        .and_where(Expr::col(ScheduledEmailIden::SendAt).lte(Utc::now() + look_ahead))
        .build_sqlx(PostgresQueryBuilder);

    let scheduled_emails = query_as_with(&sql, values).fetch_all(db).await?;

    Ok(scheduled_emails)
}

/// Replaces any pending `EventInviteReminder`s for this email and event with
/// new ones tied to `invite_id`.
///
/// The same email can be invited to an event more than once. Replacing instead
/// of adding means the recipient gets one set of reminders, from their latest
/// invite. Runs a delete then an insert, so call it inside a transaction.
#[instrument(err(Debug), skip(db))]
pub async fn replace_event_invite_reminders(
    db: &mut PgConnection,
    recipient_email: &str,
    event_id: Uuid,
    event_start: DateTime<Utc>,
    invite_id: Uuid,
    owner_id: Uuid,
    locale: &str,
) -> Result<Vec<ScheduledEmail>, ComhairleError> {
    let recipient_email = recipient_email.to_lowercase();

    delete_matching(
        db,
        serde_json::json!({
            "template": {
                "type": "event_invite_reminder",
                "event_id": event_id
            }
        }),
        [
            Expr::col(ScheduledEmailIden::Status).eq(EmailStatus::Pending),
            Expr::col(ScheduledEmailIden::UserEmail).eq(recipient_email.clone()),
        ],
    )
    .await?;

    let now = Utc::now();
    let send_times: Vec<DateTime<Utc>> = [chrono::Duration::hours(24), chrono::Duration::hours(2)]
        .into_iter()
        .map(|offset| event_start - offset)
        .filter(|send_time| *send_time > now)
        .collect();

    if send_times.is_empty() {
        return Ok(vec![]);
    }

    let email_config = serde_json::to_value(ScheduledEmailConfig {
        template: EmailTemplate::EventInviteReminder {
            event_id,
            invite_id,
            owner_id,
            locale: locale.to_string(),
        },
    })?;

    let mut insert = Query::insert()
        .into_table(ScheduledEmailIden::Table)
        .columns([
            ScheduledEmailIden::UserEmail,
            ScheduledEmailIden::SendAt,
            ScheduledEmailIden::EmailConfig,
        ])
        .to_owned();

    for send_at in send_times {
        insert.values([
            recipient_email.clone().into(),
            send_at.into(),
            email_config.clone().into(),
        ])?;
    }

    let (sql, values) = insert
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let reminders = query_as_with(&sql, values).fetch_all(&mut *db).await?;

    Ok(reminders)
}

#[instrument(err(Debug), skip(db))]
pub async fn delete(db: &PgPool, id: Uuid) -> Result<ScheduledEmail, ComhairleError> {
    let (sql, values) = Query::delete()
        .from_table(ScheduledEmailIden::Table)
        .and_where(Expr::col(ScheduledEmailIden::Id).eq(id))
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let email = query_as_with(&sql, values).fetch_one(db).await?;

    Ok(email)
}

/// `event_id` lives inside the JSONB template, so there is no cascade from `event`.
#[instrument(err(Debug), skip(db))]
pub async fn delete_for_event(db: &mut PgConnection, event_id: Uuid) -> Result<(), ComhairleError> {
    delete_matching(
        db,
        serde_json::json!({ "template": { "event_id": event_id }}),
        [],
    )
    .await
}

/// `recipient_id` lives inside the JSONB template, so there is no cascade from `event_attendance`.
#[instrument(err(Debug), skip(db))]
pub async fn delete_for_event_attendee(
    db: &mut PgConnection,
    event_id: Uuid,
    user_id: Uuid,
) -> Result<(), ComhairleError> {
    delete_matching(
        db,
        serde_json::json!({ "template": { "event_id": event_id, "recipient_id": user_id }}),
        [],
    )
    .await
}

#[instrument(err(Debug), skip(db))]
pub async fn delete_matching(
    db: &mut PgConnection,
    template: serde_json::Value,
    conditions: impl IntoIterator<Item = SimpleExpr> + std::fmt::Debug,
) -> Result<(), ComhairleError> {
    let mut query = Query::delete()
        .from_table(ScheduledEmailIden::Table)
        .and_where(Expr::cust_with_values("email_config @> $1", [template]))
        .to_owned();

    for condition in conditions {
        query.and_where(condition);
    }

    let (sql, values) = query.build_sqlx(PostgresQueryBuilder);
    sqlx::query_with(&sql, values).execute(db).await?;

    Ok(())
}

#[cfg(test)]
pub(crate) fn test_event_reminder(
    user_email: &str,
    event_id: Uuid,
    recipient_id: Uuid,
) -> CreateScheduledEmail {
    CreateScheduledEmail {
        user_email: user_email.to_string(),
        send_at: Utc::now() + chrono::Duration::days(1),
        email_config: ScheduledEmailConfig {
            template: EmailTemplate::EventReminder {
                event_id,
                recipient_id,
                owner_id: Uuid::new_v4(),
                locale: "en".to_string(),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use chrono::TimeZone;

    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_scheduled_email(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let params = CreateScheduledEmail {
            user_email: "test@test.com".to_string(),
            send_at: Utc::now() + chrono::Duration::days(1),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventReminder {
                    event_id: Uuid::new_v4(),
                    recipient_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        };

        let email = create(&pool, params).await?;

        assert_eq!(
            email.user_email,
            "test@test.com".to_string(),
            "incorrect user_email"
        );
        assert!(email.send_at > Utc::now(), "send_at not in the future");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_update_scheduled_email(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let params = CreateScheduledEmail {
            user_email: "test@test.com".to_string(),
            send_at: Utc::now() + chrono::Duration::days(1),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventReminder {
                    event_id: Uuid::new_v4(),
                    recipient_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        };

        let email = create(&pool, params).await?;

        assert_eq!(
            email.status,
            EmailStatus::Pending,
            "incorrect status before update"
        );

        let update_params = UpdateScheduledEmail {
            status: Some(EmailStatus::Sent),
        };
        let email = update(&pool, email.id, update_params).await?;

        assert_eq!(
            email.status,
            EmailStatus::Sent,
            "incorrect status after update"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_claim_pending_email_only_once(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let email = create(
            &pool,
            test_event_reminder("test@user.com", Uuid::new_v4(), Uuid::new_v4()),
        )
        .await?;

        let claimed = claim_for_sending(&pool, email.id).await?.unwrap();

        assert_eq!(claimed.status, EmailStatus::Sending, "not marked sending");
        assert!(
            claim_for_sending(&pool, email.id).await?.is_none(),
            "claimed twice"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_only_claim_pending_email(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let email = create(
            &pool,
            test_event_reminder("test@user.com", Uuid::new_v4(), Uuid::new_v4()),
        )
        .await?;

        email.set_status(&pool, EmailStatus::Sent).await?;

        assert!(
            claim_for_sending(&pool, email.id).await?.is_none(),
            "claimed sent email"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_get_scheduled_email_by_id(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let params = CreateScheduledEmail {
            user_email: "test@test.com".to_string(),
            send_at: Utc::now() + chrono::Duration::days(1),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventReminder {
                    event_id: Uuid::new_v4(),
                    recipient_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        };

        let created_email = create(&pool, params).await?;

        let email = get_by_id(&pool, created_email.id).await?;

        assert_eq!(
            email.user_email,
            "test@test.com".to_string(),
            "incorrect user_email"
        );
        assert!(email.send_at > Utc::now(), "send_at not in the future");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_scheduled_emails(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let params_1 = CreateScheduledEmail {
            user_email: "user-1@test.com".to_string(),
            send_at: Utc::now() + chrono::Duration::days(1),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventReminder {
                    event_id: Uuid::new_v4(),
                    recipient_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        };
        let params_2 = CreateScheduledEmail {
            user_email: "user-2@test.com".to_string(),
            send_at: Utc::now() + chrono::Duration::days(2),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventReminder {
                    event_id: Uuid::new_v4(),
                    recipient_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        };
        let params_3 = CreateScheduledEmail {
            user_email: "user-1@test.com".to_string(),
            send_at: Utc::now() + chrono::Duration::days(2),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventReminder {
                    event_id: Uuid::new_v4(),
                    recipient_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        };

        let email_1 = create(&pool, params_1).await?;
        create(&pool, params_2).await?;
        let email_3 = create(&pool, params_3).await?;

        let page_options = PageOptions {
            offset: None,
            limit: None,
        };
        let filter_options = ScheduledEmailFilterOptions {
            user_email: Some("user-1@test.com".to_string()),
        };
        let order_options = ScheduledEmailOrderOptions {
            ..Default::default()
        };
        let results = list(&pool, page_options, filter_options, order_options).await?;

        assert_eq!(results.total, 2, "incorrect total");
        assert!(
            results.records.iter().any(|e| e.id == email_1.id),
            "missing first email"
        );
        assert!(
            results.records.iter().any(|e| e.id == email_3.id),
            "missing third email"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_due_and_overdue_scheduled_emails(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let params_23_hours = CreateScheduledEmail {
            user_email: "user-1@test.com".to_string(),
            send_at: Utc::now() + chrono::Duration::hours(23),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventReminder {
                    event_id: Uuid::new_v4(),
                    recipient_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        };
        let params_2_days = CreateScheduledEmail {
            user_email: "user-2@test.com".to_string(),
            send_at: Utc::now() + chrono::Duration::days(2),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventReminder {
                    event_id: Uuid::new_v4(),
                    recipient_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        };
        let params_past = CreateScheduledEmail {
            user_email: "user-1@test.com".to_string(),
            send_at: Utc::now() - chrono::Duration::days(1),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventReminder {
                    event_id: Uuid::new_v4(),
                    recipient_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        };
        let params_sent = CreateScheduledEmail {
            user_email: "user-1@test.com".to_string(),
            send_at: Utc::now() + chrono::Duration::minutes(15),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventReminder {
                    event_id: Uuid::new_v4(),
                    recipient_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        };
        let params_30_mins = CreateScheduledEmail {
            user_email: "user-1@test.com".to_string(),
            send_at: Utc::now() + chrono::Duration::minutes(30),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventReminder {
                    event_id: Uuid::new_v4(),
                    recipient_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        };

        create(&pool, params_23_hours).await?;
        create(&pool, params_2_days).await?;
        let email_past = create(&pool, params_past).await?;
        let email_sent = create(&pool, params_sent).await?;
        email_sent.set_status(&pool, EmailStatus::Sent).await?;

        let email_30_mins = create(&pool, params_30_mins).await?;

        let results_2_hours = list_due_scheduled_emails(&pool, chrono::Duration::hours(2)).await?;

        assert_eq!(results_2_hours.len(), 2, "incorrect total for 2 hours");
        assert!(
            results_2_hours.iter().any(|e| e.id == email_30_mins.id),
            "missing 30 minute email"
        );
        assert!(
            results_2_hours.iter().any(|e| e.id == email_past.id),
            "missing overdue email"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_delete_scheduled_email_by_id(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let params = CreateScheduledEmail {
            user_email: "test@test.com".to_string(),
            send_at: Utc::now() + chrono::Duration::days(1),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventReminder {
                    event_id: Uuid::new_v4(),
                    recipient_id: Uuid::new_v4(),
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        };

        let created_email = create(&pool, params).await?;

        delete(&pool, created_email.id).await?;

        let err = get_by_id(&pool, created_email.id).await.unwrap_err();

        match err {
            ComhairleError::ResourceNotFound(e) => {
                assert_eq!(e, "Scheduled Email".to_string(), "incorrect error message");
            }
            _ => panic!("Expected ResourceNotFound error"),
        }

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_delete_all_scheduled_emails_for_event(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let event_id = Uuid::new_v4();
        let user_1 = Uuid::new_v4();
        let user_2 = Uuid::new_v4();

        let user_1_reminder = create(
            &pool,
            test_event_reminder("user-1@test.com", event_id, user_1),
        )
        .await?;
        let user_2_reminder = create(
            &pool,
            test_event_reminder("user-2@test.com", event_id, user_2),
        )
        .await?;
        let other_event_reminder = create(
            &pool,
            test_event_reminder("user-1@test.com", Uuid::new_v4(), user_1),
        )
        .await?;

        let mut conn = pool.acquire().await?;
        delete_for_event(&mut conn, event_id).await?;

        assert!(
            get_by_id(&pool, user_1_reminder.id).await.is_err(),
            "first recipient's reminder not deleted"
        );
        assert!(
            get_by_id(&pool, user_2_reminder.id).await.is_err(),
            "second recipient's reminder not deleted"
        );
        assert!(
            get_by_id(&pool, other_event_reminder.id).await.is_ok(),
            "other event's reminder was deleted"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_delete_only_attendee_scheduled_emails_for_event(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let event_id = Uuid::new_v4();
        let attendee = Uuid::new_v4();
        let other_attendee = Uuid::new_v4();

        let attendee_reminder = create(
            &pool,
            test_event_reminder("attendee@test.com", event_id, attendee),
        )
        .await?;
        let other_attendee_reminder = create(
            &pool,
            test_event_reminder("other@test.com", event_id, other_attendee),
        )
        .await?;
        let attendee_other_event_reminder = create(
            &pool,
            test_event_reminder("attendee@test.com", Uuid::new_v4(), attendee),
        )
        .await?;

        let mut conn = pool.acquire().await?;
        delete_for_event_attendee(&mut conn, event_id, attendee).await?;

        assert!(
            get_by_id(&pool, attendee_reminder.id).await.is_err(),
            "attendee's reminder not deleted"
        );
        assert!(
            get_by_id(&pool, other_attendee_reminder.id).await.is_ok(),
            "other attendee's reminder was deleted"
        );
        assert!(
            get_by_id(&pool, attendee_other_event_reminder.id)
                .await
                .is_ok(),
            "attendee's reminder for another event was deleted"
        );

        Ok(())
    }

    fn reminder_at(event_id: Uuid, send_at: DateTime<Utc>) -> CreateScheduledEmail {
        CreateScheduledEmail {
            send_at,
            ..test_event_reminder("user@test.com", event_id, Uuid::new_v4())
        }
    }

    fn old_and_new_start(days_moved: i64) -> (DateTime<Utc>, DateTime<Utc>) {
        let old_start = Utc.with_ymd_and_hms(2030, 1, 10, 18, 0, 0).unwrap();
        (old_start, old_start + chrono::Duration::days(days_moved))
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_shift_pending_reminders_when_event_moves_later(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let event_id = Uuid::new_v4();
        let (old_start, new_start) = old_and_new_start(7);
        let offsets = [
            chrono::Duration::hours(24),
            chrono::Duration::hours(2),
            chrono::Duration::hours(30) + chrono::Duration::minutes(17),
        ];

        let mut reminder_ids = Vec::new();
        for offset in offsets {
            let reminder = create(&pool, reminder_at(event_id, old_start - offset)).await?;
            reminder_ids.push(reminder.id);
        }

        let mut conn = pool.acquire().await?;
        let rescheduled = reschedule_for_event(&mut conn, event_id, old_start, new_start).await?;

        assert_eq!(
            rescheduled.len(),
            3,
            "incorrect number of rescheduled emails"
        );
        for (id, offset) in reminder_ids.iter().zip(offsets) {
            assert_eq!(
                get_by_id(&pool, *id).await?.send_at,
                new_start - offset,
                "reminder did not keep its offset from the new start time"
            );
        }

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_shift_pending_reminders_when_event_moves_earlier(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let event_id = Uuid::new_v4();
        let (old_start, new_start) = old_and_new_start(-3);
        let reminder = create(
            &pool,
            reminder_at(event_id, old_start - chrono::Duration::hours(24)),
        )
        .await?;

        let mut conn = pool.acquire().await?;
        reschedule_for_event(&mut conn, event_id, old_start, new_start).await?;

        assert_eq!(
            get_by_id(&pool, reminder.id).await?.send_at,
            new_start - chrono::Duration::hours(24),
            "reminder not moved earlier with event"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_not_reschedule_sent_reminders(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let event_id = Uuid::new_v4();
        let (old_start, new_start) = old_and_new_start(7);
        let sent_reminder = create(
            &pool,
            reminder_at(event_id, old_start - chrono::Duration::hours(24)),
        )
        .await?;
        sent_reminder.set_status(&pool, EmailStatus::Sent).await?;

        let mut conn = pool.acquire().await?;
        let rescheduled = reschedule_for_event(&mut conn, event_id, old_start, new_start).await?;

        assert!(rescheduled.is_empty(), "sent reminder was rescheduled");
        assert_eq!(
            get_by_id(&pool, sent_reminder.id).await?.send_at,
            sent_reminder.send_at,
            "sent reminder's send_at changed"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_not_reschedule_other_event_reminders(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (old_start, new_start) = old_and_new_start(7);
        let other_event_reminder = create(
            &pool,
            reminder_at(Uuid::new_v4(), old_start - chrono::Duration::hours(24)),
        )
        .await?;

        let mut conn = pool.acquire().await?;
        reschedule_for_event(&mut conn, Uuid::new_v4(), old_start, new_start).await?;

        assert_eq!(
            get_by_id(&pool, other_event_reminder.id).await?.send_at,
            other_event_reminder.send_at,
            "other event's reminder was rescheduled"
        );

        Ok(())
    }

    const INVITEE: &str = "invitee@test.com";

    fn event_start() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2030, 1, 10, 18, 0, 0).unwrap()
    }

    fn test_invite_reminder(
        user_email: &str,
        event_id: Uuid,
        invite_id: Uuid,
    ) -> CreateScheduledEmail {
        CreateScheduledEmail {
            user_email: user_email.to_string(),
            send_at: event_start() - chrono::Duration::hours(24),
            email_config: ScheduledEmailConfig {
                template: EmailTemplate::EventInviteReminder {
                    event_id,
                    invite_id,
                    owner_id: Uuid::new_v4(),
                    locale: "en".to_string(),
                },
            },
        }
    }

    async fn replace_for(
        pool: &PgPool,
        email: &str,
        event_id: Uuid,
        invite_id: Uuid,
    ) -> Result<Vec<ScheduledEmail>, ComhairleError> {
        let mut conn = pool.acquire().await?;
        replace_event_invite_reminders(
            &mut conn,
            email,
            event_id,
            event_start(),
            invite_id,
            Uuid::new_v4(),
            "en",
        )
        .await
    }

    async fn count_for_email(pool: &PgPool, email: &str) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar("SELECT count(*) FROM scheduled_email WHERE user_email = $1")
            .bind(email)
            .fetch_one(pool)
            .await
    }

    fn invite_id_of(reminder: &ScheduledEmail) -> Uuid {
        let EmailTemplate::EventInviteReminder { invite_id, .. } = reminder.email_config.template
        else {
            panic!("expected an EventInviteReminder template")
        };
        invite_id
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_only_delete_matching_rows_meeting_extra_conditions(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let event_id = Uuid::new_v4();
        let pending = create(
            &pool,
            test_event_reminder("a@test.com", event_id, Uuid::new_v4()),
        )
        .await?;
        let sent = create(
            &pool,
            test_event_reminder("b@test.com", event_id, Uuid::new_v4()),
        )
        .await?
        .set_status(&pool, EmailStatus::Sent)
        .await?;

        let mut conn = pool.acquire().await?;
        delete_matching(
            &mut conn,
            serde_json::json!({ "template": { "event_id": event_id } }),
            [Expr::col(ScheduledEmailIden::Status).eq(EmailStatus::Pending)],
        )
        .await?;

        assert!(
            get_by_id(&pool, pending.id).await.is_err(),
            "pending reminder not deleted"
        );
        assert!(
            get_by_id(&pool, sent.id).await.is_ok(),
            "sent reminder was deleted"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_invite_reminders_before_event(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let invite_id = Uuid::new_v4();

        let mut reminders =
            replace_for(&pool, "Invitee@Test.com", Uuid::new_v4(), invite_id).await?;
        reminders.sort_by_key(|r| r.send_at);

        let send_times: Vec<_> = reminders.iter().map(|r| r.send_at).collect();
        assert_eq!(
            send_times,
            vec![
                event_start() - chrono::Duration::hours(24),
                event_start() - chrono::Duration::hours(2),
            ],
            "reminders not scheduled 24h and 2h before the event"
        );
        for reminder in &reminders {
            assert_eq!(reminder.user_email, INVITEE, "email not lowercased");
            assert_eq!(
                reminder.status,
                EmailStatus::Pending,
                "reminder not pending"
            );
            assert_eq!(
                invite_id_of(reminder),
                invite_id,
                "reminder not tied to invite"
            );
        }

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_replace_pending_invite_reminders_for_repeat_invite(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let event_id = Uuid::new_v4();
        let first_invite = Uuid::new_v4();
        let second_invite = Uuid::new_v4();

        let first = replace_for(&pool, INVITEE, event_id, first_invite).await?;
        let second = replace_for(&pool, INVITEE, event_id, second_invite).await?;

        for reminder in &first {
            assert!(
                get_by_id(&pool, reminder.id).await.is_err(),
                "old reminder not replaced"
            );
        }
        assert_eq!(
            count_for_email(&pool, INVITEE).await?,
            2,
            "duplicate reminders scheduled"
        );
        assert!(
            second.iter().all(|r| invite_id_of(r) == second_invite),
            "reminders not tied to the latest invite"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_treat_email_case_insensitively_when_replacing(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let event_id = Uuid::new_v4();

        replace_for(&pool, "INVITEE@test.com", event_id, Uuid::new_v4()).await?;
        replace_for(&pool, "invitee@TEST.com", event_id, Uuid::new_v4()).await?;

        assert_eq!(
            count_for_email(&pool, INVITEE).await?,
            2,
            "mixed-case email not matched"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_keep_sent_invite_reminders_when_replacing(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let event_id = Uuid::new_v4();
        let sent = create(
            &pool,
            test_invite_reminder(INVITEE, event_id, Uuid::new_v4()),
        )
        .await?
        .set_status(&pool, EmailStatus::Sent)
        .await?;

        replace_for(&pool, INVITEE, event_id, Uuid::new_v4()).await?;

        assert!(
            get_by_id(&pool, sent.id).await.is_ok(),
            "sent reminder was deleted"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_not_replace_unrelated_reminders(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let event_id = Uuid::new_v4();
        let other_recipient = create(
            &pool,
            test_invite_reminder("other@test.com", event_id, Uuid::new_v4()),
        )
        .await?;
        let other_event = create(
            &pool,
            test_invite_reminder(INVITEE, Uuid::new_v4(), Uuid::new_v4()),
        )
        .await?;
        let attendee_reminder = create(
            &pool,
            test_event_reminder(INVITEE, event_id, Uuid::new_v4()),
        )
        .await?;

        replace_for(&pool, INVITEE, event_id, Uuid::new_v4()).await?;

        assert!(
            get_by_id(&pool, other_recipient.id).await.is_ok(),
            "other recipient's reminder deleted"
        );
        assert!(
            get_by_id(&pool, other_event.id).await.is_ok(),
            "other event's reminder deleted"
        );
        assert!(
            get_by_id(&pool, attendee_reminder.id).await.is_ok(),
            "attendee EventReminder deleted"
        );

        Ok(())
    }
}
