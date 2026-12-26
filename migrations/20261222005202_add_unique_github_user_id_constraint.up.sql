-- Add up migration script here

ALTER TABLE developers ADD CONSTRAINT developers_github_user_id_key UNIQUE (github_user_id);