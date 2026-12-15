-- Add up migration script here

CREATE TYPE provider_type AS ENUM ('github', 'codeberg');

CREATE TABLE trusted_publishers (
    id SERIAL PRIMARY KEY NOT NULL,
    mod_id TEXT NOT NULL REFERENCES mods(id) ON DELETE CASCADE,
    repository_id BIGINT NOT NULL,
    repository_owner_id BIGINT NOT NULL,
    repository_name TEXT NOT NULL,
    workflow_path TEXT NOT NULL,
    provider provider_type NOT NULL DEFAULT 'github',
    environment TEXT,
    created_by INTEGER NOT NULL REFERENCES developers(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_used_at TIMESTAMPTZ,
    UNIQUE NULLS NOT DISTINCT (mod_id, provider, repository_id, workflow_path, environment)
);

CREATE TABLE trusted_publisher_events (
    publisher_id INTEGER NOT NULL REFERENCES trusted_publishers(id) ON DELETE CASCADE,
    event TEXT NOT NULL,
    PRIMARY KEY (publisher_id, event)
);

CREATE TABLE trusted_publisher_ref_patterns (
    publisher_id INTEGER NOT NULL REFERENCES trusted_publishers(id) ON DELETE CASCADE,
    pattern TEXT NOT NULL,
    PRIMARY KEY (publisher_id, pattern)
);


CREATE TABLE publish_tokens (
    token_hash TEXT PRIMARY KEY,
    publisher_id INTEGER NOT NULL REFERENCES trusted_publishers(id) ON DELETE CASCADE,
    repository TEXT NOT NULL,
    workflow_path TEXT NOT NULL,
    provider provider_type NOT NULL DEFAULT 'github',
    git_ref TEXT NOT NULL,
    commit_sha TEXT NOT NULL,
    run_id TEXT NOT NULL,
    run_url TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX idx_publish_tokens ON publish_tokens(publisher_id);

CREATE TABLE mod_version_provenance (
    mod_version_id INTEGER PRIMARY KEY REFERENCES mod_versions(id) ON DELETE CASCADE,
    publisher_id INTEGER NOT NULL, -- future proofing
    repository TEXT NOT NULL,
    workflow_path TEXT NOT NULL,
    provider provider_type NOT NULL DEFAULT 'github',
    git_ref TEXT NOT NULL,
    commit_sha TEXT NOT NULL,
    run_id TEXT NOT NULL,
    run_url TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE oidc_used_jtis (
    jti TEXT NOT NULL,
    issuer TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (jti, issuer)
);