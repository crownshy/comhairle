pub mod dto;

use std::sync::Arc;

use aide::axum::ApiRouter;
use aide::axum::routing::get_with;
use axum::extract::{Json, Path, Query, State};
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use dto::UserActivityDto;
use tracing::instrument;
use uuid::Uuid;

use crate::middleware::permissions::{PermissionRequirement, authorize};
use crate::models::pagination::{PageOptions, PaginatedResults};
use crate::models::permissions::ConversationResource;
use crate::models::permissions::conversation::Action;
use crate::models::user_activity::{self, UserActivityFilterOptions, UserActivityOrderOptions};
use crate::models::workflow;
use crate::routes::auth::RequiredUser;
use crate::{ComhairleError, ComhairleState};

#[instrument(err(Debug), skip(state))]
async fn list_user_activity_for_workflow(
    State(state): State<Arc<ComhairleState>>,
    Query(page_options): Query<PageOptions>,
    Query(filter_options): Query<UserActivityFilterOptions>,
    Query(order_options): Query<UserActivityOrderOptions>,
    Path((conversation_id, workflow_id)): Path<(Uuid, Uuid)>,
    RequiredUser(_user): RequiredUser,
) -> Result<(StatusCode, Json<PaginatedResults<UserActivityDto>>), ComhairleError> {
    let workflow = workflow::get_by_id(&state.db, &workflow_id).await?;

    if workflow.conversation_id != Some(conversation_id) {
        return Err(ComhairleError::ResourceNotFound("Workflow".to_string()));
    }

    let results = user_activity::list_for_workflow(
        &state.db,
        workflow_id,
        page_options,
        filter_options,
        order_options,
    )
    .await?;

    Ok((StatusCode::OK, Json(results.into())))
}

pub fn router() -> ApiRouter<Arc<ComhairleState>> {
    ApiRouter::new().api_route(
        "/",
        get_with(list_user_activity_for_workflow, |op| {
            op.id("ListUserActivityForWorkflow")
                .summary("List user activity for workflow")
                .description("List user activity for workflow")
                .response::<200, Json<PaginatedResults<UserActivityDto>>>()
        })
        .route_layer(from_fn_with_state(
            PermissionRequirement::<ConversationResource>::new(Action::Read),
            authorize::<ConversationResource>,
        )),
    )
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::Arc;

    use axum::http::StatusCode;
    use chrono::{Duration, SecondsFormat, Utc};
    use sqlx::PgPool;

    use crate::models::{user_activity, users};
    use crate::setup_server;
    use crate::test_helpers::{TEST_PASSWORD, UserSession, extract, test_state};

    struct Setup {
        app: crate::App,
        admin: UserSession,
        conversation_id: String,
        workflow_id: String,
        step_id: uuid::Uuid,
    }

    async fn setup(pool: &PgPool) -> Result<Setup, Box<dyn Error>> {
        let app = setup_server(Arc::new(test_state().db(pool.clone()).call()?)).await?;
        let mut admin = UserSession::new_admin();
        admin.signup(&app).await?;

        let (_, conversation, _) = admin.create_random_conversation(&app).await?;
        let conversation_id: String = extract("id", &conversation);
        let (_, workflow, _) = admin.create_random_workflow(&app, &conversation_id).await?;
        let workflow_id: String = extract("id", &workflow);
        let steps = admin
            .create_random_workflow_steps(&app, &conversation_id, &workflow_id, 1)
            .await?;
        let step_id: uuid::Uuid = extract("id", &steps[0]);

        Ok(Setup {
            app,
            admin,
            conversation_id,
            workflow_id,
            step_id,
        })
    }

    fn activity_path(conversation_id: &str, workflow_id: &str) -> String {
        format!("/conversation/{conversation_id}/workflow/{workflow_id}/activity")
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_list_workflow_activity_for_an_admin(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut setup = setup(&pool).await?;
        let participant = users::create_guest_user(&pool).await?;
        user_activity::start(&mut *pool.acquire().await?, participant.id, setup.step_id).await?;

        let (status, body, _) = setup
            .admin
            .get(
                &setup.app,
                &activity_path(&setup.conversation_id, &setup.workflow_id),
            )
            .await?;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(extract::<i32>("total", &body), 1);
        let record = &body["records"][0];
        assert_eq!(extract::<uuid::Uuid>("userId", record), participant.id);
        assert_eq!(
            extract::<uuid::Uuid>("workflowStepId", record),
            setup.step_id
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_parse_time_filter_order_and_paging_from_the_query_string(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut setup = setup(&pool).await?;
        let mut conn = pool.acquire().await?;
        for _ in 0..2 {
            let participant = users::create_guest_user(&pool).await?;
            user_activity::start(&mut conn, participant.id, setup.step_id).await?;
        }
        // An RFC 3339 "Z" timestamp, as `Date.toISOString()` sends it.
        let since = (Utc::now() - Duration::hours(1)).to_rfc3339_opts(SecondsFormat::Millis, true);
        let query =
            format!("?activity_changed_after={since}&activity_changed_at=desc&limit=1&offset=0");

        let (status, body, _) = setup
            .admin
            .get(
                &setup.app,
                &format!(
                    "{}{query}",
                    activity_path(&setup.conversation_id, &setup.workflow_id)
                ),
            )
            .await?;

        assert_eq!(
            status,
            StatusCode::OK,
            "all three Query extractors should parse"
        );
        assert_eq!(extract::<i32>("total", &body), 2);
        assert_eq!(
            body["records"].as_array().map(Vec::len),
            Some(1),
            "limit should apply"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_not_list_activity_for_a_participant(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let setup = setup(&pool).await?;
        let mut participant =
            UserSession::new("participant", TEST_PASSWORD, "participant@example.com");
        participant.signup(&setup.app).await?;

        let (status, _, _) = participant
            .get(
                &setup.app,
                &activity_path(&setup.conversation_id, &setup.workflow_id),
            )
            .await?;

        assert!(
            status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN,
            "participants must not read other people's activity, got {status}"
        );

        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn should_not_list_a_workflow_through_another_conversation(
        pool: PgPool,
    ) -> Result<(), Box<dyn Error>> {
        let mut setup = setup(&pool).await?;
        let (_, other, _) = setup.admin.create_random_conversation(&setup.app).await?;
        let other_conversation_id: String = extract("id", &other);

        let (status, _, _) = setup
            .admin
            .get(
                &setup.app,
                &activity_path(&other_conversation_id, &setup.workflow_id),
            )
            .await?;

        assert_ne!(
            status,
            StatusCode::OK,
            "workflow must belong to the conversation in the path"
        );

        Ok(())
    }
}
