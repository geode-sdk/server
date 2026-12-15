use actix_web::{HttpResponse, Responder, delete, get, post, web};
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};
use validator::Validate;

use crate::{
    auth::oidc::providers::ForgeKind, config::AppData, database::repository::{developers, trusted_publishers}, http::{error::ApiError, extractors::auth::Auth, response::ApiResponse},
};

fn default_events() -> Vec<String> {
    [
        "push".to_owned(),
        "release".to_owned(),
        "workflow_dispatch".to_owned(),
    ]
    .into()
}

#[derive(Deserialize, ToSchema, Validate)]
pub struct CreateTrustedPublisherPayload {
    pub provider: ForgeKind,
    #[validate(length(min = 1, max = 141))] // forgejo account/org names can be 40 chars (39 on gh), repos can be 100
    pub repository: String,
    #[validate(length(min = 1, max = 1024))]
    pub workflow_path: String,
    #[validate(length(min = 1, max = 255))]
    pub environment: Option<String>,
    #[serde(default = "default_events")]
    #[validate(length(min = 1))]
    pub allowed_events: Vec<String>,
    #[validate(length(min = 1))]
    pub allowed_ref_patterns: Option<Vec<String>>,
}

#[derive(Deserialize, IntoParams)]
pub struct DeletePath {
    pub id: String,
    pub pid: i32,
}

pub fn router_config(cfg: &mut web::ServiceConfig) {
    cfg.service(get_trusted_publishers)
        .service(add_trusted_publisher)
        .service(delete_trusted_publisher);
}

/// Get all trusted publishers for a mod
#[utoipa::path(
    tag = "trusted_publishers",
    params(
        ("id" = String, Path, description = "Mod ID")
    ),
    responses(
        (status = 200, description = "List of trusted publishers for the mod", body = inline(ApiResponse<Vec<crate::types::models::trusted_publisher::TrustedPublisher>>)),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    ),
    security(
        ("bearer_token" = [])
    )
)]
#[get("/mods/{id}/publishers")]
#[tracing::instrument(skip_all, fields(mod_id = %path))]
pub async fn get_trusted_publishers(
    path: web::Path<String>,
    data: web::Data<AppData>,
    auth: Auth,
) -> Result<impl Responder, ApiError> {
    let dev = auth.developer()?;

    let mut pool = data.db().acquire().await?;

    if let Some(ban) = developers::check_ban(dev.id, &mut pool).await? {
        return Err(ApiError::Banned(ban.reason));
    }

    if !developers::has_access_to_mod(dev.id, &path, &mut pool).await? {
        return Err(ApiError::Authorization);
    }

    let publishers = trusted_publishers::get_for_mod(&path, &mut pool).await?;

    Ok(web::Json(ApiResponse {
        payload: publishers,
        error: "".to_string(),
    }))
}

/// Add a new trusted publisher for a mod
#[utoipa::path(
    tag = "trusted_publishers",
    params(
        ("id" = String, Path, description = "Mod ID")
    ),
    request_body = CreateTrustedPublisherPayload,
    responses(
        (status = 201, description = "Trusted publisher created", body = inline(ApiResponse<crate::types::models::trusted_publisher::TrustedPublisher>)),
        (status = 400, description = "Bad request"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden: only the mod owner can add trusted publishers")
    ),
    security(
        ("bearer_token" = [])
    )
)]
#[post("/mods/{id}/publishers")]
#[tracing::instrument(skip_all, fields(mod_id = %path))]
pub async fn add_trusted_publisher(
    path: web::Path<String>,
    data: web::Data<AppData>,
    payload: web::Json<CreateTrustedPublisherPayload>,
    auth: Auth,
) -> Result<impl Responder, ApiError> {
    payload.validate()?;

    let dev = auth.developer()?;

    let mut pool = data.db().acquire().await?;

    if let Some(ban) = developers::check_ban(dev.id, &mut pool).await? {
        return Err(ApiError::Banned(ban.reason));
    }

    if !developers::owns_mod(dev.id, &path, &mut pool).await? {
        return Err(ApiError::Authorization);
    }

    let provider = &data
        .oidc_verifier()
        .registry()
        .lookup_kind(payload.provider)
        .ok_or(ApiError::BadRequest("Invalid provider".to_owned()))?
        .0;

    if !provider.supports_environments() && payload.environment.is_some() {
        return Err(ApiError::BadRequest("This provider does not support environments".to_owned()));
    }

    let invalid_events = data
        .oidc_verifier()
        .invalid_events(&payload.allowed_events, payload.provider)?;

    if !invalid_events.is_empty() {
        return Err(ApiError::BadRequest(format!("Invalid allowed events: {}", invalid_events.join(", "))));
    }

    let workflow_path = data
        .oidc_verifier()
        .resolve_workflow_path(&payload.workflow_path, payload.provider)
        .ok_or(ApiError::BadRequest("Invalid workflow path".to_owned()))?;

    let resolved_repo = data
        .oidc_verifier()
        .resolve_repository(&payload.repository, payload.provider)
        .await?;

    let publisher = trusted_publishers::create(
        &path,
        &payload,
        workflow_path,
        resolved_repo.full_name,
        resolved_repo.repository.0,
        resolved_repo.owner.0,
        dev.id,
        &mut pool,
    )
    .await?;

    Ok(HttpResponse::Created().json(ApiResponse {
        payload: publisher,
        error: "".to_string(),
    }))
}

/// Delete a trusted publisher from a mod
#[utoipa::path(
    tag = "trusted_publishers",
    params(DeletePath),
    responses(
        (status = 204, description = "Trusted publisher deleted successfully"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden, only the mod owner can delete trusted publishers"),
        (status = 404, description = "Trusted publisher not found")
    ),
    security(
        ("bearer_token" = [])
    )
)]
#[delete("/mods/{id}/publishers/{pid}")]
#[tracing::instrument(skip_all, fields(mod_id = %path.id, publisher_id = %path.pid))]
pub async fn delete_trusted_publisher(
    path: web::Path<DeletePath>,
    data: web::Data<AppData>,
    auth: Auth,
) -> Result<impl Responder, ApiError> {
    let dev = auth.developer()?;

    let mut pool = data.db().acquire().await?;

    if let Some(ban) = developers::check_ban(dev.id, &mut pool).await? {
        return Err(ApiError::Banned(ban.reason));
    }

    if !developers::owns_mod(dev.id, &path.id, &mut pool).await? {
        return Err(ApiError::Authorization);
    }

    let deleted = trusted_publishers::delete(path.pid, &path.id, &mut pool).await?;
    if !deleted {
        return Err(ApiError::NotFound(
            format!("Publisher {} not found", path.pid).into(),
        ));
    }

    Ok(HttpResponse::NoContent())
}
