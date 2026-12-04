use chrono::{DateTime, Utc};
use sqlx::PgConnection;

use crate::{database::DatabaseError, email::blocklist::ApprovedEmailAddress};

pub struct RegistrationRequest {
    pub email: String,
    pub username: String,
    pub password_hash: String,
}

#[tracing::instrument(skip_all, fields(username = %username))]
pub async fn create(
    email: &ApprovedEmailAddress,
    username: &str,
    password_hash: &str,
    token_hash: &str,
    expires_at: &DateTime<Utc>,
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    let email = email.email().to_string().to_lowercase();

    sqlx::query!(
        "INSERT INTO registration_requests (email, username, password, token_hash, expires_at)
        VALUES ($1, $2, $3, $4, $5)
        ON CONFLICT (email)
        DO UPDATE SET
            username = EXCLUDED.username,
            password = EXCLUDED.password,
            token_hash = EXCLUDED.token_hash,
            created_at = NOW(),
            expires_at = EXCLUDED.expires_at",
        email,
        username,
        password_hash,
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
) -> Result<Option<RegistrationRequest>, DatabaseError> {
    sqlx::query_as!(
        RegistrationRequest,
        "DELETE FROM registration_requests
        WHERE token_hash = $1
        AND expires_at > NOW()
        RETURNING email, username, password as password_hash",
        token_hash
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all)]
pub async fn cleanup(conn: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query!("DELETE FROM registration_requests WHERE expires_at < NOW()")
        .execute(&mut *conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}
