use chrono::{DateTime, Duration, Utc};
use sqlx::PgConnection;

use crate::database::DatabaseError;

#[tracing::instrument(skip_all, fields(developer_id = %developer_id))]
pub async fn has_recent_request(
    developer_id: i32,
    within: Duration,
    conn: &mut PgConnection,
) -> Result<bool, DatabaseError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS(
            SELECT 1 FROM password_reset_requests
            WHERE developer_id = $1
            AND created_at > NOW() - make_interval(secs => $2)
        ) as "exists!""#,
        developer_id,
        within.num_seconds() as f64
    )
    .fetch_one(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all)]
pub async fn find_developer_for_token_hash(
    token_hash: &str,
    conn: &mut PgConnection,
) -> Result<Option<i32>, DatabaseError> {
    sqlx::query_scalar!(
        "SELECT developer_id FROM password_reset_requests
        WHERE token_hash = $1
        AND expires_at > NOW()",
        token_hash
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = %developer_id))]
pub async fn create(
    developer_id: i32,
    token_hash: &str,
    expires_at: &DateTime<Utc>,
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    sqlx::query!(
        "INSERT INTO password_reset_requests (developer_id, token_hash, expires_at)
        VALUES ($1, $2, $3)
        ON CONFLICT (developer_id)
        DO UPDATE SET
            token_hash = EXCLUDED.token_hash,
            created_at = NOW(),
            expires_at = EXCLUDED.expires_at",
        developer_id,
        token_hash,
        expires_at
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}

#[tracing::instrument(skip_all)]
pub async fn consume(
    token_hash: &str,
    conn: &mut PgConnection,
) -> Result<Option<i32>, DatabaseError> {
    sqlx::query_scalar!(
        "DELETE FROM password_reset_requests
        WHERE token_hash = $1
        AND expires_at > NOW()
        RETURNING developer_id",
        token_hash
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = %developer_id))]
pub async fn delete_for_developer(
    developer_id: i32,
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    sqlx::query!(
        "DELETE FROM password_reset_requests WHERE developer_id = $1",
        developer_id
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}

#[tracing::instrument(skip_all)]
pub async fn cleanup(conn: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query!("DELETE FROM password_reset_requests WHERE expires_at < NOW()")
        .execute(&mut *conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}
