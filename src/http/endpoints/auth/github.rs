use actix_web::http::StatusCode;
use actix_web::{HttpResponse, Responder, dev::ConnectionInfo, post, web};
use serde::Deserialize;
use sqlx::{Acquire, types::ipnetwork::IpNetwork};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::AuthenticationError;
use crate::auth::github::DevicePollResult;
use crate::config::AppData;
use crate::database::repository::{
    auth_tokens, developers, github_login_attempts, github_web_logins, refresh_tokens,
};
use crate::http::endpoints::auth::TokensResponse;
use crate::http::error::ApiError;
use crate::http::response::ApiResponse;

#[derive(Deserialize, ToSchema)]
struct PollParams {
    uuid: String,
    expiry: Option<bool>,
}

#[derive(Deserialize, ToSchema)]
struct CallbackParams {
    code: String,
    state: String,
}

pub fn router_config(cfg: &mut web::ServiceConfig) {
    cfg.service(start_github_web_login)
        .service(github_web_callback)
        .service(poll_github_login)
        .service(start_github_login);
}

/// Start GitHub device flow authentication
#[utoipa::path(
    tag = "auth",
    responses(
        (status = 200, description = "Device flow started", body = inline(ApiResponse<String>))
    )
)]
#[post("/login/github")]
#[tracing::instrument(skip_all)]
pub async fn start_github_login(
    data: web::Data<AppData>,
    info: ConnectionInfo,
) -> Result<impl Responder, ApiError> {
    let mut pool = data.db().acquire().await?;
    let client = data.github_client();

    let Some(ip) = info.realip_remote_addr() else {
        return Err(ApiError::InternalError(
            "Couldn't get IP from request".into(),
        ));
    };

    let net: IpNetwork = ip.parse().or(Err(ApiError::InternalError(
        "Couldn't get IP from request".into(),
    )))?;

    let result = client.start_polling_auth(net, &mut pool).await?;
    Ok(web::Json(ApiResponse {
        error: "".to_string(),
        payload: result,
    }))
}

/// Start GitHub web OAuth flow
#[utoipa::path(
    tag = "auth",
    responses(
        (status = 200, description = "OAuth URL generated", body = inline(ApiResponse<String>))
    )
)]
#[post("/login/github/web")]
#[tracing::instrument(skip_all)]
pub async fn start_github_web_login(data: web::Data<AppData>) -> Result<impl Responder, ApiError> {
    let mut pool = data.db().acquire().await?;

    let secret = github_web_logins::create_unique(&mut pool).await?;
    let client = data.github_client();

    Ok(web::Json(ApiResponse {
        error: "".into(),
        payload: format!(
            "https://github.com/login/oauth/authorize?client_id={}&redirect_uri={}/login/github/callback&scope=read:user&state={}",
            client.client_id(),
            data.front_url(),
            secret
        ),
    }))
}

/// Handle GitHub OAuth callback
#[utoipa::path(
    tag = "auth",
    request_body = CallbackParams,
    responses(
        (status = 200, description = "Login successful", body = inline(ApiResponse<TokensResponse>)),
        (status = 400, description = "Bad request"),
        (status = 404, description = "Invalid secret")
    )
)]
#[post("/login/github/callback")]
#[tracing::instrument(skip_all)]
pub async fn github_web_callback(
    json: web::Json<CallbackParams>,
    data: web::Data<AppData>,
) -> Result<impl Responder, ApiError> {
    let mut pool = data.db().acquire().await?;

    let parsed =
        Uuid::parse_str(&json.state).or(Err(ApiError::BadRequest("Invalid secret".into())))?;

    if !github_web_logins::exists(parsed, &mut pool).await? {
        return Err(ApiError::NotFound("Invalid secret".into()));
    }

    github_web_logins::remove(parsed, &mut pool).await?;

    let client = data.github_client();
    let token = client
        .poll_github_web(&json.code, Some(data.front_url()))
        .await?;

    let user = client.get_user(&token).await?;

    let mut tx = pool.begin().await?;

    let developer = developers::fetch_or_insert_github(user.id, &user.username, &mut tx).await?;

    let token = auth_tokens::generate_token(developer.id, true, &mut tx).await?;
    let refresh = refresh_tokens::generate_token(developer.id, &mut tx).await?;

    tx.commit().await?;

    Ok(web::Json(ApiResponse {
        error: "".to_string(),
        payload: TokensResponse {
            access_token: token.to_string(),
            refresh_token: refresh.to_string(),
        },
    }))
}

/// Poll GitHub device flow for authentication
#[utoipa::path(
    tag = "auth",
    request_body = PollParams,
    responses(
        (status = 200, description = "Login successful", body = inline(ApiResponse<TokensResponse>)),
        (status = 400, description = "Bad request or too fast"),
        (status = 404, description = "Login attempt not found")
    )
)]
#[post("/login/github/poll")]
#[tracing::instrument(skip_all)]
pub async fn poll_github_login(
    json: web::Json<PollParams>,
    data: web::Data<AppData>,
    connection_info: ConnectionInfo,
) -> Result<impl Responder, ApiError> {
    let mut pool = data.db().acquire().await?;

    let uuid = Uuid::parse_str(&json.uuid).or(Err(ApiError::BadRequest("Invalid uuid".into())))?;

    let attempt = github_login_attempts::get_one_by_uuid(uuid, &mut pool)
        .await?
        .ok_or(ApiError::NotFound("Couldn't find login attempt".into()))?;

    let net: IpNetwork = connection_info
        .realip_remote_addr()
        .ok_or(ApiError::BadRequest(
            "No IP address detected from request".into(),
        ))?
        .parse()
        .or(Err(ApiError::BadRequest(
            "Failed to parse IP address from request".into(),
        )))?;

    if attempt.ip.ip() != net.ip() {
        return Err(ApiError::BadRequest(
            "IP address does not match stored login attempt IP address".into(),
        ));
    }

    if attempt.is_expired() {
        github_login_attempts::remove(uuid, &mut pool).await?;
        return Err(ApiError::BadRequest("Login attempt expired".to_string()));
    }

    if !github_login_attempts::try_poll(uuid, &mut pool).await? {
        return Err(ApiError::TooManyRequests("Too fast".into()));
    }

    let client = data.github_client();
    let token = match client.poll_github_device(&attempt.device_code).await? {
        DevicePollResult::Token(t) => t,
        DevicePollResult::Pending => {
            return Err(AuthenticationError::UserAuthPending.into());
        }
        DevicePollResult::SlowDown { interval } => {
            let Some(new_interval) = github_login_attempts::slow_down(uuid, interval, &mut pool).await?
            else {
                return Err(ApiError::BadRequest("Login attempt expired".into()));
            };
            return Err(ApiError::TooManyRequests(format!("Polling too fast, poll every {new_interval} seconds")));
        }
        DevicePollResult::Expired | DevicePollResult::Denied => {
            github_login_attempts::remove(uuid, &mut pool).await?;
            return Err(ApiError::BadRequest("Login attempt expired or was denied".into()));
        }
    };

    github_login_attempts::remove(uuid, &mut pool).await?;

    let user = client
        .get_user(&token)
        .await
        .inspect_err(|e| tracing::error!("Failed to fetch user from GitHub: {e}"))
        .map_err(|_| ApiError::InternalError("Failed to fetch user data from GitHub".into()))?;

    let mut tx = pool.begin().await?;

    let developer = developers::fetch_or_insert_github(user.id, &user.username, &mut tx).await?;

    let expiry = json.expiry.is_some_and(|e| e);

    let token = auth_tokens::generate_token(developer.id, expiry, &mut tx).await?;
    let refresh = {
        if expiry {
            Some(refresh_tokens::generate_token(developer.id, &mut tx).await?)
        } else {
            None
        }
    };

    tx.commit().await?;

    if expiry {
        Ok(HttpResponse::build(StatusCode::OK).json(ApiResponse {
            error: "".to_string(),
            payload: TokensResponse {
                access_token: token.to_string(),
                refresh_token: refresh.unwrap().to_string(),
            },
        }))
    } else {
        Ok(HttpResponse::build(StatusCode::OK).json(ApiResponse {
            error: "".to_string(),
            payload: token.to_string(),
        }))
    }
}
