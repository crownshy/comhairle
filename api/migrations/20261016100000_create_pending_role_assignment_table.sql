-- Roles proposed for an email address that has no account yet. They are granted when the
-- invited person signs up or verifies that email address, if the inviter can still grant them.
CREATE TABLE pending_role_assignment (
    id uuid PRIMARY KEY DEFAULT uuid_generate_v4 (),
    email text NOT NULL,
    resource_type text NOT NULL CHECK (resource_type IN ('system', 'conversation', 'organization')),
    resource_id uuid NOT NULL,
    role_name text NOT NULL,
    grant_reason text NOT NULL,
    invited_by uuid REFERENCES comhairle_user (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL DEFAULT now() + interval '14 days',
    UNIQUE (email, resource_type, resource_id, role_name)
);
