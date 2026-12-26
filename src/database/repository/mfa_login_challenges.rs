use chrono::{DateTime, Utc};
use sqlx::PgConnection;

use crate::database::DatabaseError;

#[tracing::instrument(skip_all, fields(developer_id = %developer_id))]
pub async fn create(
    developer_id: i32,
    token_hash: &str,
    expires_at: DateTime<Utc>,
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    sqlx::query!(
        "INSERT INTO mfa_login_challenges (token_hash, developer_id, expires_at)
        VALUES ($1, $2, $3)",
        token_hash,
        developer_id,
        expires_at
    )
    .execute(&mut *conn)
    .await
    .map(|_| ())
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

/// Counts an attempt against a valid challenge and returns its developer, or `None` when the
/// challenge is unknown, expired, or out of attempts.
#[tracing::instrument(skip_all)]
pub async fn claim_attempt(
    token_hash: &str,
    max_attempts: i16,
    conn: &mut PgConnection,
) -> Result<Option<i32>, DatabaseError> {
    sqlx::query_scalar!(
        "UPDATE mfa_login_challenges
        SET attempts = attempts + 1
        WHERE token_hash = $1
        AND expires_at > NOW()
        AND attempts < $2
        RETURNING developer_id",
        token_hash,
        max_attempts
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all)]
pub async fn delete(token_hash: &str, conn: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query!(
        "DELETE FROM mfa_login_challenges WHERE token_hash = $1",
        token_hash
    )
    .execute(&mut *conn)
    .await
    .map(|_| ())
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = %developer_id))]
pub async fn delete_for_developer(
    developer_id: i32,
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    sqlx::query!(
        "DELETE FROM mfa_login_challenges WHERE developer_id = $1",
        developer_id
    )
    .execute(&mut *conn)
    .await
    .map(|_| ())
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

pub async fn cleanup(conn: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query!("DELETE FROM mfa_login_challenges WHERE expires_at < NOW()")
        .execute(&mut *conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}
