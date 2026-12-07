-- Add up migration script here

CREATE TABLE totp_developer (
    developer_id INTEGER NOT NULL PRIMARY KEY,
    -- TOTP secret is always 20 bytes so we can check the size
    secret_encrypted BYTEA NOT NULL CHECK (octet_length(secret_encrypted) = 61),
    confirmed_at TIMESTAMPTZ,
    expires_at TIMESTAMPTZ CHECK ((confirmed_at IS NULL) = (expires_at IS NOT NULL)),
    last_used_step BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),

    FOREIGN KEY (developer_id) REFERENCES developers(id) ON DELETE CASCADE
);

CREATE TABLE totp_recovery_codes (
    developer_id INTEGER NOT NULL,
    code_hash TEXT NOT NULL,
    used_at TIMESTAMPTZ,

    PRIMARY KEY (developer_id, code_hash),
    FOREIGN KEY (developer_id) REFERENCES developers(id) ON DELETE CASCADE
);

CREATE INDEX idx_totp_recovery_codes_developer ON totp_recovery_codes(developer_id);

CREATE TABLE mfa_login_challenges (
    token_hash TEXT NOT NULL PRIMARY KEY,
    developer_id INTEGER NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    attempts SMALLINT NOT NULL DEFAULT 0 CHECK (attempts >= 0),

    FOREIGN KEY (developer_id) REFERENCES developers(id) ON DELETE CASCADE
);

CREATE INDEX idx_mfa_login_challenges_developer ON mfa_login_challenges(developer_id);
