CREATE TABLE github_link_requests (
    state_hash TEXT NOT NULL PRIMARY KEY,
    developer_id INTEGER NOT NULL REFERENCES developers(id) ON DELETE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL
);
