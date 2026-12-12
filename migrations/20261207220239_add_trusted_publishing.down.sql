-- Add down migration script here

DROP TABLE IF EXISTS oidc_used_jtis;
DROP TABLE IF EXISTS publish_tokens;
DROP TABLE IF EXISTS mod_version_provenance;
DROP INDEX IF EXISTS idx_trusted_publishers;
DROP TABLE IF EXISTS trusted_publishers;
