use crate::database::{DatabaseError, SqlxErrorExt};
use crate::email::blocklist::ApprovedEmailAddress;
use crate::types::api::PaginatedData;
use crate::types::models::developer::{Developer, DeveloperBan, DeveloperEmailLogin, ModDeveloper};
use chrono::Utc;
use sqlx::PgConnection;
use sqlx::types::chrono::DateTime;
use std::collections::HashMap;
use uuid::Uuid;

const LOGIN_INFO_EMAIL_IDX: &str = "developer_login_info_email_lower_idx";
const LOGIN_INFO_PKEY: &str = "developer_login_info_pkey";
const USERNAME_IDX: &str = "developers_username_lower_idx";
const GITHUB_ID_IDX: &str = "developers_github_user_id_idx";

#[tracing::instrument(skip_all, fields(query = ?query))]
pub async fn index(
    query: Option<&str>,
    page: i64,
    per_page: i64,
    conn: &mut PgConnection,
) -> Result<PaginatedData<Developer>, DatabaseError> {
    let limit = per_page;
    let offset = (page - 1) * per_page;

    let result = sqlx::query_as!(
        Developer,
        "SELECT
            id,
            username,
            display_name,
            verified,
            admin,
            github_user_id as github_id
        FROM developers
        WHERE (
            ($1::text IS NULL OR username = $1)
            OR ($1::text IS NULL OR display_name ILIKE '%' || $1 || '%')
        )
        GROUP BY id
        LIMIT $2
        OFFSET $3",
        query,
        limit,
        offset
    )
    .fetch_all(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    let count = index_count(query, &mut *conn).await?;

    Ok(PaginatedData {
        data: result,
        count,
    })
}

#[tracing::instrument(skip_all, fields(query = ?query))]
pub async fn index_count(
    query: Option<&str>,
    conn: &mut PgConnection,
) -> Result<i64, DatabaseError> {
    sqlx::query!(
        "SELECT COUNT(id)
        FROM developers
        WHERE (
            ($1::text IS NULL OR username = $1)
            OR ($1::text IS NULL OR display_name ILIKE '%' || $1 || '%')
        )",
        query
    )
    .fetch_one(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map(|x| x.count.unwrap_or(0))
    .map_err(|e| e.into())
}

const MAX_USERNAME_SUFFIX: u32 = 100;

#[tracing::instrument(skip_all, fields(github_id = %github_id, username = %username))]
pub async fn fetch_or_insert_github(
    github_id: i64,
    username: &str,
    conn: &mut PgConnection,
) -> Result<Developer, DatabaseError> {
    if let Some(dev) = find_by_github_id(github_id, conn).await? {
        return Ok(dev);
    }

    for suffix in 1..=MAX_USERNAME_SUFFIX {
        let candidate = match suffix {
            1 => username.to_owned(),
            n => format!("{username}_{n}"),
        };

        if let Some(dev) = try_insert_github(github_id, &candidate, conn).await? {
            return Ok(dev);
        }

        // check for races on create - very rare!!
        if let Some(dev) = find_by_github_id(github_id, conn).await? {
            return Ok(dev);
        }
    }

    tracing::error!("no free username found for GitHub user {username}");
    Err(DatabaseError::Conflict(
        "Could not find a free username for this account".into(),
    ))
}

async fn find_by_github_id(
    github_id: i64,
    conn: &mut PgConnection,
) -> Result<Option<Developer>, DatabaseError> {
    sqlx::query_as!(
        Developer,
        "SELECT
            id,
            username,
            display_name,
            verified,
            admin,
            github_user_id as github_id
        FROM developers
        WHERE github_user_id = $1",
        github_id
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

/// Returns None if the GitHub id or the username is already taken.
async fn try_insert_github(
    github_id: i64,
    username: &str,
    conn: &mut PgConnection,
) -> Result<Option<Developer>, DatabaseError> {
    sqlx::query_as!(
        Developer,
        "INSERT INTO developers(username, display_name, github_user_id)
        VALUES ($1, $1, $2)
        ON CONFLICT DO NOTHING
        RETURNING
            id,
            username,
            display_name,
            verified,
            admin,
            github_user_id as github_id",
        username,
        github_id
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = %id))]
pub async fn get_one(id: i32, conn: &mut PgConnection) -> Result<Option<Developer>, DatabaseError> {
    sqlx::query_as!(
        Developer,
        "SELECT
            id,
            username,
            display_name,
            verified,
            admin,
            github_user_id as github_id
        FROM developers
        WHERE id = $1",
        id
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_ids = ?ids))]
pub async fn get_many_by_id(
    ids: &[i32],
    conn: &mut PgConnection,
) -> Result<Vec<Developer>, DatabaseError> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as!(
        Developer,
        "SELECT
            id,
            username,
            display_name,
            verified,
            admin,
            github_user_id as github_id
        FROM developers
        WHERE id = ANY($1)",
        ids
    )
    .fetch_all(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(username = %username))]
pub async fn get_one_by_username(
    username: &str,
    conn: &mut PgConnection,
) -> Result<Option<Developer>, DatabaseError> {
    sqlx::query_as!(
        Developer,
        "SELECT
            id,
            username,
            display_name,
            verified,
            admin,
            github_user_id as github_id
        FROM developers
        WHERE LOWER(username) = LOWER($1)",
        username
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|x| x.into())
}

/// Exact username match first, otherwise the closest username or display name.
#[tracing::instrument(skip_all, fields(query = %username))]
pub async fn search_one_by_name(
    username: &str,
    conn: &mut PgConnection,
) -> Result<Option<Developer>, DatabaseError> {
    sqlx::query_as!(
        Developer,
        "SELECT
            id,
            username,
            display_name,
            verified,
            admin,
            github_user_id as github_id
        FROM developers
        WHERE username = $1
        OR ( display_name ILIKE '%' || $1 || '%' OR username ILIKE '%' || $1 || '%' )
        ORDER BY
            CASE
                WHEN username = $1 then 1
                else 0
            END DESC
        LIMIT 1",
        username
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|x| x.into())
}

#[tracing::instrument(skip_all, fields(mod_id = %mod_id))]
pub async fn get_all_for_mod(
    mod_id: &str,
    conn: &mut PgConnection,
) -> Result<Vec<ModDeveloper>, DatabaseError> {
    sqlx::query_as!(
        ModDeveloper,
        "SELECT
            dev.id,
            dev.username,
            dev.display_name,
            md.is_owner
        FROM developers dev
        INNER JOIN mods_developers md ON dev.id = md.developer_id
        WHERE md.mod_id = $1
        ORDER BY md.is_owner DESC, dev.id ASC",
        mod_id
    )
    .fetch_all(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(mod_ids = ?mod_ids))]
pub async fn get_all_for_mods(
    mod_ids: &[String],
    conn: &mut PgConnection,
) -> Result<HashMap<String, Vec<ModDeveloper>>, DatabaseError> {
    if mod_ids.is_empty() {
        return Ok(HashMap::new());
    }
    #[derive(sqlx::FromRow)]
    struct QueryResult {
        pub mod_id: String,
        pub id: i32,
        pub username: String,
        pub display_name: String,
        pub is_owner: bool,
    }

    let result = sqlx::query_as!(
        QueryResult,
        "SELECT
            dev.id,
            dev.username,
            dev.display_name,
            md.is_owner,
            md.mod_id
        FROM developers dev
        INNER JOIN mods_developers md ON dev.id = md.developer_id
        WHERE md.mod_id = ANY($1)",
        mod_ids
    )
    .fetch_all(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    let mut ret: HashMap<String, Vec<ModDeveloper>> = HashMap::new();

    for result_item in result {
        ret.entry(result_item.mod_id)
            .or_default()
            .push(ModDeveloper {
                id: result_item.id,
                username: result_item.username,
                display_name: result_item.display_name,
                is_owner: result_item.is_owner,
            });
    }

    Ok(ret)
}

#[tracing::instrument(skip_all, fields(developer_id = %dev_id, mod_id = %mod_id))]
pub async fn has_access_to_mod(
    dev_id: i32,
    mod_id: &str,
    conn: &mut PgConnection,
) -> Result<bool, DatabaseError> {
    sqlx::query!(
        "SELECT developer_id FROM mods_developers
        WHERE developer_id = $1
        AND mod_id = $2",
        dev_id,
        mod_id
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map(|x| x.is_some())
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = %dev_id))]
pub async fn has_active_mod(dev_id: i32, conn: &mut PgConnection) -> Result<bool, DatabaseError> {
    sqlx::query!(
        "SELECT mods.id FROM mods
        INNER JOIN mod_versions ON mods.id = mod_versions.mod_id
        INNER JOIN mod_version_statuses ON mod_version_statuses.id = mod_versions.status_id
        INNER JOIN mods_developers ON mods.id = mods_developers.mod_id
        WHERE mods_developers.developer_id = $1
        AND mod_version_statuses.status = 'accepted'
        LIMIT 1",
        dev_id
    )
    .fetch_optional(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
    .map(|result| result.is_some())
}

#[tracing::instrument(skip_all, fields(developer_id = %dev_id, mod_id = %mod_id))]
pub async fn owns_mod(
    dev_id: i32,
    mod_id: &str,
    conn: &mut PgConnection,
) -> Result<bool, DatabaseError> {
    Ok(sqlx::query!(
        "SELECT developer_id FROM mods_developers
        WHERE developer_id = $1
        AND mod_id = $2
        AND is_owner = true",
        dev_id,
        mod_id
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?
    .is_some())
}

#[tracing::instrument(skip_all, fields(mod_id = %mod_id))]
pub async fn get_owner_for_mod(
    mod_id: &str,
    conn: &mut PgConnection,
) -> Result<Option<Developer>, DatabaseError> {
    sqlx::query_as!(
        Developer,
        "SELECT
            dev.id,
            dev.username,
            dev.display_name,
            dev.verified,
            dev.admin,
            github_user_id as github_id
        FROM developers dev
        INNER JOIN mods_developers md ON md.developer_id = dev.id
        WHERE md.mod_id = $1
        AND md.is_owner = true",
        mod_id
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = %dev_id))]
pub async fn update_status(
    dev_id: i32,
    verified: bool,
    admin: bool,
    conn: &mut PgConnection,
) -> Result<Developer, DatabaseError> {
    sqlx::query_as!(
        Developer,
        "UPDATE developers
        SET admin = $1,
        verified = $2
        WHERE id = $3
        RETURNING
            id,
            username,
            display_name,
            verified,
            admin,
            github_user_id as github_id",
        admin,
        verified,
        dev_id
    )
    .fetch_one(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = %dev_id))]
pub async fn update_profile(
    dev_id: i32,
    display_name: &str,
    conn: &mut PgConnection,
) -> Result<Developer, DatabaseError> {
    sqlx::query_as!(
        Developer,
        "UPDATE developers
        SET display_name = $1
        WHERE id = $2
        RETURNING
            id,
            username,
            display_name,
            verified,
            admin,
            github_user_id as github_id",
        display_name,
        dev_id
    )
    .fetch_one(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all)]
pub async fn find_by_refresh_token(
    uuid: Uuid,
    conn: &mut PgConnection,
) -> Result<Option<Developer>, DatabaseError> {
    let hash = sha256::digest(uuid.to_string());
    sqlx::query_as!(
        Developer,
        "SELECT
            d.id,
            d.username,
            d.display_name,
            d.admin,
            d.verified,
            d.github_user_id as github_id
        FROM developers d
        INNER JOIN refresh_tokens rt ON d.id = rt.developer_id
        WHERE rt.token = $1
        AND rt.expires_at > NOW()",
        hash
    )
    .fetch_optional(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all)]
pub async fn find_by_token(
    token: &Uuid,
    conn: &mut PgConnection,
) -> Result<Option<Developer>, DatabaseError> {
    let hash = sha256::digest(token.to_string());
    sqlx::query_as!(
        Developer,
        "SELECT
            d.id,
            d.username,
            d.display_name,
            d.verified,
            d.admin,
            d.github_user_id as github_id
        FROM developers d
        INNER JOIN auth_tokens a ON d.id = a.developer_id
        WHERE a.token = $1
        AND (
            expires_at IS NULL
            OR expires_at > NOW()
        )",
        hash
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(developer_id = %id))]
pub async fn has_accepted_mod(id: i32, conn: &mut PgConnection) -> Result<bool, DatabaseError> {
    sqlx::query!(
        "SELECT mod_versions.id
        FROM mod_versions
        INNER JOIN mods ON mods.id = mod_versions.mod_id
        INNER JOIN mods_developers ON mods.id = mods_developers.mod_id
        INNER JOIN mod_version_statuses ON mod_version_statuses.id = mod_versions.status_id
        WHERE mod_version_statuses.status = 'accepted'
        AND mods_developers.developer_id = $1",
        id
    )
    .fetch_optional(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map(|x| x.is_some())
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(email = %email))]
pub async fn find_by_email(
    email: &str,
    conn: &mut PgConnection,
) -> Result<Option<Developer>, DatabaseError> {
    sqlx::query_as!(
        Developer,
        "SELECT
            d.id,
            d.username,
            d.display_name,
            d.verified,
            d.admin,
            d.github_user_id as github_id
        FROM developers d
        INNER JOIN developer_login_info login ON login.developer_id = d.id
        WHERE LOWER(login.email) = LOWER($1)",
        email
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

pub async fn create_ban(
    dev_id: i32,
    admin_id: i32,
    reason: Option<&str>,
    revoked_at: Option<DateTime<Utc>>,
    conn: &mut PgConnection,
) -> Result<DeveloperBan, DatabaseError> {
    sqlx::query_as!(
        DeveloperBan,
        "INSERT INTO bans (developer_id, reason, admin_id, revoked_at)
            VALUES ($1, $2, $3, $4)
        RETURNING
            id, developer_id, reason, admin_id, created_at, revoked_at",
        dev_id,
        reason,
        admin_id,
        revoked_at
    )
    .fetch_one(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

pub async fn check_ban(
    dev_id: i32,
    conn: &mut PgConnection,
) -> Result<Option<DeveloperBan>, DatabaseError> {
    sqlx::query_as!(
        DeveloperBan,
        "SELECT
            developer_id, reason, admin_id, created_at,
            id, revoked_at
        FROM bans
        WHERE developer_id=$1
        AND (revoked_at > NOW()
        OR revoked_at IS NULL)
        ORDER BY revoked_at DESC NULLS FIRST, id DESC
        LIMIT 1",
        dev_id
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(id = %id))]
pub async fn find_login_data_for_developer(
    id: i32,
    conn: &mut PgConnection,
) -> Result<Option<DeveloperEmailLogin>, DatabaseError> {
    sqlx::query_as!(
        DeveloperEmailLogin,
        "SELECT
            d.id,
            login.email,
            login.password as password_hash
        FROM developers d
        INNER JOIN developer_login_info login ON d.id = login.developer_id
        WHERE d.id = $1",
        id
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(email = %email))]
pub async fn find_login_data_by_email(
    email: &str,
    conn: &mut PgConnection,
) -> Result<Option<DeveloperEmailLogin>, DatabaseError> {
    sqlx::query_as!(
        DeveloperEmailLogin,
        "SELECT
            d.id,
            login.email,
            login.password as password_hash
        FROM developers d
        INNER JOIN developer_login_info login ON d.id = login.developer_id
        WHERE LOWER(email) = LOWER($1)",
        email
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

pub async fn get_bans(
    dev_id: i32,
    conn: &mut PgConnection,
) -> Result<Vec<DeveloperBan>, DatabaseError> {
    sqlx::query_as!(DeveloperBan,
        "SELECT developer_id, reason, admin_id, created_at, id, revoked_at FROM bans WHERE developer_id=$1 ORDER BY revoked_at DESC NULLS FIRST, id DESC", dev_id
    )
    .fetch_all(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(username = %username))]
pub async fn insert(username: &str, conn: &mut PgConnection) -> Result<Developer, DatabaseError> {
    sqlx::query_as!(
        Developer,
        "INSERT INTO developers(username, display_name)
        VALUES ($1, $1)
        RETURNING
            id,
            username,
            display_name,
            verified,
            admin,
            github_user_id as github_id",
        username
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| match e.unique_violation_constraint() {
        Some(USERNAME_IDX) => DatabaseError::Conflict("This username is already taken".into()),
        _ => {
            tracing::error!("{:?}", e);
            e.into()
        }
    })
}

#[tracing::instrument(skip_all, fields(developer_id = %id))]
pub async fn finalize_email_setup(
    id: i32,
    email: &ApprovedEmailAddress,
    password: &str,
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    let verified_at = Utc::now();
    let email_str = email.email().to_string().to_lowercase();

    sqlx::query!(
        "INSERT INTO developer_login_info
        (developer_id, email, email_verified_at, password)
        VALUES ($1, $2, $3, $4)",
        id,
        &email_str,
        verified_at,
        password
    )
    .execute(&mut *conn)
    .await
    .map_err(|e| match e.unique_violation_constraint() {
        Some(LOGIN_INFO_PKEY) => {
            DatabaseError::Conflict("This account already has email login configured".into())
        }
        Some(LOGIN_INFO_EMAIL_IDX) => {
            DatabaseError::Conflict("This email address is already taken".into())
        }
        _ => {
            tracing::error!("{:?}", e);
            e.into()
        }
    })?;

    sqlx::query!(
        "DELETE FROM email_setup_requests WHERE developer_id = $1",
        id
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}

#[tracing::instrument(skip_all, fields(developer_id = %id, github_id = %github_id))]
pub async fn link_github(
    id: i32,
    github_id: i64,
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    let result = sqlx::query!(
        "UPDATE developers SET github_user_id = $2
        WHERE id = $1 AND github_user_id IS NULL",
        id,
        github_id
    )
    .execute(&mut *conn)
    .await
    .map_err(|e| match e.unique_violation_constraint() {
        Some(GITHUB_ID_IDX) => DatabaseError::Conflict(
            "This GitHub account is already linked to another developer".into(),
        ),
        _ => {
            tracing::error!("{:?}", e);
            e.into()
        }
    })?;

    if result.rows_affected() == 0 {
        return Err(DatabaseError::Conflict(
            "You already have a GitHub account linked".into(),
        ));
    }

    Ok(())
}

#[tracing::instrument(skip_all, fields(developer_id = %id))]
pub async fn unlink_github(id: i32, conn: &mut PgConnection) -> Result<(), DatabaseError> {
    let result = sqlx::query!(
        "UPDATE developers SET github_user_id = NULL
        WHERE id = $1 AND github_user_id IS NOT NULL",
        id
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    if result.rows_affected() == 0 {
        return Err(DatabaseError::Conflict(
            "You don't have a GitHub account linked".into(),
        ));
    }

    Ok(())
}

#[tracing::instrument(skip_all, fields(developer_id = %id))]
pub async fn set_password(
    id: i32,
    password_hash: &str,
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    let updated = sqlx::query!(
        "UPDATE developer_login_info
        SET password = $1
        WHERE developer_id = $2",
        password_hash,
        id
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?
    .rows_affected();

    if updated == 0 {
        return Err(DatabaseError::InvalidInput(
            "Email login is not configured for this account".into(),
        ));
    }

    Ok(())
}

#[tracing::instrument(skip_all, fields(developer_id = %id))]
pub async fn revoke_sessions(id: i32, conn: &mut PgConnection) -> Result<(), DatabaseError> {
    super::auth_tokens::remove_developer_tokens(id, conn).await?;
    super::refresh_tokens::remove_developer_tokens(id, conn).await?;
    super::email_setup_requests::delete_for_developer(id, conn).await?;
    super::email_change_requests::delete(id, conn).await?;
    super::password_reset_requests::delete_for_developer(id, conn).await?;
    super::mfa_login_challenges::delete_for_developer(id, conn).await?;

    Ok(())
}

pub async fn get_email(id: i32, conn: &mut PgConnection) -> Result<Option<String>, DatabaseError> {
    sqlx::query!(
        "SELECT email FROM developer_login_info
        WHERE developer_id = $1",
        id
    )
    .fetch_optional(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map(|r| r.map(|r| r.email))
    .map_err(|e| e.into())
}

/// Assumes developer_login_info exists for given ID.
/// Also adds a history entry.
#[tracing::instrument(skip_all, fields(developer_id = %id))]
pub async fn change_email(
    id: i32,
    old_email: &str,
    email: &ApprovedEmailAddress,
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    let now = Utc::now();
    let email_str = email.email().to_string().to_lowercase();

    sqlx::query!(
        "UPDATE developer_login_info
        SET email = $1
        WHERE developer_id = $2",
        email_str,
        id
    )
    .execute(&mut *conn)
    .await
    .map_err(|e| match e.unique_violation_constraint() {
        Some(LOGIN_INFO_EMAIL_IDX) => {
            DatabaseError::Conflict("This email address is already taken".into())
        }
        _ => {
            tracing::error!("{:?}", e);
            e.into()
        }
    })?;

    sqlx::query!(
        "DELETE FROM email_change_requests WHERE developer_id = $1",
        id
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    sqlx::query!(
        "INSERT INTO email_change_history
        (developer_id, old_email, new_email, changed_at)
        VALUES ($1, $2, $3, $4)",
        id,
        old_email,
        email_str,
        now
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}

pub async fn update_ban(
    ban_id: i32,
    revoked_at: Option<DateTime<Utc>>,
    reason: Option<&str>,
    developer_id: i32,
    conn: &mut PgConnection,
) -> Result<DeveloperBan, DatabaseError> {
    sqlx::query_as!(
        DeveloperBan,
        "UPDATE bans
            SET revoked_at=$2, reason=$3, admin_id=$4 WHERE id=$1
        RETURNING
            id, developer_id, reason, admin_id, created_at, revoked_at",
        ban_id,
        revoked_at,
        reason,
        developer_id
    )
    .fetch_one(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}

pub async fn delete_ban(dev_id: i32, conn: &mut PgConnection) -> Result<(), DatabaseError> {
    if let Some(current_ban) = check_ban(dev_id, conn).await? {
        sqlx::query!(
            "UPDATE bans SET revoked_at=NOW() WHERE id=$1",
            current_ban.id
        )
        .execute(conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?;
    }

    Ok(())
}
