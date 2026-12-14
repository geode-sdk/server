use chrono::{DateTime, Utc};
use sqlx::PgConnection;

use crate::database::DatabaseError;

#[tracing::instrument(skip_all, fields(developer_id = %developer_id))]
pub async fn create(
    state_hash: &str,
    developer_id: i32,
    expires_at: &DateTime<Utc>,
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    sqlx::query!(
        "INSERT INTO github_link_requests (state_hash, developer_id, expires_at)
        VALUES ($1, $2, $3)",
        state_hash,
        developer_id,
        expires_at
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}

/// Returns false if the state doesn't exist, has expired or belongs to another developer.
#[tracing::instrument(skip_all, fields(developer_id = %developer_id))]
pub async fn consume(
    state_hash: &str,
    developer_id: i32,
    conn: &mut PgConnection,
) -> Result<bool, DatabaseError> {
    sqlx::query!(
        "DELETE FROM github_link_requests
        WHERE state_hash = $1
        AND developer_id = $2
        AND expires_at > NOW()",
        state_hash,
        developer_id
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map(|result| result.rows_affected() > 0)
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all)]
pub async fn cleanup(conn: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query!("DELETE FROM github_link_requests WHERE expires_at < NOW()")
        .execute(&mut *conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}
