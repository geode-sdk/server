-- Add down migration script here

ALTER TABLE developers DROP CONSTRAINT IF EXISTS developers_github_user_id_key;