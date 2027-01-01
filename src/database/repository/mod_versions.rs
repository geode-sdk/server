use super::mod_version_statuses;
use crate::database::DatabaseError;
use crate::types::{
    mod_json::ModJson,
    models::{
        developer::Developer, mod_gd_version::ModGDVersion, mod_version::ModVersion,
        mod_version_status::ModVersionStatusEnum,
    },
};
use chrono::{DateTime, Utc};
use semver::Version;
use sqlx::{PgConnection, Postgres, Transaction};

#[derive(sqlx::FromRow)]
struct ModVersionRow {
    id: i32,
    name: String,
    description: Option<String>,
    version: String,
    download_link: String,
    managed_download_link: Option<String>,
    download_count: i32,
    hash: String,
    geode: String,
    early_load: bool,
    requires_patching: bool,
    windows_platform: String,
    api: bool,
    mod_id: String,
    status: ModVersionStatusEnum,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    #[sqlx(default)]
    info: Option<String>,
}

impl ModVersionRow {
    pub fn into_mod_version(self) -> ModVersion {
        ModVersion {
            id: self.id,
            name: self.name,
            description: self.description,
            version: self.version,
            download_link: self.download_link,
            managed_download_link: self.managed_download_link,
            hash: self.hash,
            geode: self.geode,
            early_load: self.early_load,
            requires_patching: self.requires_patching,
            windows_platform: self.windows_platform,
            download_count: self.download_count.into(),
            api: self.api,
            mod_id: self.mod_id,
            status: self.status,
            gd: Default::default(),
            developers: None,
            tags: None,
            dependencies: None,
            incompatibilities: None,
            info: self.info,
            direct_download_link: None,
            created_at: self.created_at,
            updated_at: self.updated_at,
            provenance: None,
        }
    }
}

pub struct LockedModVersionRow {
    pub status: ModVersionStatusEnum,
    pub hash: String,
}

#[tracing::instrument(skip_all, fields(mod_id = %mod_id, version = %version))]
pub async fn get_by_version_str(
    mod_id: &str,
    version: &str,
    conn: &mut PgConnection,
) -> Result<Option<ModVersion>, DatabaseError> {
    sqlx::query_as!(
        ModVersionRow,
        r#"SELECT
            mv.id, mv.name, mv.description, mv.version,
            mv.download_link, mv.managed_download_link, mv.download_count, mv.hash,
            format_semver(mv.geode_major, mv.geode_minor, mv.geode_patch, mv.geode_meta) as "geode!: _",
            mv.early_load, mv.requires_patching, mv.windows_platform, mv.api, mv.mod_id,
            mv.created_at, mv.updated_at,
            mvs.status as "status: _", mvs.info
        FROM mod_versions mv
        INNER JOIN mod_version_statuses mvs ON mvs.mod_version_id = mv.id
        WHERE mv.mod_id = $1
        AND mv.version = $2"#,
        mod_id,
        version
    )
    .fetch_optional(conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
    .map(|opt| opt.map(|x| x.into_mod_version()))
}

#[tracing::instrument(skip_all, fields(mod_id = %mod_id, statuses = ?statuses))]
pub async fn get_for_mod(
    mod_id: &str,
    statuses: Option<&[ModVersionStatusEnum]>,
    conn: &mut PgConnection,
) -> Result<Vec<ModVersion>, DatabaseError> {
    let records = sqlx::query_as!(
        ModVersionRow,
        r#"SELECT
            mv.id, mv.name, mv.description, mv.version,
            mv.download_link, mv.managed_download_link, mv.download_count, mv.hash,
            format_semver(mv.geode_major, mv.geode_minor, mv.geode_patch, mv.geode_meta) as "geode!: _",
            mv.early_load, mv.requires_patching, mv.windows_platform, mv.api, mv.mod_id,
            mv.created_at, mv.updated_at,
            mvs.status as "status: _", mvs.info
        FROM mod_versions mv
        INNER JOIN mod_version_statuses mvs ON mvs.mod_version_id = mv.id
        WHERE mv.mod_id = $1
        AND ($2::mod_version_status[] IS NULL OR mvs.status = ANY($2))
        ORDER BY mv.id DESC"#,
        mod_id,
        statuses as Option<&[ModVersionStatusEnum]>
    )
    .fetch_all(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    let version_ids: Vec<i32> = records.iter().map(|x| x.id).collect();
    let mut gd_versions = ModGDVersion::get_for_mod_versions(&version_ids, conn).await?;

    let versions: Vec<ModVersion> = records
        .into_iter()
        .map(|x| {
            let mut version = x.into_mod_version();
            version.gd = gd_versions.remove(&version.id).unwrap_or_default();
            version
        })
        .collect();

    Ok(versions)
}

pub async fn has_newer_accepted(
    id: &str,
    version_id: i32,
    conn: &mut PgConnection,
) -> Result<bool, DatabaseError> {
    sqlx::query!(
        "SELECT EXISTS (
            SELECT 1 FROM mod_versions mv
            INNER JOIN mod_version_statuses mvs ON mv.status_id = mvs.id
            WHERE mv.mod_id = $1 AND mvs.status = 'accepted' AND mv.id > $2
        )",
        id,
        version_id
    )
    .fetch_one(&mut *conn)
    .await
    .map(|row| row.exists.unwrap_or_default())
    .map_err(|e| e.into())
}

#[tracing::instrument(skip_all, fields(mod_version_id = %id))]
pub async fn increment_downloads(id: i32, conn: &mut PgConnection) -> Result<(), DatabaseError> {
    sqlx::query!(
        "UPDATE mod_versions
        SET download_count = download_count + 1
        WHERE id = $1",
        id
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}

#[tracing::instrument(skip_all, fields(mod_id = %json.id, version = %json.version))]
pub async fn create_from_json(
    json: &ModJson,
    make_accepted: bool,
    conn: &mut PgConnection,
) -> Result<ModVersion, DatabaseError> {
    sqlx::query!("SET CONSTRAINTS mod_versions_status_id_fkey DEFERRED")
        .execute(&mut *conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?;

    let geode = Version::parse(&json.geode).or(Err(DatabaseError::InvalidInput(
        "mod.json geode version is invalid semver".into(),
    )))?;

    let meta = if geode.pre.is_empty() {
        None
    } else {
        Some(geode.pre.to_string())
    };

    let win_plat = json.requires.as_ref()
        .and_then(|reqs| reqs.win.as_ref())
        .map(|win| {
            if win.iter().any(|item| item == "windows") {
                "windows"
            } else if win.iter().any(|item| item == "wine") {
                "wine"
            } else {
                "either"
            }
        })
        .unwrap_or("either");

    let requires_patching = json.requires_patching ||
        json.requires.as_ref()
            .and_then(|member| member.ios.as_ref())
            .map(|ios| ios.iter().any(|item| item == "patching"))
            .unwrap_or(false);

    let row = sqlx::query!(
        "INSERT INTO mod_versions
        (name, version, description, download_link,
        hash, geode_major, geode_minor, geode_patch, geode_meta,
        early_load, api, mod_id, status_id, requires_patching,
        windows_platform, created_at, updated_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, 0, $13, $14,
        NOW(), NOW())
        RETURNING
            id, name, version, description,
            download_link, hash,
            early_load, requires_patching, windows_platform, api, mod_id,
            created_at, updated_at",
        json.name,
        json.version,
        json.description,
        json.download_url,
        json.hash,
        i32::try_from(geode.major).unwrap_or_default(),
        i32::try_from(geode.minor).unwrap_or_default(),
        i32::try_from(geode.patch).unwrap_or_default(),
        meta,
        json.early_load,
        json.api.is_some(),
        json.id,
        requires_patching,
        win_plat,
    )
    .fetch_one(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    let id = row.id;

    let status = match make_accepted {
        true => ModVersionStatusEnum::Accepted,
        false => ModVersionStatusEnum::Pending,
    };

    let status_id = mod_version_statuses::create(id, status, None, conn).await?;
    sqlx::query!(
        "UPDATE mod_versions SET status_id = $1 WHERE id = $2",
        status_id,
        id
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    sqlx::query!("SET CONSTRAINTS mod_versions_status_id_fkey IMMEDIATE")
        .execute(&mut *conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(ModVersion {
        id,
        name: row.name,
        description: row.description,
        version: row.version,
        download_link: row.download_link,
        managed_download_link: None,
        hash: row.hash,
        geode: geode.to_string(),
        download_count: 0.into(),
        early_load: row.early_load,
        requires_patching: row.requires_patching,
        windows_platform: row.windows_platform,
        api: row.api,
        mod_id: row.mod_id,
        gd: Default::default(),
        status,
        dependencies: Default::default(),
        incompatibilities: Default::default(),
        developers: Default::default(),
        tags: Default::default(),
        created_at: row.created_at,
        updated_at: row.updated_at,
        info: None,
        direct_download_link: None,
        provenance: None,
    })
}

#[tracing::instrument(skip_all, fields(mod_version_id = %version_id, mod_id = %json.id, version = %json.version))]
pub async fn update_pending_version(
    version_id: i32,
    json: &ModJson,
    make_accepted: bool,
    conn: &mut PgConnection,
) -> Result<ModVersion, DatabaseError> {
    let geode = Version::parse(&json.geode).or(Err(DatabaseError::InvalidInput(
        "mod.json geode version is invalid semver".into(),
    )))?;

    let meta = if geode.pre.is_empty() {
        None
    } else {
        Some(geode.pre.to_string())
    };

    let row = sqlx::query!(
        "UPDATE mod_versions mv
            SET name = $1,
            version = $2,
            download_link = $3,
            hash = $4,
            geode_major = $5,
            geode_minor = $6,
            geode_patch = $7,
            geode_meta = $8,
            early_load = $9,
            api = $10,
            description = $11,
            updated_at = NOW()
        FROM mod_version_statuses mvs
        WHERE mv.status_id = mvs.id
        AND mvs.status = 'pending'
        AND mv.id = $12
        RETURNING mv.id,
            name,
            version,
            download_link,
            download_count,
            hash,
            early_load,
            requires_patching,
            windows_platform,
            api,
            status_id,
            description,
            mod_id,
            mv.created_at,
            mv.updated_at",
        &json.name,
        &json.version,
        &json.download_url,
        &json.hash,
        i32::try_from(geode.major).unwrap_or_default(),
        i32::try_from(geode.minor).unwrap_or_default(),
        i32::try_from(geode.patch).unwrap_or_default(),
        meta,
        &json.early_load,
        &json.api.is_some(),
        json.description.clone().unwrap_or_default(),
        version_id
    )
    .fetch_one(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    if make_accepted {
        sqlx::query!(
            "UPDATE mod_version_statuses
            SET status = 'accepted'
            WHERE id = $1",
            row.status_id
        )
        .execute(&mut *conn)
        .await
        .inspect_err(|e| tracing::error!("{:?}", e))?;
    }

    Ok(ModVersion {
        id: version_id,
        name: row.name,
        description: row.description,
        version: row.version,
        download_link: row.download_link,
        managed_download_link: None,
        hash: row.hash,
        geode: geode.to_string(),
        download_count: row.download_count.into(),
        early_load: row.early_load,
        requires_patching: row.requires_patching,
        windows_platform: row.windows_platform,
        api: row.api,
        mod_id: row.mod_id,
        gd: Default::default(),
        status: match make_accepted {
            true => ModVersionStatusEnum::Accepted,
            false => ModVersionStatusEnum::Pending,
        },
        dependencies: Default::default(),
        incompatibilities: Default::default(),
        developers: Default::default(),
        tags: Default::default(),
        created_at: row.created_at,
        updated_at: row.updated_at,
        info: None,
        direct_download_link: None,
        provenance: None,
    })
}

#[tracing::instrument(skip_all, fields(mod_version_id = %version.id, status = ?status))]
pub async fn update_version_status(
    mut version: ModVersion,
    status: ModVersionStatusEnum,
    info: Option<&str>,
    updated_by: &Developer,
    conn: &mut PgConnection,
) -> Result<ModVersion, DatabaseError> {
    if version.status == status && version.info.as_deref() == info {
        return Ok(version);
    }

    sqlx::query!(
        "UPDATE mod_version_statuses
        SET status = $1,
        admin_id = $2,
        info = $3,
        updated_at = NOW()
        WHERE mod_version_id = $4",
        status as ModVersionStatusEnum,
        updated_by.id,
        info,
        version.id
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    version.status = status;

    Ok(version)
}

#[tracing::instrument(skip_all, fields(id = %id, link = ?link))]
pub async fn update_managed_download_link(
    id: i32,
    link: Option<&str>,
    conn: &mut PgConnection,
) -> Result<(), DatabaseError> {
    sqlx::query!(
        "UPDATE mod_versions SET managed_download_link = $1 WHERE id = $2",
        link,
        id
    )
    .execute(&mut *conn)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))?;

    Ok(())
}

pub async fn lock_for_update(
    id: i32,
    tx: &mut Transaction<'_, Postgres>,
) -> Result<Option<LockedModVersionRow>, DatabaseError> {
    sqlx::query_as!(
        LockedModVersionRow,
        r#"SELECT mv.hash, mvs.status as "status: _"
        FROM mod_versions mv
        INNER JOIN mod_version_statuses mvs ON mvs.mod_version_id = mv.id
        WHERE mv.id = $1
        FOR UPDATE OF mv, mvs"#,
        id
    )
    .fetch_optional(&mut **tx)
    .await
    .inspect_err(|e| tracing::error!("{:?}", e))
    .map_err(|e| e.into())
}
