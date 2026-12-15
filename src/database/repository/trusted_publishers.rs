use chrono::{DateTime, Utc};
use sqlx::PgConnection;

use crate::{
    auth::oidc::providers::ForgeKind, database::DatabaseError, http::endpoints::trusted_publishers::CreateTrustedPublisherPayload, types::models::trusted_publisher::{ModVersionProvenance, PublishToken, TrustedPublisher},
};

pub async fn get_for_mod(
    id: &str,
    conn: &mut PgConnection,
) -> Result<Vec<TrustedPublisher>, DatabaseError> {
    sqlx::query_as!(
        TrustedPublisher,
        "SELECT
            tp.id, tp.mod_id, tp.repository_id, tp.repository_owner_id, tp.repository_name,
            tp.workflow_path, tp.provider as \"provider: _\", tp.environment,
            tp.created_by, tp.created_at, developers.display_name as created_by_display_name, tp.last_used_at,
            ARRAY(
                SELECT e.event FROM trusted_publisher_events e
                WHERE e.publisher_id = tp.id ORDER BY e.event
            ) AS \"allowed_events!\",
            NULLIF(ARRAY(
                SELECT r.pattern FROM trusted_publisher_ref_patterns r
                WHERE r.publisher_id = tp.id ORDER BY r.pattern
            ), '{}'::text[]) AS \"allowed_ref_patterns?\"
        FROM trusted_publishers tp
        INNER JOIN developers ON tp.created_by = developers.id
        WHERE tp.mod_id = $1
        ",
        id
    )
    .fetch_all(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

pub async fn create(
    mod_id: &str,
    payload: &CreateTrustedPublisherPayload,
    workflow_path: String,
    repository_name: String,
    repository_id: i64,
    repository_owner_id: i64,
    created_by: i32,
    conn: &mut PgConnection,
) -> Result<TrustedPublisher, DatabaseError> {
    sqlx::query_as!(
        TrustedPublisher,
        "WITH tp AS (
            INSERT INTO trusted_publishers
                (mod_id, repository_id, repository_owner_id, repository_name,
                workflow_path, provider, environment, created_by)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $10)
            RETURNING *
        ), ev AS (
            INSERT INTO trusted_publisher_events (publisher_id, event)
            SELECT tp.id, e FROM tp, unnest($8::text[]) AS e
        ), rp AS (
            INSERT INTO trusted_publisher_ref_patterns (publisher_id, pattern)
            SELECT tp.id, p FROM tp, unnest($9::text[]) AS p
        )
        SELECT
            tp.id, tp.mod_id, tp.repository_id, tp.repository_owner_id, tp.repository_name,
            tp.workflow_path, tp.provider as \"provider: _\", tp.environment,
            $8::text[] AS \"allowed_events!\",
            $9::text[] AS \"allowed_ref_patterns?\",
            tp.created_by, tp.created_at, tp.last_used_at,
            (SELECT display_name FROM developers WHERE id = tp.created_by) AS \"created_by_display_name!\"
        FROM tp",
        mod_id,
        repository_id,
        repository_owner_id,
        repository_name,
        workflow_path,
        payload.provider as ForgeKind,
        payload.environment,
        &payload.allowed_events,
        payload.allowed_ref_patterns.as_deref(),
        created_by
    )
    .fetch_one(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

pub async fn delete(id: i32, mod_id: &str, conn: &mut PgConnection) -> Result<bool, DatabaseError> {
    let result = sqlx::query!(
        "DELETE FROM trusted_publishers WHERE id = $1 AND mod_id = $2",
        id,
        mod_id
    )
    .execute(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(result.rows_affected() > 0)
}

pub async fn used(id: i32, conn: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query!(
        "UPDATE trusted_publishers
        SET last_used_at = NOW()
        WHERE id = $1",
        id,
    )
    .execute(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}

pub async fn mark_jti(
    jti: String,
    issuer: String,
    exp: DateTime<Utc>,
    conn: &mut PgConnection,
) -> Result<bool, DatabaseError> {
    let result = sqlx::query!(
        "INSERT INTO oidc_used_jtis
            (jti, issuer, expires_at)
        VALUES ($1, $2, $3)
        ON CONFLICT DO NOTHING",
        jti,
        issuer,
        exp,
    )
    .execute(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(result.rows_affected() == 0)
}

pub async fn create_publish_token(
    hash: String,
    pid: i32,
    provenance: ModVersionProvenance,
    exp: DateTime<Utc>,
    conn: &mut PgConnection,
) -> Result<PublishToken, DatabaseError> {
    let row = sqlx::query!(
        "INSERT INTO publish_tokens
            (token_hash, publisher_id, repository, workflow_path,
            provider, git_ref, commit_sha, run_id, run_url, expires_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
        RETURNING token_hash, publisher_id, repository, workflow_path,
        provider as \"provider: ForgeKind\", git_ref, commit_sha, run_id, run_url, expires_at",
        hash,
        pid,
        provenance.repository,
        provenance.workflow_path,
        provenance.provider as ForgeKind,
        provenance.git_ref,
        provenance.commit_sha,
        provenance.run_id,
        provenance.run_url,
        exp,
    )
    .fetch_one(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(PublishToken {
        token_hash: row.token_hash,
        publisher_id: row.publisher_id,
        provenance: ModVersionProvenance {
            repository: row.repository,
            workflow_path: row.workflow_path,
            provider: row.provider,
            git_ref: row.git_ref,
            commit_sha: row.commit_sha,
            run_id: row.run_id,
            run_url: row.run_url,
        },
        expires_at: row.expires_at,
    })
}

#[derive(sqlx::FromRow)]
struct PublisherFromTokenHashRow {
    pub id: i32,
    pub mod_id: String,
    pub repository_id: i64,
    pub repository_owner_id: i64,
    pub repository_name: String,
    pub allowed_workflow_path: String,
    pub environment: Option<String>,
    pub allowed_events: Vec<String>,
    pub allowed_ref_patterns: Option<Vec<String>>,
    pub created_by: i32,
    pub created_by_display_name: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub repository: String,
    pub workflow_path: String,
    pub provider: ForgeKind,
    pub git_ref: String,
    pub commit_sha: String,
    pub run_id: String,
    pub run_url: String,
}

pub async fn get_publisher_from_token_hash(
    hash: String,
    conn: &mut PgConnection,
) -> Result<Option<(TrustedPublisher, ModVersionProvenance)>, DatabaseError> {
    let result = sqlx::query_as!(
        PublisherFromTokenHashRow,
        "SELECT
            tp.id, tp.mod_id, tp.repository_id, tp.repository_owner_id,
            tp.repository_name, tp.workflow_path as allowed_workflow_path, tp.environment,
            ARRAY(
                SELECT e.event FROM trusted_publisher_events e
                WHERE e.publisher_id = tp.id ORDER BY e.event
            ) AS \"allowed_events!\",
            NULLIF(ARRAY(
                SELECT r.pattern FROM trusted_publisher_ref_patterns r
                WHERE r.publisher_id = tp.id ORDER BY r.pattern
            ), '{}'::text[]) AS \"allowed_ref_patterns?\",
            tp.created_by,
            tp.created_at, tp.last_used_at, pt.repository, pt.workflow_path, tp.provider as \"provider: _\",
            pt.git_ref, pt.commit_sha, pt.run_id, pt.run_url, developers.display_name as created_by_display_name
        FROM publish_tokens pt
        JOIN trusted_publishers tp ON tp.id = pt.publisher_id
        JOIN developers ON tp.created_by = developers.id
        WHERE pt.token_hash = $1 AND pt.expires_at > NOW()",
        hash,
    )
    .fetch_optional(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    if let Some(result) = result {
        let publisher = TrustedPublisher {
            id: result.id,
            mod_id: result.mod_id,
            repository_id: result.repository_id,
            repository_owner_id: result.repository_owner_id,
            repository_name: result.repository_name,
            workflow_path: result.allowed_workflow_path,
            provider: result.provider,
            environment: result.environment,
            allowed_events: result.allowed_events,
            allowed_ref_patterns: result.allowed_ref_patterns,
            created_by: result.created_by,
            created_by_display_name: result.created_by_display_name,
            created_at: result.created_at,
            last_used_at: result.last_used_at,
        };

        let provenance = ModVersionProvenance {
            repository: result.repository,
            workflow_path: result.workflow_path,
            provider: result.provider,
            git_ref: result.git_ref,
            commit_sha: result.commit_sha,
            run_id: result.run_id,
            run_url: result.run_url,
        };

        return Ok(Some((publisher, provenance)))
    }

    Ok(None)
}

pub async fn cleanup_publish_tokens(conn: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query!("DELETE FROM publish_tokens WHERE expires_at <= NOW()")
        .execute(conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}

pub async fn cleanup_oidc_jtis(conn: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query!("DELETE FROM oidc_used_jtis WHERE expires_at <= NOW() - INTERVAL '30 seconds'")
        .execute(conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}
