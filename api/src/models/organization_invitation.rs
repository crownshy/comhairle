use std::sync::Arc;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::Serialize;
use sqlx::FromRow;
use tracing::warn;
use uuid::Uuid;

use super::permissions::conversation::Role as ConversationRole;
use super::permissions::{
    self, ActorId, GrantRoleRequest, PermissionTriplet, ResourceType, assignments,
};
use super::user_group::{self, OrganizationGroup};
use super::{conversation, users};
use crate::ComhairleState;
use crate::error::ComhairleError;

const INVITATION_LIFETIME_DAYS: i64 = 14;

/// An organization that has a contact email to invite.
#[derive(Debug, FromRow)]
pub struct ContactableOrganization {
    pub id: Uuid,
    pub name: String,
    pub contact_email: String,
}

#[derive(Debug, FromRow)]
struct Invitation {
    id: Uuid,
    conversation_id: Uuid,
    organization_id: Uuid,
    role_names: Vec<String>,
    grant_reason: String,
    invited_by: Option<Uuid>,
    expires_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct InvitationDetails {
    pub id: Uuid,
    pub conversation_id: Uuid,
    pub conversation_title: String,
    pub organization_id: Uuid,
    pub organization_name: String,
    pub roles: Vec<String>,
    pub expires_at: DateTime<Utc>,
    pub can_accept: bool,
}

/// The organization whose members group is `group_id`, if it has a contact email.
pub async fn contactable_organization(
    connection: &mut sqlx::PgConnection,
    group_id: Uuid,
) -> Result<Option<ContactableOrganization>, ComhairleError> {
    Ok(sqlx::query_as(
        "SELECT id, name, contact_email FROM organization
         WHERE user_group_id = $1 AND btrim(coalesce(contact_email, '')) <> ''",
    )
    .bind(group_id)
    .fetch_optional(connection)
    .await?)
}

/// Stores the proposed roles, replacing any earlier proposal for the same conversation and
/// organization, and returns the invitation id.
pub async fn propose(
    connection: &mut sqlx::PgConnection,
    conversation_id: Uuid,
    organization_id: Uuid,
    roles: &[String],
    grant_reason: &str,
    inviter_id: Uuid,
) -> Result<Uuid, ComhairleError> {
    Ok(sqlx::query_scalar(
        "INSERT INTO organization_conversation_invitation
            (conversation_id, organization_id, role_names, grant_reason, invited_by)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (conversation_id, organization_id) DO UPDATE SET
            role_names = EXCLUDED.role_names,
            grant_reason = EXCLUDED.grant_reason,
            invited_by = EXCLUDED.invited_by,
            expires_at = now() + make_interval(days => $6)
         RETURNING id",
    )
    .bind(conversation_id)
    .bind(organization_id)
    .bind(roles)
    .bind(grant_reason)
    .bind(inviter_id)
    .bind(INVITATION_LIFETIME_DAYS as i32)
    .fetch_one(connection)
    .await?)
}

async fn conversation_title(state: &Arc<ComhairleState>, conversation_id: Uuid) -> String {
    conversation::get_localised_by_id(&state.db, &conversation_id, "en")
        .await
        .map(|conversation| conversation.title)
        .unwrap_or_else(|error| {
            warn!("Could not load the conversation title: {error}");
            "a conversation".to_string()
        })
}

/// Emails the organization's contact address a link to accept the proposed access.
pub async fn send_invitation(
    state: &Arc<ComhairleState>,
    invitation_id: Uuid,
    organization: &ContactableOrganization,
    conversation_id: Uuid,
    inviter_id: Uuid,
    roles: &[String],
) {
    let inviter_name = users::get_user_by_id(&inviter_id, &state.db)
        .await
        .ok()
        .and_then(|user| user.username)
        .unwrap_or_else(|| "A Comhairle administrator".to_string());
    let title = conversation_title(state, conversation_id).await;
    let subject = format!("{} has been invited to join {title}", organization.name);
    let sent = state.mailer.send_email(
        &organization.contact_email,
        &subject,
        "platform_invitation.html",
        minijinja::context! {
            subject => &subject,
            organization_name => &organization.name,
            resource_label => title,
            inviter_name,
            roles,
            action_label => "Accept invitation",
            action_link => format!(
                "{}/organization-invitations/{invitation_id}",
                state.config.domain
            ),
            expires_in_days => INVITATION_LIFETIME_DAYS,
        },
        None,
    );
    if let Err(error) = sent {
        warn!("Could not send the organization conversation invitation: {error}");
    }
}

async fn find(state: &Arc<ComhairleState>, id: Uuid) -> Result<Invitation, ComhairleError> {
    sqlx::query_as(
        "SELECT id, conversation_id, organization_id, role_names, grant_reason, invited_by, expires_at
         FROM organization_conversation_invitation WHERE id = $1 AND expires_at > now()",
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| ComhairleError::ResourceNotFound("invitation".into()))
}

async fn is_organization_admin(
    state: &Arc<ComhairleState>,
    organization_id: Uuid,
    user_id: Uuid,
) -> Result<bool, ComhairleError> {
    Ok(
        user_group::organization_groups_of_user(&state.db, organization_id, user_id)
            .await?
            .contains(&OrganizationGroup::Admins),
    )
}

/// What an invitation offers, and whether `caller_id` is an administrator who may accept it.
pub async fn details(
    state: &Arc<ComhairleState>,
    id: Uuid,
    caller_id: Uuid,
) -> Result<InvitationDetails, ComhairleError> {
    let invitation = find(state, id).await?;
    let organization_name: String =
        sqlx::query_scalar("SELECT name FROM organization WHERE id = $1")
            .bind(invitation.organization_id)
            .fetch_one(&state.db)
            .await?;
    Ok(InvitationDetails {
        id: invitation.id,
        conversation_id: invitation.conversation_id,
        conversation_title: conversation_title(state, invitation.conversation_id).await,
        organization_id: invitation.organization_id,
        organization_name,
        roles: invitation.role_names,
        expires_at: invitation.expires_at,
        can_accept: is_organization_admin(state, invitation.organization_id, caller_id).await?,
    })
}

/// Grants the proposed roles to the organization's members group and tells the conversation
/// administrators. Only an administrator of the organization may accept, and the roles are
/// dropped if the inviter has since lost the right to grant them.
pub async fn accept(
    state: &Arc<ComhairleState>,
    id: Uuid,
    caller_id: Uuid,
) -> Result<InvitationDetails, ComhairleError> {
    let invitation = find(state, id).await?;
    if !is_organization_admin(state, invitation.organization_id, caller_id).await? {
        return Err(ComhairleError::UserNotAuthorized);
    }
    let details = details(state, id, caller_id).await?;
    let inviter_id = invitation
        .invited_by
        .ok_or(ComhairleError::UserNotAuthorized)?;

    let mut connection = state.db.acquire().await?;
    assignments::validate_target(
        &mut connection,
        ResourceType::Conversation,
        invitation.conversation_id,
    )
    .await?;
    assignments::authorize(
        &mut connection,
        ResourceType::Conversation,
        invitation.conversation_id,
        inviter_id,
        "grant_permission",
    )
    .await?;
    drop(connection);

    let group_id = user_group::organization_group(&state.db, invitation.organization_id).await?;
    for role in &invitation.role_names {
        let granted = permissions::grant_role(
            state,
            GrantRoleRequest {
                actor_id: ActorId::Group(group_id),
                permission_triplet: PermissionTriplet(
                    ResourceType::Conversation.as_ref(),
                    &invitation.conversation_id,
                    role,
                ),
                granted_by: &inviter_id,
                grant_reason: &invitation.grant_reason,
            },
        )
        .await;
        match granted {
            Ok(_) | Err(ComhairleError::RoleAlreadyGranted(_)) => {}
            Err(error) => return Err(error),
        }
    }
    sqlx::query("DELETE FROM organization_conversation_invitation WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;

    notify_conversation_admins(state, &details).await;
    Ok(details)
}

async fn notify_conversation_admins(state: &Arc<ComhairleState>, details: &InvitationDetails) {
    let admin_emails: Result<Vec<String>, _> = sqlx::query_scalar(
        "SELECT DISTINCT comhairle_user.email FROM comhairle_user
         WHERE comhairle_user.email IS NOT NULL AND (
            EXISTS (SELECT 1 FROM conversation_user_permissions permission
                WHERE permission.user_id = comhairle_user.id
                  AND permission.resource_id = $1 AND permission.role_name = $2)
            OR EXISTS (SELECT 1 FROM conversation_group_permissions permission
                JOIN user_group_member membership ON membership.group_id = permission.group_id
                WHERE membership.user_id = comhairle_user.id
                  AND permission.resource_id = $1 AND permission.role_name = $2))",
    )
    .bind(details.conversation_id)
    .bind(ConversationRole::Admin.as_ref())
    .fetch_all(&state.db)
    .await;
    let admin_emails = match admin_emails {
        Ok(emails) => emails,
        Err(error) => {
            warn!("Could not load the conversation administrators: {error}");
            return;
        }
    };

    let subject = format!(
        "{} has been added to {}",
        details.organization_name, details.conversation_title
    );
    for email in admin_emails {
        let sent = state.mailer.send_email(
            &email,
            &subject,
            "organization_added_to_conversation.html",
            minijinja::context! {
                subject => &subject,
                organization_name => &details.organization_name,
                conversation_title => &details.conversation_title,
                roles => &details.roles,
                conversation_link => format!(
                    "{}/admin/conversations/{}",
                    state.config.domain, details.conversation_id
                ),
            },
            None,
        );
        if let Err(error) = sent {
            warn!("Could not email a conversation administrator: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::mailer::{MockComhairleMailer, SentEmail};
    use crate::models::model_test_helpers::{
        get_random_conversation_id, get_random_organization_id, setup_app_and_session_with_state,
    };
    use crate::models::organization;
    use crate::models::permissions::assignments::{Recipient, SaveAssignments, save};
    use crate::test_helpers::{TEST_PASSWORD, UserSession, test_state};

    struct Fixture {
        state: Arc<ComhairleState>,
        admin_id: Uuid,
        conversation_id: Uuid,
        group_id: Uuid,
        organization_id: Uuid,
        app: crate::App,
        sent: Arc<Mutex<Vec<SentEmail>>>,
    }

    async fn fixture(
        pool: sqlx::PgPool,
        contact_email: Option<&str>,
    ) -> Result<Fixture, Box<dyn std::error::Error>> {
        let sent: Arc<Mutex<Vec<SentEmail>>> = Arc::default();
        let state = Arc::new(
            test_state()
                .db(pool)
                .mailer(Arc::new(MockComhairleMailer::recording(sent.clone())))
                .call()?,
        );
        let (app, mut admin) = setup_app_and_session_with_state(state.clone()).await?;
        let admin_id = admin.id.unwrap();
        let conversation_id = get_random_conversation_id(&app, &mut admin).await?;
        let organization_id = get_random_organization_id(&app, &mut admin).await?;
        sqlx::query("UPDATE organization SET contact_email = $2 WHERE id = $1")
            .bind(organization_id)
            .bind(contact_email)
            .execute(&state.db)
            .await?;
        let group_id = organization::get_by_id(&state.db, &organization_id)
            .await?
            .user_group_id;
        Ok(Fixture {
            state,
            admin_id,
            conversation_id,
            group_id,
            organization_id,
            app,
            sent,
        })
    }

    async fn assign(
        fixture: &Fixture,
        roles: &[&str],
    ) -> Result<assignments::Snapshot, ComhairleError> {
        let recipient = Recipient::Group(fixture.group_id);
        let current = assignments::load(
            &fixture.state,
            ResourceType::Conversation,
            fixture.conversation_id,
            fixture.admin_id,
            recipient,
        )
        .await?;
        save(
            &fixture.state,
            ResourceType::Conversation,
            fixture.conversation_id,
            fixture.admin_id,
            recipient,
            SaveAssignments {
                expected_version: current.version,
                roles: roles.iter().map(|role| role.to_string()).collect(),
                grant_reason: "Test".into(),
            },
        )
        .await
    }

    async fn group_roles(fixture: &Fixture) -> Vec<String> {
        assignments::load(
            &fixture.state,
            ResourceType::Conversation,
            fixture.conversation_id,
            fixture.admin_id,
            Recipient::Group(fixture.group_id),
        )
        .await
        .unwrap()
        .roles
    }

    fn emails_with(fixture: &Fixture, template: &str) -> Vec<SentEmail> {
        fixture
            .sent
            .lock()
            .unwrap()
            .iter()
            .filter(|email| email.template == template)
            .cloned()
            .collect()
    }

    async fn invitation_id(fixture: &Fixture) -> Uuid {
        sqlx::query_scalar("SELECT id FROM organization_conversation_invitation")
            .fetch_one(&fixture.state.db)
            .await
            .unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn first_roles_for_an_organization_are_proposed_not_granted(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(pool, Some("contact@org.example")).await?;

        let snapshot = assign(&fixture, &["observer"]).await?;

        assert_eq!(
            snapshot.invitation_sent_to.as_deref(),
            Some("contact@org.example")
        );
        assert!(group_roles(&fixture).await.is_empty());
        let invitations = emails_with(&fixture, "platform_invitation.html");
        assert_eq!(invitations.len(), 1);
        assert_eq!(invitations[0].to, "contact@org.example");
        assert!(invitations[0].context.contains(&format!(
            "/organization-invitations/{}",
            invitation_id(&fixture).await
        )));
        assert!(invitations[0].context.contains("observer"));
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn organizations_without_a_contact_email_are_granted_directly(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(pool, None).await?;

        let snapshot = assign(&fixture, &["observer"]).await?;

        assert_eq!(snapshot.invitation_sent_to, None);
        assert_eq!(group_roles(&fixture).await, vec!["observer".to_string()]);
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn organizations_with_existing_roles_are_updated_without_an_invitation(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(pool, Some("contact@org.example")).await?;
        sqlx::query(
            "INSERT INTO conversation_group_permissions (group_id, resource_id, role_name, grant_reason)
             VALUES ($1, $2, 'observer', 'Test')",
        )
        .bind(fixture.group_id)
        .bind(fixture.conversation_id)
        .execute(&fixture.state.db)
        .await?;

        let snapshot = assign(&fixture, &["observer", "moderator"]).await?;

        assert_eq!(snapshot.invitation_sent_to, None);
        assert_eq!(group_roles(&fixture).await.len(), 2);
        assert!(emails_with(&fixture, "platform_invitation.html").is_empty());
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn accepting_grants_the_roles_and_emails_conversation_admins(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(pool, Some("contact@org.example")).await?;
        permissions::grant_role(
            &fixture.state,
            GrantRoleRequest {
                actor_id: ActorId::User(fixture.admin_id),
                permission_triplet: PermissionTriplet(
                    "conversation",
                    &fixture.conversation_id,
                    "admin",
                ),
                granted_by: &fixture.admin_id,
                grant_reason: "Test",
            },
        )
        .await?;
        assign(&fixture, &["observer", "moderator"]).await?;
        let id = invitation_id(&fixture).await;

        let details = accept(&fixture.state, id, fixture.admin_id).await?;

        assert_eq!(details.organization_id, fixture.organization_id);
        let mut roles = group_roles(&fixture).await;
        roles.sort();
        assert_eq!(roles, vec!["moderator".to_string(), "observer".to_string()]);
        let notices = emails_with(&fixture, "organization_added_to_conversation.html");
        let admin = users::get_user_by_id(&fixture.admin_id, &fixture.state.db).await?;
        assert!(
            notices
                .iter()
                .any(|email| Some(&email.to) == admin.email.as_ref())
        );
        assert!(matches!(
            accept(&fixture.state, id, fixture.admin_id).await,
            Err(ComhairleError::ResourceNotFound(_))
        ));
        Ok(())
    }

    #[sqlx::test(migrator = "crate::SQLX_MIGRATOR")]
    async fn only_organization_administrators_can_accept(
        pool: sqlx::PgPool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = fixture(pool, Some("contact@org.example")).await?;
        let mut outsider = UserSession::new("outsider", TEST_PASSWORD, "outsider@example.com");
        outsider.signup(&fixture.app).await?;
        assign(&fixture, &["observer"]).await?;
        let id = invitation_id(&fixture).await;

        let attempt = accept(&fixture.state, id, outsider.id.unwrap()).await;

        assert!(matches!(attempt, Err(ComhairleError::UserNotAuthorized)));
        assert!(group_roles(&fixture).await.is_empty());
        let details = details(&fixture.state, id, outsider.id.unwrap()).await?;
        assert!(!details.can_accept);
        Ok(())
    }
}
