use crate::database::DatabaseError;
use crate::types::models::github_login_attempt::StoredLoginAttempt;
use ipnetwork::IpNetwork;
use sqlx::PgConnection;
use uuid::Uuid;

#[tracing::instrument(skip_all)]
pub async fn get_one_by_uuid(
    uuid: Uuid,
    pool: &mut PgConnection,
) -> Result<Option<StoredLoginAttempt>, DatabaseError> {
    sqlx::query_as!(
        StoredLoginAttempt,
        "SELECT
            uid as uuid,
            ip,
            interval,
            expires_in,
            created_at,
            last_poll,
            challenge_uri as uri,
            device_code,
            user_code
        FROM github_login_attempts
        WHERE uid = $1",
        uuid
    )
    .fetch_optional(pool)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all)]
pub async fn count_recent_by_ip(
    ip: IpNetwork,
    conn: &mut PgConnection,
) -> Result<i64, DatabaseError> {
    sqlx::query_scalar!(
        "SELECT COUNT(*) FROM github_login_attempts WHERE ip = $1 AND created_at > NOW() - INTERVAL '5 minute'",
        ip
    )
    .fetch_one(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
    .map(|count| count.unwrap_or(0))
}

#[tracing::instrument(skip_all)]
pub async fn create(
    ip: IpNetwork,
    device_code: String,
    interval: i32,
    expires_in: i32,
    uri: &str,
    user_code: &str,
    pool: &mut PgConnection,
) -> Result<StoredLoginAttempt, DatabaseError> {
    sqlx::query_as!(
        StoredLoginAttempt,
        "INSERT INTO github_login_attempts
        (ip, device_code, interval, expires_in, challenge_uri, user_code) VALUES
        ($1, $2, $3, $4, $5, $6)
        RETURNING
            uid as uuid,
            ip,
            device_code,
            challenge_uri as uri,
            user_code,
            interval,
            expires_in,
            created_at,
            last_poll",
        ip,
        device_code,
        interval,
        expires_in,
        uri,
        user_code
    )
    .fetch_one(&mut *pool)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all)]
pub async fn try_poll(uuid: Uuid, conn: &mut PgConnection) -> Result<bool, DatabaseError> {
    let res = sqlx::query!(
        r#"UPDATE github_login_attempts
        SET last_poll = NOW()
        WHERE uid = $1
            AND last_poll + MAKE_INTERVAL(secs => "interval") < NOW()"#,
        uuid
    )
    .execute(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(res.rows_affected() == 1)
}

#[tracing::instrument(skip_all)]
pub async fn slow_down(
    uuid: Uuid,
    new_interval: Option<i32>,
    conn: &mut PgConnection,
) -> Result<Option<i32>, DatabaseError> {
    sqlx::query_scalar!(
        r#"UPDATE github_login_attempts
        SET "interval" = GREATEST("interval", COALESCE($2, "interval" + 5)),
            last_poll = NOW()
        WHERE uid = $1
        RETURNING "interval""#,
        uuid,
        new_interval
    )
    .fetch_optional(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all)]
pub async fn remove(uuid: Uuid, conn: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query!("DELETE FROM github_login_attempts WHERE uid = $1", uuid)
        .execute(conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}

#[tracing::instrument(skip_all)]
pub async fn cleanup(conn: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query!(
        "DELETE FROM github_login_attempts
        WHERE created_at + expires_in * INTERVAL '1 second' < NOW()"
    )
    .execute(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}
