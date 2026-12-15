-- Add down migration script here

DROP TABLE IF EXISTS oidc_used_jtis;
DROP INDEX IF EXISTS idx_publish_tokens;
DROP TABLE IF EXISTS publish_tokens;
DROP TABLE IF EXISTS mod_version_provenance;
DROP TABLE IF EXISTS trusted_publisher_events;
DROP TABLE IF EXISTS trusted_publisher_ref_patterns;
DROP TABLE IF EXISTS trusted_publishers;
DROP TYPE IF EXISTS provider_type;