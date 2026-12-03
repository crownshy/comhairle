-- Roles proposed for an organization on a conversation it has no access to yet. They are granted
-- to the organization's members group when one of its administrators accepts the invitation.
CREATE TABLE organization_conversation_invitation (
    id uuid PRIMARY KEY DEFAULT uuid_generate_v4 (),
    conversation_id uuid NOT NULL REFERENCES conversation (id) ON DELETE CASCADE,
    organization_id uuid NOT NULL REFERENCES organization (id) ON DELETE CASCADE,
    role_names text[] NOT NULL,
    grant_reason text NOT NULL,
    invited_by uuid REFERENCES comhairle_user (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL DEFAULT now() + interval '14 days',
    UNIQUE (conversation_id, organization_id)
);
