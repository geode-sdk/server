DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM developers WHERE github_user_id IS NULL) THEN
        RAISE EXCEPTION 'cannot revert: some developers have no GitHub account; migrate or remove them first';
    END IF;
END $$;

DROP INDEX developers_github_user_id_idx;

ALTER TABLE developers ALTER COLUMN github_user_id SET NOT NULL;
