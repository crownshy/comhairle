use std::sync::Arc;

use chrono::{Duration, Utc};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use tracing::warn;
use uuid::Uuid;

use super::permissions::{
    self, ActorId, GrantRoleRequest, PermissionTriplet, ResourceType, assignments,
};
use super::{conversation, organization, users};
use crate::ComhairleState;
use crate::error::ComhairleError;

pub const INVITE_LIFETIME_DAYS: i64 = 14;
const INVITE_PURPOSE: &str = "role_invite";

#[derive(Debug, Serialize, Deserialize)]
struct InviteClaims {
    purpose: String,
    email: String,
    exp: usize,
}

#[derive(Debug, FromRow)]
struct PendingRoleAssignment {
    id: Uuid,
    resource_type: String,
    resource_id: Uuid,
    role_name: String,
    invited_by: Option<Uuid>,
    grant_reason: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct InviteRequest {
    pub emails: Vec<String>,
    pub roles: Vec<String>,
    pub grant_reason: String,
}

pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

fn normalize_unique(emails: &[String]) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();
    for email in emails.iter().map(|email| normalize_email(email)) {
        if !email.is_empty() && !unique.contains(&email) {
            unique.push(email);
        }
    }
    unique
}

/// A signed token proving the holder received an invitation sent to `email`.
pub fn invite_token(secret: &str, email: &str) -> Result<String, ComhairleError> {
    let claims = InviteClaims {
        purpose: INVITE_PURPOSE.to_string(),
        email: normalize_email(email),
        exp: (Utc::now() + Duration::days(INVITE_LIFETIME_DAYS)).timestamp() as usize,
    };
    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_ref()),
    )
    .map_err(|e| ComhairleError::CorruptedData(format!("Failed to encode invite token: {}", e)))
}

/// The email address an invite token was issued for, if the token is genuine and unexpired.
pub fn email_from_invite_token(secret: &str, token: &str) -> Option<String> {
    let data = decode::<InviteClaims>(
        token,
        &DecodingKey::from_secret(secret.as_ref()),
        &Validation::default(),
    )
    .ok()?;
    (data.claims.purpose == INVITE_PURPOSE).then_some(data.claims.email)
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RegisteredEmail {
    pub email: String,
    pub user_id: Uuid,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct EmailLookup {
    pub registered: Vec<RegisteredEmail>,
    pub unregistered: Vec<String>,
}

/// Splits the normalized addresses from `emails` into those with and without an account.
pub async fn lookup_emails(
    state: &Arc<ComhairleState>,
    emails: &[String],
) -> Result<EmailLookup, ComhairleError> {
    let candidates = normalize_unique(emails);
    let accounts: Vec<(String, Uuid)> =
        sqlx::query_as("SELECT lower(email), id FROM comhairle_user WHERE lower(email) = ANY($1)")
            .bind(&candidates)
            .fetch_all(&state.db)
            .await?;

    let mut lookup = EmailLookup {
        registered: Vec::new(),
        unregistered: Vec::new(),
    };
    for email in candidates {
        match accounts.iter().find(|(account, _)| *account == email) {
            Some((_, user_id)) => lookup.registered.push(RegisteredEmail {
                email,
                user_id: *user_id,
            }),
            None => lookup.unregistered.push(email),
        }
    }
    Ok(lookup)
}

async fn resource_label(
    state: &Arc<ComhairleState>,
    resource_type: ResourceType,
    resource_id: Uuid,
) -> String {
    let label = match resource_type {
        ResourceType::Organization => organization::get_by_id(&state.db, &resource_id)
            .await
            .map(|organization| organization.name),
        ResourceType::Conversation => {
            conversation::get_localised_by_id(&state.db, &resource_id, "en")
                .await
                .map(|conversation| conversation.title)
        }
        ResourceType::System => Ok("the platform".to_string()),
    };
    label.unwrap_or_else(|error| {
        warn!("Could not load the invited resource name: {error}");
        "a resource".to_string()
    })
}

/// Records the proposed roles for each unregistered email and emails them an invitation.
/// Returns the addresses that were invited; addresses that already have an account are skipped.
pub async fn invite(
    state: &Arc<ComhairleState>,
    inviter_id: Uuid,
    resource_type: ResourceType,
    resource_id: Uuid,
    request: InviteRequest,
) -> Result<Vec<String>, ComhairleError> {
    let catalogue = assignments::role_catalogue(resource_type);
    if request.roles.is_empty() || request.roles.iter().any(|role| !catalogue.contains(role)) {
        return Err(ComhairleError::BadRequest(
            "Roles must belong to this resource type".into(),
        ));
    }
    let emails = lookup_emails(state, &request.emails).await?.unregistered;

    let mut transaction = state.db.begin().await?;
    assignments::validate_target(&mut transaction, resource_type, resource_id).await?;
    assignments::authorize(
        &mut transaction,
        resource_type,
        resource_id,
        inviter_id,
        "grant_permission",
    )
    .await?;
    for email in &emails {
        for role in &request.roles {
            sqlx::query(
                "INSERT INTO pending_role_assignment
                    (email, resource_type, resource_id, role_name, grant_reason, invited_by)
                 VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (email, resource_type, resource_id, role_name)
                 DO UPDATE SET grant_reason = EXCLUDED.grant_reason,
                    invited_by = EXCLUDED.invited_by,
                    expires_at = now() + make_interval(days => $7)",
            )
            .bind(email)
            .bind(resource_type.as_ref())
            .bind(resource_id)
            .bind(role)
            .bind(&request.grant_reason)
            .bind(inviter_id)
            .bind(INVITE_LIFETIME_DAYS as i32)
            .execute(&mut *transaction)
            .await?;
        }
    }
    transaction.commit().await?;

    let inviter_name = users::get_user_by_id(&inviter_id, &state.db)
        .await
        .ok()
        .and_then(|user| user.username)
        .unwrap_or_else(|| "A Comhairle administrator".to_string());
    let label = resource_label(state, resource_type, resource_id).await;
    for email in &emails {
        // Retry sending the invitation if it fails up to 3 times
        let mut attempts = 0;
        while attempts < 3 {
            if let Err(error) = send_invitation(state, email, &inviter_name, &label, &request.roles)
            {
                warn!("Failed to send invitation to {email}: '{error}'. Retrying...");
                attempts += 1;
            } else {
                break;
            }
        }
        if attempts == 3 {
            warn!("Failed to send invitation to {email} after 3 attempts");
        }
    }
    Ok(emails)
}

fn send_invitation(
    state: &Arc<ComhairleState>,
    email: &str,
    inviter_name: &str,
    resource_label: &str,
    roles: &[String],
) -> Result<(), ComhairleError> {
    let signup_link = format!(
        "{}/auth/signup?invite={}&email={}",
        state.config.domain,
        invite_token(&state.config.jwt_secret, email)?,
        urlencoding::encode(email),
    );
    let subject = "You have been invited to Comhairle";
    let sent = state.mailer.send_email(
        email,
        subject,
        "platform_invitation.html",
        minijinja::context! {
            subject,
            inviter_name,
            resource_label,
            roles,
            action_link => signup_link,
            action_label => "Create your account",
            expires_in_days => INVITE_LIFETIME_DAYS,
        },
        None,
    );
    if let Err(error) = sent {
        warn!("Could not send the platform invitation: {error}");
    }

    Ok(())
}

/// Grants the roles proposed for `email` to `user_id`. Callers must already know the user
/// controls the address. Roles whose inviter has since lost the right to grant them are dropped.
pub async fn claim(state: &Arc<ComhairleState>, user_id: Uuid, email: &str) {
    if let Err(error) = try_claim(state, user_id, &normalize_email(email)).await {
        warn!("Could not claim pending role assignments for {user_id}: {error}");
    }
}

async fn try_claim(
    state: &Arc<ComhairleState>,
    user_id: Uuid,
    email: &str,
) -> Result<(), ComhairleError> {
    let pending = sqlx::query_as::<_, PendingRoleAssignment>(
        "SELECT id, resource_type, resource_id, role_name, invited_by, grant_reason
         FROM pending_role_assignment WHERE email = $1 AND expires_at > now()
         ORDER BY created_at",
    )
    .bind(email)
    .fetch_all(&state.db)
    .await?;

    for assignment in pending {
        if let Err(error) = grant_pending(state, user_id, &assignment).await {
            warn!("Skipped pending role {}: {error}", assignment.id);
        }
    }
    sqlx::query("DELETE FROM pending_role_assignment WHERE email = $1")
        .bind(email)
        .execute(&state.db)
        .await?;
    Ok(())
}

async fn grant_pending(
    state: &Arc<ComhairleState>,
    user_id: Uuid,
    assignment: &PendingRoleAssignment,
) -> Result<(), ComhairleError> {
    let inviter_id = assignment
        .invited_by
        .ok_or(ComhairleError::UserNotAuthorized)?;
    let resource_type: ResourceType = assignment
        .resource_type
        .parse()
        .map_err(|_| ComhairleError::BadRequest("Unknown permission resource type".into()))?;

    let mut connection = state.db.acquire().await?;
    assignments::validate_target(&mut connection, resource_type, assignment.resource_id).await?;
    assignments::authorize(
        &mut connection,
        resource_type,
        assignment.resource_id,
        inviter_id,
        "grant_permission",
    )
    .await?;
    drop(connection);

    let granted = permissions::grant_role(
        state,
        GrantRoleRequest {
            actor_id: ActorId::User(user_id),
            permission_triplet: PermissionTriplet(
                &assignment.resource_type,
                &assignment.resource_id,
                &assignment.role_name,
            ),
            granted_by: &inviter_id,
            grant_reason: &assignment.grant_reason,
        },
    )
    .await;
    match granted {
        Ok(_) | Err(ComhairleError::RoleAlreadyGranted(_)) => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use axum::body::Body;
    use serde_json::json;

    use super::*;
    use crate::mailer::{MockComhairleMailer, SentEmail};
    use crate::models::model_test_helpers::{
        get_random_organization_id, setup_app_and_session_with_state,
    };
    use crate::routes::auth::{EmailLinkClaims, generate_jwt};
    use crate::test_helpers::{TEST_PASSWORD, UserSession, test_state};

    struct Fixture {
        state: Arc<ComhairleState>,
        app: crate::App,
        admin: UserSession,
        organization_id: Uuid,
        sent: Arc<Mutex<Vec<SentEmail>>>,
    }

    async fn fixture(pool: sqlx::PgPool) -> Result<Fixture, Box<dyn std::error::Error>> {
        let sent: Arc<Mutex<Vec<SentEmail>>> = Arc::default();
        let state = Arc::new(
            test_state()
                .db(pool)
                .mailer(Arc::new(MockComhairleMailer::recording(sent.clone())))
                .call()?,
        );
        let (app, mut admin) = setup_app_and_session_with_state(state.clone()).await?;
        let organization_id = get_random_organization_id(&app, &mut admin).await?;
        Ok(Fixture {
            state,
            app,
            admin,
            organization_id,
            sent,
        })
    }

    fn invite_request(emails: &[&str]) -> InviteRequest {
        InviteRequest {
            emails: emails.iter().map(|email| email.to_string()).collect(),
            roles: vec!["organization_member".into()],
            grant_reason: "Test".into(),
        }
    }

    async fn roles_of(fixture: &Fixture, user_id: Uuid) -> Vec<String> {
        assignments::load(
            &fixture.state,
            ResourceType::Organization,
            fixture.organization_id,
            fixture.admin.id.unwrap(),
            assignments::Recipient::User(user_id),
        )
        .await
        .unwrap()
        .roles
    }

    async fn signup(
        fixture: &Fixture,
        email: &str,
        invite_token: Option<String>,
    ) -> Result<UserSession, Box<dyn std::error::Error>> {
        let mut session = UserSession::new("invitee", TEST_PASSWORD, email);
        let body = json!({
            "username": "invitee",
            "password": TEST_PASSWORD,
            "email": email,
            "invite_token": invite_token,
        });
        let (status, _, _) = session
            .post(&fixture.app, "/auth/signup", Body::from(body.to_string()))
            .await?;
        assert!(status.is_success());
        let me = users::get_user_by_email(email, &fixture.state.db).await?;
        session.id = Some(me.id);
        Ok(session)
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn only_unregistered_emails_are_invited(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(pool).await?;
        let mut colleague = UserSession::new("colleague", TEST_PASSWORD, "colleague@example.com");
        colleague.signup(&fixture.app).await?;

        let lookup = lookup_emails(
            &fixture.state,
            &[
                "Colleague@Example.com".to_string(),
                "new@example.com".to_string(),
            ],
        )
        .await?;
        assert_eq!(lookup.registered.len(), 1);
        assert_eq!(lookup.registered[0].email, "colleague@example.com");
        assert_eq!(Some(lookup.registered[0].user_id), colleague.id);
        assert_eq!(lookup.unregistered, vec!["new@example.com".to_string()]);

        let invited = invite(
            &fixture.state,
            fixture.admin.id.unwrap(),
            ResourceType::Organization,
            fixture.organization_id,
            invite_request(&[
                "Colleague@Example.com",
                "New@Example.com",
                "new@example.com",
            ]),
        )
        .await?;

        assert_eq!(invited, vec!["new@example.com".to_string()]);
        let sent = fixture.sent.lock().unwrap();
        let invitations: Vec<_> = sent
            .iter()
            .filter(|email| email.template == "platform_invitation.html")
            .collect();
        assert_eq!(invitations.len(), 1);
        assert_eq!(invitations[0].to, "new@example.com");
        assert!(invitations[0].context.contains("/auth/signup?invite="));
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn signing_up_with_the_invite_token_grants_the_proposed_roles(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(pool).await?;
        invite(
            &fixture.state,
            fixture.admin.id.unwrap(),
            ResourceType::Organization,
            fixture.organization_id,
            invite_request(&["new@example.com"]),
        )
        .await?;

        let token = invite_token(&fixture.state.config.jwt_secret, "new@example.com")?;
        let invitee = signup(&fixture, "new@example.com", Some(token)).await?;

        assert_eq!(
            roles_of(&fixture, invitee.id.unwrap()).await,
            vec!["organization_member".to_string()]
        );
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn a_token_for_another_address_grants_nothing_until_the_email_is_verified(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(pool).await?;
        invite(
            &fixture.state,
            fixture.admin.id.unwrap(),
            ResourceType::Organization,
            fixture.organization_id,
            invite_request(&["new@example.com"]),
        )
        .await?;

        let wrong_token = invite_token(&fixture.state.config.jwt_secret, "other@example.com")?;
        let mut invitee = signup(&fixture, "new@example.com", Some(wrong_token)).await?;
        let invitee_id = invitee.id.unwrap();
        assert!(roles_of(&fixture, invitee_id).await.is_empty());

        let user = users::get_user_by_id(&invitee_id, &fixture.state.db).await?;
        let verify_token = generate_jwt()
            .user(&user)
            .secret(&fixture.state.config.jwt_secret)
            .custom_claims(EmailLinkClaims {
                email: user.email.clone(),
            })
            .call()?;
        let (status, _, _) = invitee
            .verify_email_token(&fixture.app, verify_token)
            .await?;
        assert!(status.is_success());

        assert_eq!(
            roles_of(&fixture, invitee_id).await,
            vec!["organization_member".to_string()]
        );
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn roles_from_an_inviter_without_authority_are_not_granted(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(pool).await?;
        let mut bystander = UserSession::new("bystander", TEST_PASSWORD, "bystander@example.com");
        bystander.signup(&fixture.app).await?;
        sqlx::query(
            "INSERT INTO pending_role_assignment
                (email, resource_type, resource_id, role_name, grant_reason, invited_by)
             VALUES ('new@example.com', 'organization', $1, 'organization_admin', 'Test', $2)",
        )
        .bind(fixture.organization_id)
        .bind(bystander.id.unwrap())
        .execute(&fixture.state.db)
        .await?;

        let token = invite_token(&fixture.state.config.jwt_secret, "new@example.com")?;
        let invitee = signup(&fixture, "new@example.com", Some(token)).await?;

        assert!(roles_of(&fixture, invitee.id.unwrap()).await.is_empty());
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn invites_require_the_right_to_grant_and_valid_roles(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(pool).await?;
        let mut bystander = UserSession::new("bystander", TEST_PASSWORD, "bystander@example.com");
        bystander.signup(&fixture.app).await?;

        let unauthorized = invite(
            &fixture.state,
            bystander.id.unwrap(),
            ResourceType::Organization,
            fixture.organization_id,
            invite_request(&["new@example.com"]),
        )
        .await;
        assert!(matches!(
            unauthorized,
            Err(ComhairleError::UserNotAuthorized)
        ));

        let wrong_role = invite(
            &fixture.state,
            fixture.admin.id.unwrap(),
            ResourceType::Organization,
            fixture.organization_id,
            InviteRequest {
                roles: vec!["observer".into()],
                ..invite_request(&["new@example.com"])
            },
        )
        .await;
        assert!(matches!(wrong_role, Err(ComhairleError::BadRequest(_))));
        Ok(())
    }

    #[test]
    fn invite_tokens_only_validate_with_the_signing_secret() {
        let token =
            invite_token("secret", "  New@Example.com ").expect("Failed to create invite token");
        assert_eq!(
            email_from_invite_token("secret", &token).as_deref(),
            Some("new@example.com")
        );
        assert_eq!(email_from_invite_token("other", &token), None);
        assert_eq!(email_from_invite_token("secret", "garbage"), None);
    }

    #[test]
    fn emails_are_normalized_and_deduplicated() {
        let emails = vec![
            " A@Example.com".to_string(),
            "a@example.com".to_string(),
            "".to_string(),
            "b@example.com".to_string(),
        ];
        assert_eq!(
            normalize_unique(&emails),
            vec!["a@example.com", "b@example.com"]
        );
    }
}
