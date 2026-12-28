ALTER TABLE relay.users
    ALTER COLUMN password_hash DROP NOT NULL,
    ADD COLUMN display_name text CHECK (char_length(display_name) BETWEEN 1 AND 100),
    ADD COLUMN avatar_url text CHECK (char_length(avatar_url) BETWEEN 1 AND 2048);

ALTER TABLE relay.sessions ADD COLUMN identity_verified_at timestamptz;

CREATE TABLE relay.external_accounts (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES relay.users ON DELETE CASCADE,
    authority text NOT NULL,
    subject text NOT NULL CHECK (char_length(subject) BETWEEN 1 AND 255),
    sign_in_enabled boolean NOT NULL DEFAULT true,
    visible boolean NOT NULL DEFAULT false,
    profile_imported boolean NOT NULL DEFAULT false,
    profile_name text CHECK (char_length(profile_name) BETWEEN 1 AND 100),
    profile_avatar text CHECK (char_length(profile_avatar) BETWEEN 1 AND 2048),
    profile_url text CHECK (char_length(profile_url) BETWEEN 1 AND 2048),
    UNIQUE (authority, subject)
);
CREATE INDEX external_accounts_by_user ON relay.external_accounts (user_id, id);

CREATE TABLE relay.federation_attempts (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    provider text NOT NULL,
    authority text NOT NULL,
    operation text NOT NULL CHECK (operation IN ('login', 'register', 'link', 'verify', 'profile')),
    user_id uuid,
    session_id uuid,
    account_id uuid,
    sign_in_enabled boolean NOT NULL DEFAULT true,
    username text,
    invitation_hash bytea,
    polling_hash bytea NOT NULL CHECK (octet_length(polling_hash) = 32),
    pairing_hash bytea CHECK (octet_length(pairing_hash) = 32),
    state_hash bytea CHECK (octet_length(state_hash) = 32),
    browser_hash bytea CHECK (octet_length(browser_hash) = 32),
    verifier text,
    nonce text,
    outcome jsonb,
    expires_at timestamptz NOT NULL DEFAULT (clock_timestamp() + interval '5 minutes'),
    CHECK ((session_id IS NULL) = (user_id IS NULL))
);
CREATE INDEX federation_attempts_by_expiry ON relay.federation_attempts (expires_at);
CREATE INDEX federation_attempts_by_session ON relay.federation_attempts (session_id);

CREATE TABLE relay.steam_response_nonces (
    nonce text PRIMARY KEY,
    expires_at timestamptz NOT NULL DEFAULT (clock_timestamp() + interval '10 minutes')
);
CREATE INDEX steam_response_nonces_by_expiry ON relay.steam_response_nonces (expires_at);
