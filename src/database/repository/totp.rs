use chrono::{DateTime, Utc};
use sqlx::PgConnection;

use crate::{crypto::Encrypted, database::DatabaseError};

pub struct TotpDeveloperWithSecretRow {
    pub secret_encrypted: Encrypted,
    pub confirmed_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[tracing::instrument(skip_all, fields(developer_id = ?developer_id))]
pub async fn find_with_secret(
    developer_id: i32,
    conn: &mut PgConnection,
) -> Result<Option<TotpDeveloperWithSecretRow>, DatabaseError> {
    sqlx::query_as!(
        TotpDeveloperWithSecretRow,
        r#"SELECT secret_encrypted as "secret_encrypted: _", confirmed_at, expires_at FROM totp_developer
        WHERE developer_id = $1"#,
        developer_id
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = ?developer_id))]
pub async fn upsert_unconfirmed(
    developer_id: i32,
    secret_encrypted: &Encrypted,
    expires_at: DateTime<Utc>,
    conn: &mut PgConnection,
) -> Result<bool, DatabaseError> {
    sqlx::query!(
        "INSERT INTO totp_developer
        (developer_id, secret_encrypted, expires_at)
        VALUES ($1, $2, $3)
        ON CONFLICT (developer_id)
        DO UPDATE
            SET secret_encrypted = EXCLUDED.secret_encrypted,
            expires_at = EXCLUDED.expires_at,
            created_at = NOW(),
            last_used_step = 0
        WHERE totp_developer.confirmed_at IS NULL",
        developer_id,
        secret_encrypted as _,
        expires_at
    )
    .execute(&mut *conn)
    .await
    .map(|result| result.rows_affected() == 1)
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = ?id))]
pub async fn exists_confirmed_for_developer(
    id: i32,
    conn: &mut PgConnection,
) -> Result<bool, DatabaseError> {
    sqlx::query!(
        "SELECT developer_id FROM totp_developer
        WHERE developer_id = $1
        AND confirmed_at IS NOT NULL",
        id
    )
    .fetch_optional(&mut *conn)
    .await
    .map(|opt| opt.is_some())
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = ?developer_id))]
pub async fn use_step(
    developer_id: i32,
    step: i64,
    conn: &mut PgConnection,
) -> Result<bool, DatabaseError> {
    sqlx::query!(
        "UPDATE totp_developer
        SET last_used_step = $2
        WHERE developer_id = $1
        AND last_used_step < $2",
        developer_id,
        step
    )
    .execute(&mut *conn)
    .await
    .map(|result| result.rows_affected() == 1)
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = ?developer_id))]
pub async fn confirm(developer_id: i32, conn: &mut PgConnection) -> Result<bool, DatabaseError> {
    sqlx::query!(
        "UPDATE totp_developer
        SET confirmed_at = NOW(),
            expires_at = NULL
        WHERE developer_id = $1
        AND confirmed_at IS NULL
        AND expires_at > NOW()",
        developer_id
    )
    .execute(&mut *conn)
    .await
    .map(|result| result.rows_affected() == 1)
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = ?developer_id))]
pub async fn delete(developer_id: i32, conn: &mut PgConnection) -> Result<bool, DatabaseError> {
    sqlx::query!(
        "DELETE FROM totp_developer
        WHERE developer_id = $1",
        developer_id
    )
    .execute(&mut *conn)
    .await
    .map(|result| result.rows_affected() == 1)
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = ?developer_id))]
pub async fn delete_recovery_codes(
    developer_id: i32,
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    sqlx::query!(
        "DELETE FROM totp_recovery_codes
        WHERE developer_id = $1",
        developer_id
    )
    .execute(&mut *conn)
    .await
    .map(|_| ())
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

/// Replaces every recovery code of the developer. Run inside a transaction.
#[tracing::instrument(skip_all, fields(developer_id = ?developer_id))]
pub async fn replace_recovery_codes(
    developer_id: i32,
    code_hashes: &[String],
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    delete_recovery_codes(developer_id, &mut *conn).await?;

    sqlx::query!(
        "INSERT INTO totp_recovery_codes (developer_id, code_hash)
        SELECT $1, code_hash FROM UNNEST($2::text[]) AS t(code_hash)",
        developer_id,
        code_hashes
    )
    .execute(&mut *conn)
    .await
    .map(|_| ())
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = ?developer_id))]
pub async fn use_recovery_code(
    developer_id: i32,
    code_hash: &str,
    conn: &mut PgConnection,
) -> Result<bool, DatabaseError> {
    sqlx::query!(
        "UPDATE totp_recovery_codes
        SET used_at = NOW()
        WHERE developer_id = $1
        AND code_hash = $2
        AND used_at IS NULL",
        developer_id,
        code_hash
    )
    .execute(&mut *conn)
    .await
    .map(|result| result.rows_affected() == 1)
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

pub async fn cleanup(conn: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query!("DELETE FROM totp_developer WHERE expires_at < NOW()")
        .execute(&mut *conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}

/// Returns the number of unused recovery codes, or `None` when TOTP isn't enabled.
#[tracing::instrument(skip_all, fields(developer_id = ?developer_id))]
pub async fn remaining_recovery_codes(
    developer_id: i32,
    conn: &mut PgConnection,
) -> Result<Option<i64>, DatabaseError> {
    sqlx::query_scalar!(
        r#"SELECT (
            SELECT COUNT(*) FROM totp_recovery_codes
            WHERE developer_id = $1
            AND used_at IS NULL
        ) as "remaining!"
        FROM totp_developer
        WHERE developer_id = $1
        AND confirmed_at IS NOT NULL"#,
        developer_id
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}
