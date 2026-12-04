ALTER TABLE developers ALTER COLUMN github_user_id DROP NOT NULL;

CREATE UNIQUE INDEX developers_github_user_id_idx ON developers(github_user_id);
