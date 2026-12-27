use std::str::FromStr;

use actix_web::{HttpResponse, Responder, get, post, put, web};
use ipnetwork::IpNetwork;
use serde::Deserialize;
use sqlx::Acquire;
use utoipa::{IntoParams, ToSchema};
use validator::Validate;

use crate::config::AppData;
use crate::database::repository::{
    dependencies, developers, incompatibilities, mod_downloads, mod_gd_versions, mod_links,
    mod_tags, mod_version_provenance, mod_version_submissions, mod_versions, mods,
};
use crate::events::mod_created::{
    NewModAcceptedEvent, NewModVersionAcceptedEvent, NewModVersionVerification,
    NewUnverifiedModVersionCreated,
};
use crate::http::error::ApiError;
use crate::http::extractors::ip::ClientIp;
use crate::http::extractors::principal::Principal;
use crate::mod_zip::{self, download_mod};
use crate::s3_worker::S3WorkerTask;
use crate::types::models;
use crate::types::models::mod_version_submission::ModVersionSubmissionLock;
use crate::webhook::discord::DiscordWebhook;
use crate::{
    http::{extractors::auth::Auth, response::ApiResponse},
    types::{
        mod_json::{ModJson, split_version_and_compare},
        models::{
            mod_gd_version::{GDVersionEnum, VerPlatform},
            mod_version::{self, ModVersion},
            mod_version_status::ModVersionStatusEnum,
        },
    },
};

#[derive(Deserialize, IntoParams)]
struct IndexPath {
    id: String,
}

#[derive(Deserialize, IntoParams)]
pub struct GetOnePath {
    id: String,
    version: String,
}

#[derive(Deserialize, ToSchema, Validate)]
pub struct CreateQueryParams {
    #[validate(length(max = 1024))]
    download_link: String,
}

#[derive(Deserialize, ToSchema)]
struct UpdatePayload {
    status: ModVersionStatusEnum,
    info: Option<String>,
}

#[derive(Deserialize, IntoParams)]
struct UpdateVersionPath {
    id: String,
    version: String,
}

#[derive(Deserialize, IntoParams)]
struct GetOneQuery {
    platforms: Option<String>,
    gd: Option<String>,
    major: Option<u32>,
}

#[derive(Deserialize, IntoParams)]
struct IndexQuery {
    page: Option<i64>,
    per_page: Option<i64>,
    #[serde(default)]
    gd: Option<GDVersionEnum>,
    platforms: Option<String>,
    status: Option<ModVersionStatusEnum>,
    compare: Option<String>,
}

pub fn router_config(cfg: &mut web::ServiceConfig) {
    cfg.service(get_version_index)
        .service(get_one)
        .service(download_version)
        .service(create_version)
        .service(update_version);
}

/// List all versions for a mod
#[utoipa::path(
    tag = "mod_versions",
    params(IndexPath, IndexQuery),
    responses(
        (status = 200, description = "List of mod versions", body = inline(ApiResponse<Vec<ModVersion>>)),
        (status = 404, description = "Mod not found")
    )
)]
#[get("/mods/{id}/versions")]
#[tracing::instrument(skip_all, fields(mod_id = %path.id))]
pub async fn get_version_index(
    path: web::Path<IndexPath>,
    data: web::Data<AppData>,
    query: web::Query<IndexQuery>,
    auth: Auth,
) -> Result<impl Responder, ApiError> {
    let platforms = VerPlatform::parse_query_string(&query.platforms.clone().unwrap_or_default())?;
    let compare = query.compare.as_ref().map(|c| split_version_and_compare(c));

    if compare.is_some() && compare.as_ref().unwrap().is_err() {
        return Err(ApiError::BadRequest(format!(
            "Bad compare string {}",
            query.compare.as_ref().unwrap()
        )));
    }

    let compare = compare.map(|x| x.unwrap());

    let mut pool = data.db().acquire().await?;

    let has_extended_permissions = match auth.developer() {
        Ok(dev) => dev.admin || developers::has_access_to_mod(dev.id, &path.id, &mut pool).await?,
        _ => false,
    };

    let mut result = ModVersion::get_index(
        mod_version::IndexQuery {
            mod_id: path.id.clone(),
            page: query.page.unwrap_or(1),
            per_page: query.per_page.unwrap_or(10).min(50),
            compare,
            gd: query.gd,
            platforms,
            status: query.status.unwrap_or(ModVersionStatusEnum::Accepted),
        },
        &mut pool,
    )
    .await?;
    for i in &mut result.data {
        i.modify_metadata(data.app_url(), has_extended_permissions);
    }

    Ok(web::Json(ApiResponse {
        payload: result,
        error: "".to_string(),
    }))
}

/// Get a specific version of a mod
#[utoipa::path(
    tag = "mod_versions",
    params(GetOnePath, GetOneQuery),
    responses(
        (status = 200, description = "Mod version details", body = inline(ApiResponse<ModVersion>)),
        (status = 404, description = "Mod or version not found")
    )
)]
#[get("/mods/{id}/versions/{version}")]
#[tracing::instrument(skip_all, fields(mod_id = %path.id, version = %path.version))]
pub async fn get_one(
    path: web::Path<GetOnePath>,
    data: web::Data<AppData>,
    query: web::Query<GetOneQuery>,
    auth: Auth,
) -> Result<impl Responder, ApiError> {
    let mut pool = data.db().acquire().await?;

    let has_extended_permissions = match auth.developer() {
        Ok(dev) => dev.admin || developers::has_access_to_mod(dev.id, &path.id, &mut pool).await?,
        _ => false,
    };

    let gd: Option<GDVersionEnum> = match query.gd {
        Some(ref gd) => Some(
            GDVersionEnum::from_str(gd).or(Err(ApiError::BadRequest("Invalid gd".to_string())))?,
        ),
        None => None,
    };

    let mut version = {
        if path.version == "latest" {
            let platform_string = query.platforms.clone().unwrap_or_default();
            let platforms = VerPlatform::parse_query_string(&platform_string)?;

            ModVersion::get_latest_for_mod(&path.id, gd, platforms, query.major, &mut pool).await?
        } else {
            ModVersion::get_one(&path.id, &path.version, true, false, gd, &mut pool).await?
        }
    }
    .ok_or(ApiError::NotFound(
        "Couldn't find valid mod version for given filters".into(),
    ))?;

    version.modify_metadata(data.app_url(), has_extended_permissions);
    Ok(web::Json(ApiResponse {
        error: "".to_string(),
        payload: version,
    }))
}

#[derive(Deserialize, IntoParams)]
struct DownloadQuery {
    gd: Option<GDVersionEnum>,
    // platform1,platform2,...
    platforms: Option<String>,
    major: Option<u32>,
}

/// Download a specific version of a mod (redirects to download URL)
#[utoipa::path(
    tag = "mod_versions",
    params(GetOnePath, DownloadQuery),
    responses(
        (status = 302, description = "Redirect to download URL"),
        (status = 404, description = "Mod or version not found")
    )
)]
#[get("/mods/{id}/versions/{version}/download")]
#[tracing::instrument(skip_all, fields(mod_id = %path.id, version = %path.version))]
pub async fn download_version(
    path: web::Path<GetOnePath>,
    data: web::Data<AppData>,
    query: web::Query<DownloadQuery>,
    ClientIp(client_ip): ClientIp,
) -> Result<impl Responder, ApiError> {
    let mut pool = data.db().acquire().await?;
    let mod_version = {
        if path.version == "latest" {
            let platform_str = query.platforms.clone().unwrap_or_default();
            let platforms = VerPlatform::parse_query_string(&platform_str)?;
            ModVersion::get_latest_for_mod(&path.id, query.gd, platforms, query.major, &mut pool)
                .await?
        } else {
            ModVersion::get_one(&path.id, &path.version, false, false, query.gd, &mut pool).await?
        }
    }
    .ok_or(ApiError::NotFound(
        "Couldn't find valid mod version for given filters".into(),
    ))?;

    // use managed link if it's set AND mod storage is enabled right now, otherwise fall back
    let url = mod_version
        .managed_download_link
        .as_deref()
        .take_if(|_| data.cdn_storage().is_some())
        .unwrap_or(&mod_version.download_link);

    if data.disable_downloads() || mod_version.status != ModVersionStatusEnum::Accepted {
        // whatever
        return Ok(HttpResponse::Found()
            .append_header(("Location", url))
            .finish());
    }

    let net = IpNetwork::from(client_ip);

    let mut tx = pool.begin().await?;

    let downloaded_mod_previously =
        mod_downloads::has_downloaded_mod(net, &mod_version.mod_id, &mut tx).await?;
    let inserted = mod_downloads::create(net, mod_version.id, &mut tx).await?;

    if inserted {
        mod_versions::increment_downloads(mod_version.id, &mut tx).await?;

        if !downloaded_mod_previously {
            mods::increment_downloads(&mod_version.mod_id, &mut tx).await?;
        }
    }

    tx.commit().await?;

    Ok(HttpResponse::Found()
        .append_header(("Location", url))
        .finish())
}

/// Create a new version for a mod
#[utoipa::path(
    tag = "mod_versions",
    params(
        ("id" = String, Path, description = "Mod ID")
    ),
    request_body = CreateQueryParams,
    responses(
        (status = 201, description = "Version created", body = inline(ApiResponse<ModVersion>)),
        (status = 400, description = "Bad request"),
        (status = 401, description = "Unauthorized: requires a developer access token or a `geode_pub` publishing token"),
        (status = 403, description = "Forbidden: no access to the mod, or the publishing token belongs to a different mod"),
        (status = 409, description = "Version already exists or locking it failed")
    ),
    security(
        ("bearer_token" = [])
    )
)]
#[post("/mods/{id}/versions")]
#[tracing::instrument(skip_all, fields(mod_id = %path))]
pub async fn create_version(
    path: web::Path<String>,
    data: web::Data<AppData>,
    payload: web::Json<CreateQueryParams>,
    principal: Principal,
) -> Result<impl Responder, ApiError> {
    payload.validate()?;

    let mut the_mod = {
        let mut pool = data.db().acquire().await?;

        let id = path.into_inner();

        let the_mod = mods::get_one(&id, false, &mut pool)
            .await?
            .ok_or(ApiError::NotFound(format!("Mod {id} not found")))?;

        principal.authorize_mod(&the_mod.id, &mut pool).await?;
        the_mod
    };

    // remove invalid characters from link - they break the location header on download
    let download_link: String = payload
        .download_link
        .chars()
        .filter(|c| c.is_ascii() && *c != '\0')
        .collect();

    let bytes = download_mod(
        data.check_dns_http_client(),
        &download_link,
        data.max_download_mb(),
    )
    .await?;

    let mut pool = data.db().acquire().await?;

    let versions = mod_versions::get_for_mod(
        &the_mod.id,
        Some(&[
            ModVersionStatusEnum::Accepted,
            ModVersionStatusEnum::Pending,
            ModVersionStatusEnum::Unlisted,
            ModVersionStatusEnum::Rejected,
        ]),
        &mut pool,
    )
    .await?;

    let accepted_versions = versions
        .iter()
        .filter(|i| {
            i.status == ModVersionStatusEnum::Accepted || i.status == ModVersionStatusEnum::Unlisted
        })
        .count();

    let make_accepted = match accepted_versions {
        0 => false,
        _ => principal.as_dev().verified,
    };

    let json = ModJson::from_zip(&bytes, &download_link, make_accepted)
        .inspect_err(|e| tracing::error!("Failed to parse mod.json: {e}"))?;
    if json.id != the_mod.id {
        return Err(ApiError::BadRequest(format!(
            "Request id {} does not match mod.json id {}",
            the_mod.id, json.id
        )));
    }

    json.validate()?;

    if versions.iter().any(|v| v.version == json.version) {
        return Err(ApiError::BadRequest(format!(
            "Version {} already exists",
            json.version
        )));
    }

    let mut tx = pool.begin().await?;

    let mut version: ModVersion = if versions.is_empty() {
        mod_versions::create_from_json(&json, make_accepted, &mut tx).await?
    } else {
        let latest = versions.first().unwrap();
        let latest_version = semver::Version::parse(&latest.version)
            .inspect_err(|e| tracing::error!("Failed to parse locally stored version: {}", e))
            .or(Err(ApiError::InternalError(format!(
                "Failed to parse semver for existing mod version: {}",
                latest.version
            ))))?;
        let new_version = semver::Version::parse(json.version.trim_start_matches('v')).or(Err(
            ApiError::BadRequest(format!("Invalid mod.json version: {}", json.version)),
        ))?;

        if new_version == latest_version {
            return Err(ApiError::BadRequest(format!(
                "mod.json has the same version as the latest version: {}",
                new_version
            )));
        }

        if new_version < latest_version {
            return Err(ApiError::BadRequest(format!(
                "mod.json version {} is less than latest mod version {}",
                json.version, latest_version
            )));
        }

        if latest.status == ModVersionStatusEnum::Pending {
            let locked = mod_versions::lock_for_update(latest.id, &mut tx).await?;
            if locked.is_none_or(|x| x.status != latest.status || x.hash != latest.hash) {
                return Err(ApiError::Conflict(
                    "Failed to lock mod for update, please try again".into(),
                ));
            }

            // clear everything and update the version
            dependencies::clear(latest.id, &mut tx).await?;
            incompatibilities::clear(latest.id, &mut tx).await?;
            mod_gd_versions::clear(latest.id, &mut tx).await?;
            mod_versions::update_pending_version(latest.id, &json, make_accepted, &mut tx).await?
        } else {
            mod_versions::create_from_json(&json, make_accepted, &mut tx).await?
        }
    };

    version.gd = mod_gd_versions::create(version.id, &json, &mut tx).await?;
    version.dependencies = Some(
        dependencies::create(version.id, &json, &mut tx)
            .await?
            .into_iter()
            .map(|x| x.into_response())
            .collect(),
    );
    version.incompatibilities = Some(
        incompatibilities::create(version.id, &json, &mut tx)
            .await?
            .into_iter()
            .map(|x| x.into_response())
            .collect(),
    );
    version.provenance =
        mod_version_provenance::set(version.id, principal.provenance(), &mut tx).await?;

    if make_accepted {
        if let Some(links) = json.links.clone() {
            mod_links::upsert(
                &the_mod.id,
                links.community,
                links.homepage,
                links.source,
                &mut tx,
            )
            .await?;
        }
        if let Some(tags) = &json.tags
            && !tags.is_empty()
        {
            let tags = models::tag::parse_tag_list(tags, &the_mod.id, &mut tx).await?;
            mod_tags::update_for_mod(&the_mod.id, &tags, &mut tx).await?;
        }

        the_mod = mods::update_with_json_moved(the_mod, json, &mut tx).await?;
    }

    if !make_accepted {
        if let None = mod_version_submissions::get_for_mod_version(version.id, &mut tx).await? {
            mod_version_submissions::create(version.id, &mut tx).await?;
        }
    }

    tx.commit().await?;

    if make_accepted {
        let owner = developers::get_owner_for_mod(&version.mod_id, &mut pool)
            .await?
            .ok_or(ApiError::BadRequest("Mod doesn't have an owner".into()))?;

        NewModVersionAcceptedEvent {
            id: version.mod_id.clone(),
            name: version.name.clone(),
            version: version.version.clone(),
            owner,
            verified: NewModVersionVerification::VerifiedDev,
            base_url: data.app_url().to_string(),
        }
        .to_discord_webhook()
        .send(data.http_client(), data.webhook_url());

        data.send_s3_task(S3WorkerTask::UploadMod {
            data: bytes,
            mod_id: the_mod.id,
            version: version.version.clone(),
            version_id: version.id,
        });
    } else {
        NewUnverifiedModVersionCreated {
            id: the_mod.id.clone(),
            name: version.name.clone(),
            version: version.version.clone(),
            owner: principal.as_dev().clone(),
        }
        .to_discord_webhook()
        .send(data.http_client(), data.index_admin_webhook_url());
    }

    version.modify_metadata(data.app_url(), false);

    Ok(HttpResponse::Created().json(ApiResponse {
        error: "".into(),
        payload: version,
    }))
}

/// Update a mod version status (admin only)
#[utoipa::path(
    tag = "mod_versions",
    params(UpdateVersionPath),
    request_body = UpdatePayload,
    responses(
        (status = 204, description = "Version updated successfully"),
        (status = 400, description = "Bad request"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden - Admin only"),
        (status = 404, description = "Mod or version not found"),
        (status = 409, description = "Mod has been updated during the hash check")
    ),
    security(
        ("bearer_token" = [])
    )
)]
#[put("/mods/{id}/versions/{version}")]
#[tracing::instrument(skip_all, fields(mod_id = %path.id, version = %path.version))]
pub async fn update_version(
    path: web::Path<UpdateVersionPath>,
    data: web::Data<AppData>,
    payload: web::Json<UpdatePayload>,
    auth: Auth,
) -> Result<impl Responder, ApiError> {
    let dev = auth.developer()?;
    auth.check_admin()?;

    // mod could be getting downloaded below, so keep this scoped to not
    // hog up a db connection
    let (the_mod, version) = {
        let mut pool = data.db().acquire().await?;
        let the_mod = mods::get_one(&path.id, false, &mut pool)
            .await?
            .ok_or(ApiError::NotFound(format!("Mod {} not found", path.id)))?;

        let version = mod_versions::get_by_version_str(&the_mod.id, &path.version, &mut pool)
            .await?
            .ok_or(ApiError::NotFound(format!(
                "Version {} not found",
                path.version
            )))?;

        if version.status == payload.status {
            return Ok(HttpResponse::NoContent());
        }

        if !version.status.can_transition_to(payload.status) {
            return Err(ApiError::BadRequest(format!(
                "Cannot change version status from {} to {}",
                version.status, payload.status
            )));
        }

        (the_mod, version)
    };

    let mod_id = the_mod.id.clone();

    let is_accepting_mod = matches!(
        version.status,
        ModVersionStatusEnum::Pending | ModVersionStatusEnum::Rejected
    ) && payload.status == ModVersionStatusEnum::Accepted;

    let bytes = if is_accepting_mod {
        Some(
            mod_zip::download_mod_hash_comp(
                data.check_dns_http_client(),
                &version.download_link,
                &version.hash,
                data.max_download_mb(),
            )
            .await?,
        )
    } else {
        None
    };

    let mut s3_task: Option<S3WorkerTask> = None;
    let mut pool = data.db().acquire().await?;
    let mut tx = pool.begin().await?;

    let locked = mod_versions::lock_for_update(version.id, &mut tx)
        .await?
        .ok_or(ApiError::NotFound(format!(
            "Version {} not found",
            path.version
        )))?;

    if locked.hash != version.hash || locked.status != version.status {
        return Err(ApiError::Conflict(
            "Mod was updated during hash check. Please re-check the mod and try again.".into(),
        ));
    }

    let approved_count = ModVersion::get_accepted_count(version.mod_id.as_str(), &mut tx).await?;

    if let Some(bytes) = bytes {
        if approved_count == 0 {
            // Used to push new mods to the top of the "Recently created" list
            mods::touch_created_at(&the_mod.id, &mut tx).await?;
        }

        if !mod_versions::has_newer_accepted(&mod_id, version.id, &mut tx).await? {
            let json = ModJson::from_zip(&bytes, &version.download_link, true)?;
            json.validate()?;

            // Update links with data from mod.json
            if let Some(links) = json.links.clone() {
                mod_links::upsert(
                    &mod_id,
                    links.community,
                    links.homepage,
                    links.source,
                    &mut tx,
                )
                .await?;
            } else {
                mod_links::upsert(&mod_id, None, None, None, &mut tx).await?;
            }

            // Update tags with data from mod.json
            let tags = if let Some(tags) = &json.tags {
                models::tag::parse_tag_list(tags, &the_mod.id, &mut tx).await?
            } else {
                vec![]
            };

            mod_tags::update_for_mod(&the_mod.id, &tags, &mut tx).await?;

            mods::update_with_json_moved(the_mod, json, &mut tx).await?;
        }

        // Just send the file to s3, it gets cleaned up later anyway
        s3_task = Some(S3WorkerTask::UploadMod {
            data: bytes,
            mod_id,
            version: version.version.clone(),
            version_id: version.id,
        });

        // Let's also maybe lock the thread if it exists!
        let thread = mod_version_submissions::get_for_mod_version(version.id, &mut tx).await?;
        if let Some(thread) = thread
            && thread.lock != ModVersionSubmissionLock::Locked
        {
            mod_version_submissions::set_locked(
                thread.mod_version_id,
                ModVersionSubmissionLock::Locked,
                None,
                &mut tx,
            )
            .await?;
        }
    }

    let version = mod_versions::update_version_status(
        version,
        payload.status,
        payload.info.as_deref(),
        &dev,
        &mut tx,
    )
    .await?;

    tx.commit().await?;

    if let Some(task) = s3_task {
        data.send_s3_task(task);
    }

    if payload.status == ModVersionStatusEnum::Accepted {
        let is_update = approved_count > 0;

        let owner = developers::get_owner_for_mod(&version.mod_id, &mut pool)
            .await?
            .ok_or(ApiError::InternalError(
                "Couldn't find owner for mod".into(),
            ))?;

        if !is_update {
            NewModAcceptedEvent {
                id: version.mod_id,
                name: version.name.clone(),
                version: version.version.clone(),
                owner,
                verified_by: dev,
                base_url: data.app_url().to_string(),
            }
            .to_discord_webhook()
            .send(data.http_client(), data.webhook_url());
        } else {
            NewModVersionAcceptedEvent {
                id: version.mod_id,
                name: version.name.clone(),
                version: version.version.clone(),
                owner,
                verified: NewModVersionVerification::Admin(dev),
                base_url: data.app_url().to_string(),
            }
            .to_discord_webhook()
            .send(data.http_client(), data.webhook_url());
        }
    }

    Ok(HttpResponse::NoContent())
}
