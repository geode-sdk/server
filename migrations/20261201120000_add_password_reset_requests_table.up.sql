-- Add up migration script here

CREATE TABLE password_reset_requests (
    developer_id INTEGER NOT NULL PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,

    FOREIGN KEY (developer_id) REFERENCES developers(id) ON DELETE CASCADE
);
