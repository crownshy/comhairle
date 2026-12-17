use std::str::FromStr;

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use comhairle_macros::{DbJsonBEnum, Translatable};
#[cfg(test)]
use fake::Dummy;
use partially::Partial;
use schemars::JsonSchema;
use sea_query::{Alias, Expr, JoinType, PostgresQueryBuilder, Query, enum_def};
use sea_query_binder::SqlxBinder;
use serde::{Deserialize, Serialize};
use sqlx::prelude::{FromRow, Type};
use sqlx::{Decode, Encode, PgPool, Postgres};
use sqlx_postgres::{PgArgumentBuffer, PgValueRef};
use tracing::{instrument, warn};
use uuid::Uuid;

use crate::error::ComhairleError;
use crate::models::SqlxResultExt;
use crate::models::conversation::ConversationIden;
use crate::models::pagination::{Order, PageOptions, PaginatedResults};
use crate::models::scheduled_email::{
    self, EmailTemplate, ScheduledEmailConfig, ScheduledEmailIden,
};
use crate::models::translations::{TextContentId, TextFormat, TranslationScope, new_translation};
use crate::models::users::User;

#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone, PartialEq)]
pub struct BasicEventAgendaItem {
    pub title: String,
    pub description: String,
    pub estimated_time: u32,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone, PartialEq)]
pub struct BreakoutRoomAgendaItem {
    pub prompt: String,
    pub instructions: String,
    pub estimated_time: u32,
    pub time_limit: Option<u32>,
    pub max_per_room: Option<u32>,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone, PartialEq)]
pub enum EventAgendaItem {
    Basic(BasicEventAgendaItem),
    BreakoutRoom(BreakoutRoomAgendaItem),
}

#[derive(Serialize, Deserialize, Debug, JsonSchema, DbJsonBEnum, Clone, PartialEq)]
#[serde(transparent)]
#[derive(Default)]
pub struct EventAgenda(pub Vec<EventAgendaItem>);

impl EventAgenda {
    /// Returns the `max_per_room` of the first breakout-room agenda item, if any.
    /// Used to size the pre-assigned breakout plan.
    pub fn breakout_max_per_room(&self) -> Option<u32> {
        self.0.iter().find_map(|item| match item {
            EventAgendaItem::BreakoutRoom(b) => b.max_per_room,
            _ => None,
        })
    }

    /// Keeps the items up to and including `current_step` and replaces everything after
    /// it with `upcoming`. Used for live edits during a call, where items that have
    /// started or finished can't change.
    pub fn with_upcoming(&self, current_step: usize, upcoming: Vec<EventAgendaItem>) -> Self {
        let locked_count = (current_step + 1).min(self.0.len());
        let mut items = self.0[..locked_count].to_vec();
        items.extend(upcoming);
        EventAgenda(items)
    }
}

/// A single seat in a pre-assigned breakout room.
///
/// A seat references either a known attendee (`user_id`) or a reserved
/// placeholder for an invite that has not yet signed up (`invite_id`).
#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone, PartialEq)]
pub struct BreakoutSeat {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub user_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub invite_id: Option<Uuid>,
    #[serde(default)]
    pub is_moderator: bool,
}

/// A pre-assigned breakout room: an ordered list of seats.
#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone, PartialEq)]
pub struct BreakoutPlanRoom {
    #[serde(default)]
    pub seats: Vec<BreakoutSeat>,
}

/// The pre-assigned breakout plan for an event. Stored as JSONB on `event`.
/// Room number is the index into the vector.
#[derive(Serialize, Deserialize, Debug, JsonSchema, DbJsonBEnum, Clone, PartialEq, Default)]
#[serde(transparent)]
pub struct BreakoutPlan(pub Vec<BreakoutPlanRoom>);

impl BreakoutPlan {
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|room| room.seats.is_empty())
    }

    /// True if the given user already occupies a seat.
    pub fn contains_user(&self, user_id: &Uuid) -> bool {
        self.0
            .iter()
            .flat_map(|room| &room.seats)
            .any(|seat| seat.user_id.as_ref() == Some(user_id))
    }

    /// Resolve a reserved placeholder seat (matched by `invite_id`) to a real
    /// user. Returns true if a placeholder was found and updated.
    pub fn resolve_invite(&mut self, invite_id: &Uuid, user_id: Uuid, is_moderator: bool) -> bool {
        if self.contains_user(&user_id) {
            return true;
        }
        for room in &mut self.0 {
            for seat in &mut room.seats {
                if seat.invite_id.as_ref() == Some(invite_id) {
                    seat.user_id = Some(user_id);
                    seat.invite_id = None;
                    seat.is_moderator = is_moderator;
                    return true;
                }
            }
        }
        false
    }

    /// Place a user into the emptiest room that is still under `max_per_room`,
    /// creating a new room if every existing room is full. No-op if already seated.
    pub fn slot_user(&mut self, user_id: Uuid, is_moderator: bool, max_per_room: usize) {
        if self.contains_user(&user_id) {
            return;
        }
        let seat = BreakoutSeat {
            user_id: Some(user_id),
            invite_id: None,
            is_moderator,
        };

        let target = self
            .0
            .iter_mut()
            .filter(|room| room.seats.len() < max_per_room)
            .min_by_key(|room| room.seats.len());

        match target {
            Some(room) => room.seats.push(seat),
            None => self.0.push(BreakoutPlanRoom { seats: vec![seat] }),
        }
    }
}

#[derive(Serialize, Deserialize, Partial, Debug, FromRow, Clone, JsonSchema, Translatable)]
#[enum_def(table_name = "event")]
#[partially(derive(Serialize, Deserialize, Debug, JsonSchema, Default))]
pub struct Event {
    #[partially(omit)]
    pub id: Uuid,
    pub name: TextContentId,
    pub description: TextContentId,
    #[partially(transparent)]
    pub capacity: Option<i32>,
    #[partially(omit)]
    pub conversation_id: Uuid,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub signup_mode: SignupMode,
    #[partially(omit)]
    pub video_meeting_id: Option<Uuid>,
    #[serde(default)]
    pub agenda: EventAgenda,
    #[serde(default)]
    #[partially(omit)]
    pub breakout_plan: BreakoutPlan,
    pub default_time_zone: String,
    pub format: EventFormat,
    #[partially(transparent)]
    pub custom_event_link: Option<String>,
    #[partially(transparent)]
    pub location: Option<EventLocation>,
    pub metadata: Option<serde_json::Value>,
    pub email_link_login: bool,
    #[partially(omit)]
    pub created_at: DateTime<Utc>,
    #[partially(omit)]
    pub updated_at: DateTime<Utc>,
}

impl Event {
    pub fn has_started(&self) -> bool {
        let now = Utc::now();

        self.start_time <= now
    }
}

#[derive(
    Debug, Deserialize, Serialize, PartialEq, PartialOrd, sqlx::Type, Clone, JsonSchema, Default,
)]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(Dummy))]
pub enum SignupMode {
    #[default]
    Invite,
    Open,
}

impl From<SignupMode> for sea_query::Value {
    fn from(val: SignupMode) -> Self {
        sea_query::Value::String(Some(Box::new(val.to_string())))
    }
}

impl std::fmt::Display for SignupMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = match self {
            SignupMode::Invite => "invite",
            SignupMode::Open => "open",
        };
        write!(f, "{}", value)
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, JsonSchema, PartialEq, Default)]
pub struct EventLocation {
    pub venue_name: String,
    pub city: String,
    pub state_province: String,
    pub postal_code: String,
    pub country_code: String,
    pub address_line_1: String,
    pub address_line_2: Option<String>,
    pub address_line_3: Option<String>,
}

impl Type<Postgres> for EventLocation {
    fn type_info() -> <Postgres as sqlx::Database>::TypeInfo {
        <serde_json::Value as Type<Postgres>>::type_info()
    }
}

impl<'q> Encode<'q, Postgres> for EventLocation {
    fn encode_by_ref(
        &self,
        buf: &mut PgArgumentBuffer,
    ) -> Result<sqlx::encode::IsNull, sqlx::error::BoxDynError> {
        let json = serde_json::to_value(self)?;
        <serde_json::Value as Encode<Postgres>>::encode(json, buf)
    }
}

impl<'r> Decode<'r, Postgres> for EventLocation {
    fn decode(value: PgValueRef<'r>) -> Result<Self, sqlx::error::BoxDynError> {
        let json: serde_json::Value = Decode::<Postgres>::decode(value)?;
        Ok(serde_json::from_value(json)?)
    }
}

impl TryFrom<EventLocation> for sea_query::Value {
    type Error = ComhairleError;

    fn try_from(l: EventLocation) -> Result<Self, Self::Error> {
        let json = serde_json::to_value(l)?;

        Ok(Self::Json(Some(Box::new(json))))
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq, PartialOrd, sqlx::Type, Clone, JsonSchema)]
#[sqlx(type_name = "TEXT")]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(Dummy))]
pub enum EventFormat {
    #[sqlx(rename = "online")]
    Online,
    #[sqlx(rename = "in_person")]
    InPerson,
}

impl From<EventFormat> for sea_query::Value {
    fn from(val: EventFormat) -> Self {
        sea_query::Value::String(Some(Box::new(val.to_string())))
    }
}

impl std::fmt::Display for EventFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = match self {
            EventFormat::Online => "online",
            EventFormat::InPerson => "in_person",
        };
        write!(f, "{}", value)
    }
}

pub trait ResolveTimeZone {
    fn default_time_zone(&self) -> &str;

    fn resolve_time_zone(&self) -> Tz {
        Tz::from_str(self.default_time_zone()).unwrap_or(chrono_tz::UTC)
    }

    fn format_date_with_time_zone(&self, date: DateTime<Utc>, fmt: Option<&str>) -> String {
        date.with_timezone(&self.resolve_time_zone())
            .format(fmt.unwrap_or("%B %d, %Y at %H:%M %Z"))
            .to_string()
    }
}

impl ResolveTimeZone for Event {
    fn default_time_zone(&self) -> &str {
        &self.default_time_zone
    }
}
impl ResolveTimeZone for LocalizedEvent {
    fn default_time_zone(&self) -> &str {
        &self.default_time_zone
    }
}

impl LocalizedEvent {
    pub async fn schedule_event_reminders(
        &self,
        db: &PgPool,
        recipient: &User,
        owner_id: Uuid,
        locale: &str,
    ) -> Result<(), ComhairleError> {
        let now = Utc::now();
        if self.start_time <= now {
            warn!("Event has past");
            return Ok(());
        }

        let send_times: Vec<DateTime<Utc>> =
            [chrono::Duration::hours(24), chrono::Duration::hours(2)]
                .into_iter()
                .map(|offset| self.start_time - offset)
                .filter(|send_at| *send_at > now)
                .collect();

        if send_times.is_empty() {
            return Ok(());
        }

        let email = recipient
            .email
            .as_ref()
            .ok_or(ComhairleError::WrongUserType)?;

        let email_config = serde_json::to_value(ScheduledEmailConfig {
            template: EmailTemplate::EventReminder {
                event_id: self.id,
                recipient_id: recipient.id,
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
                email.to_lowercase().into(),
                send_at.into(),
                email_config.clone().into(),
            ])?;
        }

        let (sql, values) = insert.build_sqlx(PostgresQueryBuilder);
        sqlx::query_with(&sql, values).fetch_all(db).await?;

        Ok(())
    }
}

const DEFAULT_COLUMNS: [EventIden; 19] = [
    EventIden::Id,
    EventIden::Name,
    EventIden::Description,
    EventIden::Capacity,
    EventIden::ConversationId,
    EventIden::StartTime,
    EventIden::EndTime,
    EventIden::SignupMode,
    EventIden::VideoMeetingId,
    EventIden::Agenda,
    EventIden::BreakoutPlan,
    EventIden::DefaultTimeZone,
    EventIden::Location,
    EventIden::Metadata,
    EventIden::Format,
    EventIden::CustomEventLink,
    EventIden::EmailLinkLogin,
    EventIden::CreatedAt,
    EventIden::UpdatedAt,
];

#[derive(Serialize, Deserialize, JsonSchema, Debug, Default)]
pub struct CreateEvent {
    pub name: String,
    pub description: String,
    pub capacity: Option<i32>,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub signup_mode: SignupMode,
    pub agenda: Option<EventAgenda>,
    pub location: Option<EventLocation>,
    pub default_time_zone: Option<String>,
    pub custom_event_link: Option<String>,
}

impl CreateEvent {
    pub fn columns(&self) -> Vec<EventIden> {
        let mut columns = vec![
            EventIden::StartTime,
            EventIden::EndTime,
            EventIden::SignupMode,
        ];

        if self.capacity.is_some() {
            columns.push(EventIden::Capacity);
        }

        if self.agenda.is_some() {
            columns.push(EventIden::Agenda)
        }

        if self.default_time_zone.is_some() {
            columns.push(EventIden::DefaultTimeZone)
        }

        if self.custom_event_link.is_some() {
            columns.push(EventIden::CustomEventLink)
        }

        columns
    }

    pub fn values(&self) -> Vec<sea_query::SimpleExpr> {
        let mut values = vec![
            self.start_time.into(),
            self.end_time.into(),
            self.signup_mode.to_owned().into(),
        ];

        if let Some(value) = self.capacity {
            values.push(value.into());
        }

        if let Some(ref value) = self.agenda {
            values.push(value.into());
        }

        if let Some(ref value) = self.default_time_zone {
            values.push(value.into());
        }

        if let Some(ref value) = self.custom_event_link {
            values.push(value.trim().into());
        }

        values
    }
}

const MAX_CUSTOM_EVENT_LINK_LENGTH: usize = 2048;

/// A custom link is rendered as a plain `href`, so anything other than an absolute
/// `https` URL would resolve relative to the event page and break the lobby button.
/// Keep this in step with `validateUrl` on the frontend, which drops any link it rejects.
fn validate_custom_event_link(link: &str) -> Result<(), ComhairleError> {
    let link = link.trim();
    let is_https_url = link.starts_with("https://")
        && link.len() <= MAX_CUSTOM_EVENT_LINK_LENGTH
        && reqwest::Url::parse(link).is_ok();

    if link.is_empty() || is_https_url {
        return Ok(());
    }

    Err(ComhairleError::BadRequest(
        "Custom event link must be a full URL starting with https://".into(),
    ))
}

#[instrument(err(Debug), skip(db))]
pub async fn create(
    db: &PgPool,
    conversation_id: &Uuid,
    new_event: &CreateEvent,
) -> Result<Event, ComhairleError> {
    if let Some(link) = &new_event.custom_event_link {
        validate_custom_event_link(link)?;
    }

    let mut columns = new_event.columns();
    let mut values = new_event.values();

    columns.push(EventIden::ConversationId);
    values.push((*conversation_id).into());

    let mut transaction = db.begin().await?;
    let scope = TranslationScope::Conversation(*conversation_id);
    let name = new_translation(
        &mut transaction,
        scope,
        "en",
        &new_event.name,
        TextFormat::Plain,
    )
    .await?;
    let description = new_translation(
        &mut transaction,
        scope,
        "en",
        &new_event.description,
        TextFormat::Plain,
    )
    .await?;

    columns.push(EventIden::Name);
    values.push(name.id.into());

    columns.push(EventIden::Description);
    values.push(description.id.into());

    columns.push(EventIden::VideoMeetingId);
    values.push(Uuid::new_v4().into());

    if let Some(location) = &new_event.location {
        let location_json = serde_json::to_value(location)?;
        columns.push(EventIden::Location);
        values.push(location_json.into());
    }

    let (sql, values) = Query::insert()
        .into_table(EventIden::Table)
        .columns(columns)
        .values(values)?
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let event = sqlx::query_as_with::<_, Event, _>(&sql, values)
        .fetch_one(&mut *transaction)
        .await?;

    transaction.commit().await?;
    Ok(event)
}

impl PartialEvent {
    pub fn try_to_values(&self) -> Result<Vec<(EventIden, sea_query::SimpleExpr)>, ComhairleError> {
        let mut values = vec![];
        if let Some(value) = &self.name {
            values.push((EventIden::Name, value.into()));
        }
        if let Some(value) = &self.description {
            values.push((EventIden::Description, value.into()));
        }
        if let Some(value) = &self.capacity {
            values.push((EventIden::Capacity, (*value).into()));
        }
        if let Some(value) = &self.start_time {
            values.push((EventIden::StartTime, (*value).into()));
        }
        if let Some(value) = &self.end_time {
            values.push((EventIden::EndTime, (*value).into()));
        }
        if let Some(value) = &self.signup_mode {
            values.push((EventIden::SignupMode, value.clone().into()));
        }
        if let Some(value) = &self.agenda {
            values.push((EventIden::Agenda, value.into()));
        }
        if let Some(value) = &self.location {
            let location = sea_query::Value::try_from(value.clone())?;
            values.push((EventIden::Location, location.into()));
        }
        if let Some(value) = &self.format {
            values.push((EventIden::Format, value.clone().into()));
        }
        if let Some(value) = &self.custom_event_link {
            validate_custom_event_link(value)?;

            let link = value.trim();
            if link.is_empty() {
                values.push((
                    EventIden::CustomEventLink,
                    sea_query::Value::String(None).into(),
                ));
            } else {
                values.push((EventIden::CustomEventLink, link.into()));
            }
        }
        if let Some(value) = &self.default_time_zone {
            values.push((EventIden::DefaultTimeZone, value.into()));
        }
        if let Some(value) = &self.metadata {
            values.push((EventIden::Metadata, value.clone().into()));
        }
        if let Some(value) = self.email_link_login {
            values.push((EventIden::EmailLinkLogin, value.into()));
        }

        Ok(values)
    }
}

#[instrument(err(Debug), skip(db))]
pub async fn update(
    db: &PgPool,
    id: &Uuid,
    update_event: &PartialEvent,
) -> Result<Event, ComhairleError> {
    let values = update_event.try_to_values()?;

    if values.is_empty() {
        return Err(ComhairleError::NoValidUpdates);
    }

    let mut transaction = db.begin().await?;

    let (old_start_time,): (DateTime<Utc>,) =
        sqlx::query_as("SELECT start_time FROM event WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *transaction)
            .await?;

    let (sql, values) = Query::update()
        .table(EventIden::Table)
        .values(values)
        .and_where(Expr::col(EventIden::Id).eq(id.to_owned()))
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let event = sqlx::query_as_with::<_, Event, _>(&sql, values)
        .fetch_one(&mut *transaction)
        .await?;

    if event.start_time != old_start_time {
        scheduled_email::reschedule_for_event(
            &mut transaction,
            event.id,
            old_start_time,
            event.start_time,
        )
        .await?;
    }

    transaction.commit().await?;

    Ok(event)
}

/// Get the event's `metadata` jsonb column.
#[instrument(err(Debug), skip(db))]
pub async fn get_metadata(
    db: &PgPool,
    id: &Uuid,
) -> Result<Option<serde_json::Value>, ComhairleError> {
    let query = Query::select()
        .columns([EventIden::Metadata].map(|col| (EventIden::Table, col)))
        .from(EventIden::Table)
        .and_where(Expr::col((EventIden::Table, EventIden::Id)).eq(id.to_owned()))
        .to_owned();

    let (sql, values) = query.build_sqlx(PostgresQueryBuilder);

    let (metadata,) = sqlx::query_as_with::<_, (Option<serde_json::Value>,), _>(&sql, values)
        .fetch_one(db)
        .await?;

    Ok(metadata)
}

/// Merge the supplied object into the event's `metadata` jsonb column at the
/// top level. Existing keys are overwritten by the patch.
pub async fn patch_metadata(
    db: &PgPool,
    id: &Uuid,
    patch: serde_json::Value,
) -> Result<Event, ComhairleError> {
    if !patch.is_object() {
        return Err(ComhairleError::BadRequest(
            "metadata patch must be a JSON object".into(),
        ));
    }

    let event = sqlx::query_as::<_, Event>(
        "UPDATE event
            SET metadata = COALESCE(metadata, '{}'::jsonb) || $1::jsonb,
                updated_at = NOW()
            WHERE id = $2
            RETURNING *",
    )
    .bind(patch)
    .bind(id)
    .fetch_one(db)
    .await
    .resolve_db_err("Event")?;

    Ok(event)
}

#[derive(Deserialize, Debug, Default, JsonSchema)]
pub struct EventOrderOptions {
    name: Option<Order>,
    created_at: Option<Order>,
    start_time: Option<Order>,
}

impl EventOrderOptions {
    fn apply(&self, mut query: sea_query::SelectStatement) -> sea_query::SelectStatement {
        if let Some(order) = &self.created_at {
            query = query
                .order_by((EventIden::Table, EventIden::CreatedAt), order.into())
                .to_owned();
        }
        if let Some(order) = &self.start_time {
            query = query
                .order_by((EventIden::Table, EventIden::StartTime), order.into())
                .to_owned();
        }
        query
    }

    fn apply_to_localized(
        &self,
        mut query: sea_query::SelectStatement,
    ) -> sea_query::SelectStatement {
        use sea_query::Alias;

        use crate::models::translations::TextTranslationIden;

        if let Some(order) = &self.name {
            let tt_name_alias = Alias::new("tt_name");
            query = query
                .order_by((tt_name_alias, TextTranslationIden::Content), order.into())
                .to_owned();
        }
        self.apply(query)
    }
}

#[derive(Deserialize, Debug, Default, JsonSchema)]
pub struct EventFilterOptions {
    pub conversation_id: Option<Uuid>,
    pub time_status: Option<TimeStatus>,
    pub capacity_status: Option<CapacityStatus>,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TimeStatus {
    Past,
    Future,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CapacityStatus {
    Full,
    Available,
}

impl EventFilterOptions {
    fn apply(&self, mut query: sea_query::SelectStatement) -> sea_query::SelectStatement {
        if let Some(conversation_id) = self.conversation_id {
            query = query
                .and_where(
                    Expr::col((EventIden::Table, EventIden::ConversationId)).eq(conversation_id),
                )
                .to_owned();
        }

        if let Some(time_status) = &self.time_status {
            match time_status {
                TimeStatus::Past => {
                    query = query
                        .and_where(Expr::col(EventIden::StartTime).lt(
                            sea_query::SimpleExpr::Value(sea_query::Value::ChronoDateTime(Some(
                                Box::new(Utc::now().naive_utc()),
                            ))),
                        ))
                        .to_owned()
                }
                TimeStatus::Future => {
                    query = query
                        .and_where(Expr::col(EventIden::StartTime).gt(
                            sea_query::SimpleExpr::Value(sea_query::Value::ChronoDateTime(Some(
                                Box::new(Utc::now().naive_utc()),
                            ))),
                        ))
                        .to_owned()
                }
            }
        }

        if let Some(capacity_status) = &self.capacity_status {
            match capacity_status {
                CapacityStatus::Full => {
                    query = query
                        .and_where(Expr::cust(
                            "(event.capacity IS NOT NULL AND
                            (SELECT COUNT(*)
                            FROM event_attendance
                            WHERE event_attendance.event_id = event.id)
                            >= event.capacity
                        )",
                        ))
                        .to_owned();
                }
                CapacityStatus::Available => {
                    query = query
                        .and_where(Expr::cust(
                            "(event.capacity IS NULL OR
                            (SELECT COUNT(*)
                            FROM event_attendance
                            WHERE event_attendance.event_id = event.id)
                            < event.capacity
                        )",
                        ))
                        .to_owned();
                }
            }
        }

        query
    }
}

#[derive(Serialize, Deserialize, JsonSchema, Debug, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct LocalizedEventWithAttendance {
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub event: LocalizedEvent,
    pub current_attendance: i64,
}

#[instrument(err(Debug), skip(db))]
pub async fn list(
    db: &PgPool,
    conversation_id: &Uuid,
    page_options: PageOptions,
    filter_options: EventFilterOptions,
    order_options: EventOrderOptions,
    locale: Option<String>,
) -> Result<PaginatedResults<LocalizedEventWithAttendance>, ComhairleError> {
    let query = Query::select()
        .from(EventIden::Table)
        .columns(DEFAULT_COLUMNS.map(|col| (EventIden::Table, col)))
        .and_where(Expr::col((EventIden::Table, EventIden::ConversationId)).eq(*conversation_id))
        .to_owned();

    // Add current_attendance computed column using subquery
    let query = add_current_attendance(query);

    let query = LocalizedEvent::query_to_localisation(query, &locale.unwrap_or("en".into()));

    let query = filter_options.apply(query);
    let query = order_options.apply_to_localized(query);

    let events = page_options.fetch_paginated_results(db, query).await?;

    Ok(events)
}

/// List all events owned by a user
#[instrument(err(Debug), skip(db))]
pub async fn list_owned(
    db: &PgPool,
    user_id: Uuid,
    page_options: PageOptions,
    filter_options: EventFilterOptions,
    order_options: EventOrderOptions,
    locale: &str,
) -> Result<PaginatedResults<LocalizedEvent>, ComhairleError> {
    let query = Query::select()
        .from(EventIden::Table)
        .columns(DEFAULT_COLUMNS.map(|col| (EventIden::Table, col)))
        .join(
            JoinType::InnerJoin,
            ConversationIden::Table,
            Expr::col((ConversationIden::Table, ConversationIden::Id))
                .equals((EventIden::Table, EventIden::ConversationId)),
        )
        .and_where(Expr::col((ConversationIden::Table, ConversationIden::OwnerId)).eq(user_id))
        .to_owned();

    let query = LocalizedEvent::query_to_localisation(query, locale);

    let query = filter_options.apply(query);
    let query = order_options.apply_to_localized(query);

    let events = page_options.fetch_paginated_results(db, query).await?;

    Ok(events)
}

#[instrument(err(Debug), skip(db))]
pub async fn get_by_id(db: &PgPool, id: &Uuid) -> Result<Event, ComhairleError> {
    let query = Query::select()
        .columns(DEFAULT_COLUMNS.map(|col| (EventIden::Table, col)))
        .from(EventIden::Table)
        .and_where(Expr::col((EventIden::Table, EventIden::Id)).eq(id.to_owned()))
        .to_owned();

    let (sql, values) = query.build_sqlx(PostgresQueryBuilder);

    let event = sqlx::query_as_with(&sql, values)
        .fetch_one(db)
        .await
        .resolve_db_err("Event")?;

    Ok(event)
}

#[instrument(err(Debug), skip(db))]
pub async fn get_localized_by_id(
    db: &PgPool,
    id: &Uuid,
    locale: &str,
) -> Result<LocalizedEvent, ComhairleError> {
    let query = Query::select()
        .columns(DEFAULT_COLUMNS.map(|col| (EventIden::Table, col)))
        .from(EventIden::Table)
        .and_where(Expr::col((EventIden::Table, EventIden::Id)).eq(id.to_owned()))
        .to_owned();

    let query = LocalizedEvent::query_to_localisation(query, locale);

    let (sql, values) = query.build_sqlx(PostgresQueryBuilder);

    let event = sqlx::query_as_with(&sql, values)
        .fetch_one(db)
        .await
        .resolve_db_err("Event")?;

    Ok(event)
}

#[instrument(err(Debug), skip(db))]
pub async fn delete(db: &PgPool, id: &Uuid) -> Result<Event, ComhairleError> {
    let mut transaction = db.begin().await?;

    let (sql, values) = Query::delete()
        .from_table(EventIden::Table)
        .and_where(Expr::col(EventIden::Id).eq(id.to_owned()))
        .returning(Query::returning().columns(DEFAULT_COLUMNS))
        .build_sqlx(PostgresQueryBuilder);

    let event = sqlx::query_as_with::<_, Event, _>(&sql, values)
        .fetch_one(&mut *transaction)
        .await?;

    // Delete scheduled emails for this event
    scheduled_email::delete_for_event(&mut transaction, event.id).await?;

    transaction.commit().await?;

    Ok(event)
}

fn add_current_attendance(mut query: sea_query::SelectStatement) -> sea_query::SelectStatement {
    query
        .expr_as(
            Expr::cust(
                "(SELECT COUNT(*)
                FROM event_attendance
                WHERE event_attendance.event_id = event.id
                AND event_attendance.role = 'participant')
                ",
            ),
            Alias::new("current_attendance"),
        )
        .to_owned()
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use chrono::{Duration, TimeZone};
    use fake::{Fake, Faker};

    use super::*;
    use crate::models::event_attendance::{self, CreateEventAttendance};
    use crate::models::model_test_helpers::{
        get_random_conversation_id, get_random_user_id, setup_default_app_and_session,
    };
    use crate::models::scheduled_email::{ScheduledEmailFilterOptions, ScheduledEmailOrderOptions};
    use crate::models::users;
    use crate::routes::auth::SignupRequest;
    use crate::test_helpers::TEST_PASSWORD;

    async fn create_named_event(
        pool: &PgPool,
        conversation_id: Uuid,
        name: &str,
    ) -> Result<Uuid, Box<dyn Error>> {
        let new_event = CreateEvent {
            name: name.to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        Ok(create(pool, &conversation_id, &new_event).await?.id)
    }

    async fn reassign_conversation_owner(
        pool: &PgPool,
        conversation_id: Uuid,
        owner_id: Uuid,
    ) -> Result<(), Box<dyn Error>> {
        sqlx::query("UPDATE conversation SET owner_id = $1 WHERE id = $2")
            .bind(owner_id)
            .bind(conversation_id)
            .execute(pool)
            .await?;
        Ok(())
    }

    async fn create_event_with_reminders(
        pool: &PgPool,
        start_time: DateTime<Utc>,
    ) -> Result<(Event, String), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let event = create(
            pool,
            &conversation_id,
            &CreateEvent {
                name: "test_event".to_string(),
                start_time,
                end_time: start_time + Duration::hours(1),
                signup_mode: SignupMode::Open,
                ..Default::default()
            },
        )
        .await?;

        let email = "attendee@test.com".to_string();
        let user = users::create_user(
            &SignupRequest {
                email: email.clone(),
                username: "attendee".to_string(),
                password: TEST_PASSWORD.to_string(),
                avatar_url: None,
            },
            pool,
        )
        .await?;

        get_localized_by_id(pool, &event.id, "en")
            .await?
            .schedule_event_reminders(pool, &user, Uuid::new_v4(), "en")
            .await?;

        Ok((event, email))
    }

    async fn reminder_send_times(
        pool: &PgPool,
        email: &str,
    ) -> Result<Vec<DateTime<Utc>>, Box<dyn Error>> {
        let reminders = scheduled_email::list(
            pool,
            PageOptions {
                offset: None,
                limit: None,
            },
            ScheduledEmailFilterOptions {
                user_email: Some(email.to_string()),
            },
            ScheduledEmailOrderOptions {
                send_at: Some(Order::Asc),
                ..Default::default()
            },
        )
        .await?;

        let send_times: Vec<DateTime<Utc>> = reminders.records.iter().map(|r| r.send_at).collect();

        Ok(send_times)
    }

    #[test]
    fn custom_event_link_must_be_blank_or_https() {
        for link in ["", "  ", "https://meet.google.com/abc-defg-hij"] {
            assert!(validate_custom_event_link(link).is_ok(), "{link} rejected");
        }

        for link in [
            "brainstorming-workshop",
            "meet.google.com/abc",
            "/conversations/1/events/2/live",
            "http://meet.google.com/abc",
            "javascript:alert(1)",
            "HTTPS://meet.google.com/abc",
            "https:meet.google.com/abc",
        ] {
            assert!(validate_custom_event_link(link).is_err(), "{link} accepted");
        }

        let too_long = format!("https://meet.google.com/{}", "a".repeat(2048));
        assert!(validate_custom_event_link(&too_long).is_err());
    }

    fn basic_item(title: &str) -> EventAgendaItem {
        EventAgendaItem::Basic(BasicEventAgendaItem {
            title: title.to_string(),
            description: String::new(),
            estimated_time: 0,
        })
    }

    fn agenda_of(titles: &[&str]) -> EventAgenda {
        EventAgenda(titles.iter().map(|title| basic_item(title)).collect())
    }

    #[test]
    fn with_upcoming_keeps_the_current_and_earlier_items() {
        let agenda = agenda_of(&["Welcome", "Intro", "Old next", "Old last"]);

        let edited = agenda.with_upcoming(1, vec![basic_item("New next")]);

        assert_eq!(edited, agenda_of(&["Welcome", "Intro", "New next"]));
    }

    #[test]
    fn with_upcoming_can_clear_or_append_after_the_last_item() {
        let agenda = agenda_of(&["Welcome", "Close"]);

        assert_eq!(agenda.with_upcoming(1, vec![]), agenda);
        assert_eq!(
            agenda.with_upcoming(1, vec![basic_item("Extra")]),
            agenda_of(&["Welcome", "Close", "Extra"])
        );
    }

    #[test]
    fn with_upcoming_handles_a_step_past_the_end_of_the_agenda() {
        let agenda = agenda_of(&["Welcome"]);

        let edited = agenda.with_upcoming(5, vec![basic_item("Added")]);

        assert_eq!(edited, agenda_of(&["Welcome", "Added"]));
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_and_return_new_event(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;

        let new_event = CreateEvent {
            name: "test_event".to_string(),
            description: "test_desc".to_string(),
            capacity: Some(10),
            start_time: Utc::now(),
            end_time: Utc::now(),
            signup_mode: SignupMode::Invite,
            agenda: None,
            ..Default::default()
        };

        let event = create(&pool, &conversation_id, &new_event).await?;

        assert_eq!(event.capacity, Some(10), "incorrect capacity");
        assert_eq!(event.conversation_id, conversation_id, "incorrect capacity");
        assert!(event.start_time < Utc::now(), "start time not past");
        assert_eq!(
            event.video_meeting_id.unwrap().get_version().unwrap(),
            uuid::Version::Random,
            "invalid video_meeting_id on creation"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_create_event_with_location(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;

        let new_event = CreateEvent {
            name: "test_event".to_string(),
            description: "test_desc".to_string(),
            capacity: Some(10),
            start_time: Utc::now(),
            end_time: Utc::now(),
            signup_mode: SignupMode::Invite,
            agenda: None,
            location: Some(EventLocation {
                venue_name: "Test venue".to_string(),
                address_line_1: "123 Main Street".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        };

        let event = create(&pool, &conversation_id, &new_event).await?;

        assert_eq!(
            event.location.as_ref().unwrap().venue_name,
            "Test venue".to_string(),
            "incorrect venue"
        );
        assert_eq!(
            event.location.as_ref().unwrap().address_line_1,
            "123 Main Street".to_string(),
            "incorrect address"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_update_event_data(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;

        let new_event = CreateEvent {
            name: "test_event".to_string(),
            description: "test_desc".to_string(),
            capacity: Some(10),
            start_time: Utc::now(),
            end_time: Utc::now(),
            signup_mode: SignupMode::Invite,
            agenda: None,
            ..Default::default()
        };
        let event = create(&pool, &conversation_id, &new_event).await?;

        assert_eq!(
            event.capacity,
            Some(10),
            "incorrect capacity after creation"
        );
        assert_eq!(
            event.signup_mode,
            SignupMode::Invite,
            "incorrect signup_mode after creation"
        );

        let update_event = PartialEvent {
            capacity: Some(20),
            signup_mode: Some(SignupMode::Open),
            ..Default::default()
        };
        let event = update(&pool, &event.id, &update_event).await?;

        assert_eq!(event.capacity, Some(20), "incorrect capacity after update");
        assert_eq!(
            event.signup_mode,
            SignupMode::Open,
            "incorrect signup_mode after update"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_update_event_location_data(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;

        let new_event = CreateEvent {
            name: "test_event".to_string(),
            description: "test_desc".to_string(),
            capacity: Some(10),
            start_time: Utc::now(),
            end_time: Utc::now(),
            signup_mode: SignupMode::Invite,
            agenda: None,
            location: Some(EventLocation {
                venue_name: "Test venue".to_string(),
                address_line_1: "123 Main Street".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let event = create(&pool, &conversation_id, &new_event).await?;

        assert_eq!(
            event.location.unwrap().venue_name,
            "Test venue".to_string(),
            "incorrect venue before update"
        );

        let params = PartialEvent {
            location: Some(EventLocation {
                venue_name: "A change of venue".to_string(),
                address_line_1: "123 Main Street".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        };

        let event = update(&pool, &event.id, &params).await?;

        assert_eq!(
            event.location.unwrap().venue_name,
            "A change of venue".to_string(),
            "incorrect venue after update"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_move_reminders_when_start_time_updated(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let old_start = Utc.with_ymd_and_hms(2030, 1, 10, 18, 0, 0).unwrap();
        let new_start = Utc.with_ymd_and_hms(2030, 1, 17, 9, 30, 0).unwrap();
        let (event, email) = create_event_with_reminders(&pool, old_start).await?;

        update(
            &pool,
            &event.id,
            &PartialEvent {
                start_time: Some(new_start),
                end_time: Some(new_start + Duration::hours(1)),
                ..Default::default()
            },
        )
        .await?;

        assert_eq!(
            reminder_send_times(&pool, &email).await?,
            vec![
                new_start - Duration::hours(24),
                new_start - Duration::hours(2)
            ],
            "reminders not moved to 24h and 2h before new start time"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_not_move_reminders_when_start_time_unchanged(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let start = Utc.with_ymd_and_hms(2030, 1, 10, 18, 0, 0).unwrap();
        let (event, email) = create_event_with_reminders(&pool, start).await?;
        let expected = vec![start - Duration::hours(24), start - Duration::hours(2)];

        update(
            &pool,
            &event.id,
            &PartialEvent {
                capacity: Some(20),
                ..Default::default()
            },
        )
        .await?;
        assert_eq!(
            reminder_send_times(&pool, &email).await?,
            expected,
            "reminders moved by an update without start_time"
        );

        update(
            &pool,
            &event.id,
            &PartialEvent {
                start_time: Some(start),
                ..Default::default()
            },
        )
        .await?;
        assert_eq!(
            reminder_send_times(&pool, &email).await?,
            expected,
            "reminders moved by an update to the same start_time"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_get_event_by_id(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id_1 = get_random_conversation_id(&app, &mut session).await?;
        let conversation_id_2 = get_random_conversation_id(&app, &mut session).await?;

        let new_event_1 = CreateEvent {
            name: "test_event_1".to_string(),
            description: "test_desc".to_string(),
            capacity: Some(10),
            start_time: Utc::now(),
            end_time: Utc::now(),
            signup_mode: SignupMode::Invite,
            agenda: None,
            ..Default::default()
        };
        let new_event_2 = CreateEvent {
            name: "test_event_2".to_string(),
            description: "test_desc".to_string(),
            capacity: Some(10),
            start_time: Utc::now(),
            end_time: Utc::now(),
            signup_mode: SignupMode::Invite,
            agenda: None,
            ..Default::default()
        };
        let event_1 = create(&pool, &conversation_id_1, &new_event_1).await?;
        let event_2 = create(&pool, &conversation_id_2, &new_event_2).await?;

        let get_event_1 = get_localized_by_id(&pool, &event_1.id, "en").await?;
        let get_event_2 = get_localized_by_id(&pool, &event_2.id, "en").await?;

        assert_eq!(get_event_1.id, event_1.id, "incorrect id for event 1");
        assert_eq!(get_event_2.id, event_2.id, "incorrect id for event 2");
        assert_eq!(
            get_event_1.name,
            "test_event_1".to_string(),
            "incorrect name for event 1"
        );
        assert_eq!(
            get_event_2.name,
            "test_event_2".to_string(),
            "incorrect name for event 2"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_get_event_with_current_attendance(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id_1 = get_random_user_id(&app, &mut session).await?;
        let user_id_2 = get_random_user_id(&app, &mut session).await?;
        let user_id_3 = get_random_user_id(&app, &mut session).await?;

        let new_event = CreateEvent {
            name: "test_event".to_string(),
            description: "test_desc".to_string(),
            capacity: Some(10),
            start_time: Utc::now(),
            end_time: Utc::now(),
            signup_mode: SignupMode::Invite,
            agenda: None,
            ..Default::default()
        };
        let event = create(&pool, &conversation_id, &new_event).await?;

        let create_attendance_1 = CreateEventAttendance {
            event_id: event.id,
            user_id: user_id_1,
            role: "participant".to_string(),
        };
        let create_attendance_2 = CreateEventAttendance {
            event_id: event.id,
            user_id: user_id_2,
            role: "participant".to_string(),
        };
        let create_attendance_3 = CreateEventAttendance {
            event_id: event.id,
            user_id: user_id_3,
            role: "participant".to_string(),
        };
        let _ = event_attendance::create(&pool, &create_attendance_1).await?;
        let _ = event_attendance::create(&pool, &create_attendance_2).await?;
        let _ = event_attendance::create(&pool, &create_attendance_3).await?;

        let get_event = get_localized_by_id(&pool, &event.id, "en").await?;

        assert_eq!(
            get_event.name,
            "test_event".to_string(),
            "incorrect name for event"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_events(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;

        let new_event_1 = CreateEvent {
            name: "test_event_1".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event_2 = CreateEvent {
            name: "test_event_2".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event_3 = CreateEvent {
            name: "test_event_3".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let new_event_4 = CreateEvent {
            name: "test_event_4".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let _ = create(&pool, &conversation_id, &new_event_1).await?;
        let _ = create(&pool, &conversation_id, &new_event_2).await?;
        let _ = create(&pool, &conversation_id, &new_event_3).await?;
        let _ = create(&pool, &conversation_id, &new_event_4).await?;

        let other_conversation_id = get_random_conversation_id(&app, &mut session).await?;
        create_named_event(&pool, other_conversation_id, "other_conversation_event").await?;

        let page_options = PageOptions {
            offset: None,
            limit: None,
        };
        let filter_options = EventFilterOptions {
            ..Default::default()
        };
        let order_options = EventOrderOptions {
            ..Default::default()
        };
        let results = list(
            &pool,
            &conversation_id,
            page_options,
            filter_options,
            order_options,
            None,
        )
        .await?;

        assert_eq!(results.total, 4, "incorrect number of events");
        assert_eq!(
            results.records.len(),
            4,
            "incorrect number of event records"
        );
        assert!(
            results
                .records
                .iter()
                .all(|record| record.event.conversation_id == conversation_id),
            "events from another conversation were included"
        );
        assert_eq!(
            results.records[2].event.name,
            "test_event_3".to_string(),
            "incorrect event name"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_filter_events_by_time_status(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;

        let new_event_1 = CreateEvent {
            name: "test_event_1".to_string(),
            signup_mode: SignupMode::Invite,
            start_time: Utc::now() + Duration::days(1),
            ..Default::default()
        };
        let new_event_2 = CreateEvent {
            name: "test_event_2".to_string(),
            signup_mode: SignupMode::Invite,
            start_time: Utc::now() + Duration::days(2),
            ..Default::default()
        };
        let new_event_3 = CreateEvent {
            name: "test_event_3".to_string(),
            signup_mode: SignupMode::Invite,
            start_time: Utc::now() + Duration::days(3),
            ..Default::default()
        };
        let new_event_4 = CreateEvent {
            name: "test_event_4".to_string(),
            signup_mode: SignupMode::Invite,
            start_time: Utc::now() - Duration::days(3),
            ..Default::default()
        };
        let _ = create(&pool, &conversation_id, &new_event_1).await?;
        let _ = create(&pool, &conversation_id, &new_event_2).await?;
        let _ = create(&pool, &conversation_id, &new_event_3).await?;
        let _ = create(&pool, &conversation_id, &new_event_4).await?;

        let page_options = PageOptions {
            offset: None,
            limit: None,
        };
        let future_results = list(
            &pool,
            &conversation_id,
            page_options.clone(),
            EventFilterOptions {
                time_status: Some(TimeStatus::Future),
                ..Default::default()
            },
            EventOrderOptions {
                ..Default::default()
            },
            None,
        )
        .await?;
        let past_results = list(
            &pool,
            &conversation_id,
            page_options.clone(),
            EventFilterOptions {
                time_status: Some(TimeStatus::Past),
                ..Default::default()
            },
            EventOrderOptions {
                ..Default::default()
            },
            None,
        )
        .await?;

        assert_eq!(future_results.total, 3, "incorrect number of past events");
        assert_eq!(
            future_results.records[1].event.name,
            "test_event_2".to_string(),
            "incorrect future event name"
        );
        assert_eq!(past_results.total, 1, "incorrect number of past events");
        assert_eq!(
            past_results.records[0].event.name,
            "test_event_4".to_string(),
            "incorrect past event name"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_filter_events_by_capacity(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let user_id_1 = get_random_user_id(&app, &mut session).await?;
        let user_id_2 = get_random_user_id(&app, &mut session).await?;
        let user_id_3 = get_random_user_id(&app, &mut session).await?;

        // Full: will add one attendee
        let new_event_1 = CreateEvent {
            name: "test_event_1".to_string(),
            capacity: Some(1),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        // Full: will add three attendees
        let new_event_2 = CreateEvent {
            name: "test_event_2".to_string(),
            capacity: Some(3),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        // Available: has capacity but will add no attendees
        let new_event_3 = CreateEvent {
            name: "test_event_3".to_string(),
            capacity: Some(1),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        // Available: capacity null so always has availability
        let new_event_4 = CreateEvent {
            name: "test_event_4".to_string(),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        // Full: will add 2 attendees
        let new_event_5 = CreateEvent {
            name: "test_event_5".to_string(),
            capacity: Some(2),
            signup_mode: SignupMode::Invite,
            ..Default::default()
        };
        let event_1 = create(&pool, &conversation_id, &new_event_1).await?;
        let event_2 = create(&pool, &conversation_id, &new_event_2).await?;
        let _ = create(&pool, &conversation_id, &new_event_3).await?;
        let _ = create(&pool, &conversation_id, &new_event_4).await?;
        let event_5 = create(&pool, &conversation_id, &new_event_5).await?;

        let attendance_1_a = CreateEventAttendance {
            event_id: event_1.id,
            user_id: user_id_1,
            role: "participant".to_string(),
        };
        let attendance_2_a = CreateEventAttendance {
            event_id: event_2.id,
            user_id: user_id_1,
            role: "participant".to_string(),
        };
        let attendance_2_b = CreateEventAttendance {
            event_id: event_2.id,
            user_id: user_id_3,
            role: "participant".to_string(),
        };
        let attendance_2_c = CreateEventAttendance {
            event_id: event_2.id,
            user_id: user_id_2,
            role: "participant".to_string(),
        };
        let attendance_5_a = CreateEventAttendance {
            event_id: event_5.id,
            user_id: user_id_1,
            role: "participant".to_string(),
        };
        let attendance_5_b = CreateEventAttendance {
            event_id: event_5.id,
            user_id: user_id_2,
            role: "participant".to_string(),
        };
        let _ = event_attendance::create(&pool, &attendance_1_a).await?;
        let _ = event_attendance::create(&pool, &attendance_2_a).await?;
        let _ = event_attendance::create(&pool, &attendance_2_b).await?;
        let _ = event_attendance::create(&pool, &attendance_2_c).await?;
        let _ = event_attendance::create(&pool, &attendance_5_a).await?;
        let _ = event_attendance::create(&pool, &attendance_5_b).await?;

        // Event 1 at capacity
        // Event 2 at capacity
        // Event 3 has capacity but no attendees (available)
        // Event 4 has no capacity (available)
        // Event 5 at capacity

        let page_options = PageOptions {
            offset: None,
            limit: None,
        };
        let full_results = list(
            &pool,
            &conversation_id,
            page_options.clone(),
            EventFilterOptions {
                capacity_status: Some(CapacityStatus::Full),
                ..Default::default()
            },
            EventOrderOptions {
                ..Default::default()
            },
            None,
        )
        .await?;
        let available_results = list(
            &pool,
            &conversation_id,
            page_options.clone(),
            EventFilterOptions {
                capacity_status: Some(CapacityStatus::Available),
                ..Default::default()
            },
            EventOrderOptions {
                ..Default::default()
            },
            None,
        )
        .await?;

        assert_eq!(full_results.total, 3, "incorrect number of past events");
        assert_eq!(
            full_results.records[0].event.name,
            "test_event_1".to_string(),
            "incorrect full event name [0]"
        );
        assert_eq!(
            full_results.records[0].current_attendance, 1,
            "incorrect full attendance [0]"
        );
        assert_eq!(
            full_results.records[1].event.name,
            "test_event_2".to_string(),
            "incorrect full event name [1]"
        );
        assert_eq!(
            full_results.records[1].current_attendance, 3,
            "incorrect full attendance [1]"
        );
        assert_eq!(
            full_results.records[2].event.name,
            "test_event_5".to_string(),
            "incorrect full event name [2]"
        );
        assert_eq!(
            full_results.records[2].current_attendance, 2,
            "incorrect full attendance [2]"
        );
        assert_eq!(
            available_results.total, 2,
            "incorrect number of past events"
        );
        assert_eq!(
            available_results.records[0].event.name,
            "test_event_3".to_string(),
            "incorrect available event name [0]"
        );
        assert_eq!(
            available_results.records[0].current_attendance, 0,
            "incorrect available attendance [0]"
        );
        assert_eq!(
            available_results.records[1].event.name,
            "test_event_4".to_string(),
            "incorrect available event name [1]"
        );
        assert_eq!(
            available_results.records[1].current_attendance, 0,
            "incorrect available attendance [1]"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_owned_events_across_conversations(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let (_, user, _) = session.current_user(&app).await?;
        let other_user = users::create_user(&Faker.fake(), &pool).await?;

        let conversation_a = get_random_conversation_id(&app, &mut session).await?;
        let conversation_b = get_random_conversation_id(&app, &mut session).await?;
        let other_conversation = get_random_conversation_id(&app, &mut session).await?;
        reassign_conversation_owner(&pool, other_conversation, other_user.id).await?;

        let event_a = create_named_event(&pool, conversation_a, "event_a").await?;
        let event_b = create_named_event(&pool, conversation_b, "event_b").await?;
        let other_event = create_named_event(&pool, other_conversation, "other_event").await?;

        let results = list_owned(
            &pool,
            user.id,
            PageOptions::default(),
            EventFilterOptions::default(),
            EventOrderOptions::default(),
            "en",
        )
        .await?;

        let ids: Vec<Uuid> = results.records.iter().map(|e| e.id).collect();
        assert_eq!(results.total, 2, "incorrect number of owned events");
        assert!(ids.contains(&event_a), "missing event from conversation a");
        assert!(ids.contains(&event_b), "missing event from conversation b");
        assert!(
            !ids.contains(&other_event),
            "included another owner's event"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_filter_owned_events_by_conversation(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let (_, user, _) = session.current_user(&app).await?;
        let conversation_a = get_random_conversation_id(&app, &mut session).await?;
        let conversation_b = get_random_conversation_id(&app, &mut session).await?;

        let event_a = create_named_event(&pool, conversation_a, "event_a").await?;
        create_named_event(&pool, conversation_b, "event_b").await?;

        let results = list_owned(
            &pool,
            user.id,
            PageOptions::default(),
            EventFilterOptions {
                conversation_id: Some(conversation_a),
                ..Default::default()
            },
            EventOrderOptions::default(),
            "en",
        )
        .await?;

        assert_eq!(results.total, 1, "incorrect number of events");
        assert_eq!(results.records[0].id, event_a, "incorrect event");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_no_owned_events_for_user_without_conversations(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let other_user = users::create_user(&Faker.fake(), &pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        create_named_event(&pool, conversation_id, "event").await?;

        let results = list_owned(
            &pool,
            other_user.id,
            PageOptions::default(),
            EventFilterOptions::default(),
            EventOrderOptions::default(),
            "en",
        )
        .await?;

        assert_eq!(results.total, 0, "expected no events");
        assert!(results.records.is_empty(), "expected no records");

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_delete_event(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;

        let new_event = CreateEvent {
            name: "test_event".to_string(),
            description: "test_desc".to_string(),
            capacity: Some(10),
            start_time: Utc::now(),
            end_time: Utc::now(),
            signup_mode: SignupMode::Invite,
            agenda: None,
            ..Default::default()
        };

        let event = create(&pool, &conversation_id, &new_event).await?;

        let _ = delete(&pool, &event.id).await?;

        let err = get_localized_by_id(&pool, &event.id, "en")
            .await
            .unwrap_err();

        match err {
            ComhairleError::ResourceNotFound(e) => {
                assert_eq!(e, "Event".to_string(), "incorrect error message");
            }
            _ => panic!("Expected ResourceNotFound error"),
        }

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_delete_scheduled_emails_with_event(pool: PgPool) -> Result<(), Box<dyn Error>> {
        let (app, mut session) = setup_default_app_and_session(&pool).await?;
        let conversation_id = get_random_conversation_id(&app, &mut session).await?;
        let event_id = create_named_event(&pool, conversation_id, "deleted_event").await?;
        let other_event_id = create_named_event(&pool, conversation_id, "kept_event").await?;
        let recipient_id = Uuid::new_v4();

        let reminder = scheduled_email::create(
            &pool,
            scheduled_email::test_event_reminder("user@test.com", event_id, recipient_id),
        )
        .await?;
        let other_event_reminder = scheduled_email::create(
            &pool,
            scheduled_email::test_event_reminder("user@test.com", other_event_id, recipient_id),
        )
        .await?;

        delete(&pool, &event_id).await?;

        assert!(
            scheduled_email::get_by_id(&pool, reminder.id)
                .await
                .is_err(),
            "deleted event's reminder still exists"
        );
        assert!(
            scheduled_email::get_by_id(&pool, other_event_reminder.id)
                .await
                .is_ok(),
            "other event's reminder was deleted"
        );

        Ok(())
    }
}
