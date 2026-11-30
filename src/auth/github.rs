use crate::auth::AuthenticationError;
use crate::database::repository::github_login_attempts;
use crate::types::models::github_login_attempt::StoredLoginAttempt;
use reqwest::{Client, header::HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, types::ipnetwork::IpNetwork};
use uuid::Uuid;

#[derive(Debug, Deserialize, Serialize)]
pub struct GithubStartAuth {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: i32,
    interval: i32,
}

#[derive(Deserialize, Default)]
#[allow(dead_code)]
pub enum GithubDeviceFlowErrorString {
    #[serde(rename(deserialize = "authorization_pending"))]
    AuthorizationPending,
    #[serde(rename(deserialize = "slow_down"))]
    SlowDown,
    #[serde(rename(deserialize = "expired_token"))]
    ExpiredToken,
    #[serde(rename(deserialize = "unsupported_grant_type"))]
    UnsupportedGrantType,
    #[serde(rename(deserialize = "incorrect_client_credentials"))]
    IncorrectClientCredentials,
    #[serde(rename(deserialize = "incorrect_device_code"))]
    IncorrectDeviceCode,
    #[serde(rename(deserialize = "access_denied"))]
    AccessDenied,
    #[serde(rename(deserialize = "device_flow_disabled"))]
    DeviceFlowDisabled,
    #[default]
    Unknown,
}

#[derive(Deserialize)]
#[allow(dead_code)]
pub struct GithubErrorResponse {
    error: GithubDeviceFlowErrorString,
    error_description: String,
    error_uri: String,
}

#[derive(Clone)]
pub struct GithubClient {
    client_id: String,
    client_secret: String,
    http_client: Client,
}

#[derive(Serialize)]
#[allow(dead_code)]
pub struct GitHubDevicePollPayload {
    client_id: String,
    device_code: String,
    grant_type: String,
}

#[derive(Serialize)]
#[allow(dead_code)]
pub struct GitHubWebPollPayload {
    client_id: String,
    client_secret: String,
    code: String,
    redirect_uri: String,
}

#[derive(Deserialize)]
pub struct GitHubFetchedUser {
    pub id: i64,
    #[serde(alias = "login")]
    pub username: String,
}

#[derive(Deserialize)]
pub struct AccessTokenResponse {
    access_token: Option<String>,
    error: Option<String>,
    interval: Option<i32>,
}

pub enum DevicePollResult {
    Token(String),
    Pending,
    SlowDown { interval: Option<i32> },
    Expired,
    Denied,
}

impl GithubClient {
    pub fn new(client_id: String, client_secret: String, http_client: Client) -> GithubClient {
        GithubClient {
            client_id,
            client_secret,
            http_client,
        }
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub async fn start_polling_auth(
        &self,
        ip: IpNetwork,
        pool: &mut PgConnection,
    ) -> Result<StoredLoginAttempt, AuthenticationError> {
        if let Some(r) = github_login_attempts::get_one_by_ip(ip, pool).await? {
            if r.is_expired() {
                let uuid = Uuid::parse_str(&r.uuid).unwrap();
                github_login_attempts::remove(uuid, pool).await?;
            } else {
                return Ok(r);
            }
        }

        let res = self
            .http_client
            .post("https://github.com/login/device/code")
            .header("Accept", HeaderValue::from_static("application/json"))
            .basic_auth(&self.client_id, Some(&self.client_secret))
            .json(&json!({
                "client_id": &self.client_id
            }))
            .send()
            .await
            .inspect_err(|e| {
                tracing::error!("Failed to start OAuth device flow with GitHub: {e}")
            })?;

        if !res.status().is_success() {
            tracing::error!(
                "GitHub OAuth device flow failed to start. Error code: {}. Body: {}",
                res.status(),
                res.text().await.unwrap_or("No body received".into())
            );
            return Err(AuthenticationError::InternalError(
                "Failed to start GitHub device flow".into(),
            ));
        }

        let body = res
            .json::<GithubStartAuth>()
            .await
            .inspect_err(|e| {
                tracing::error!("Failed to parse OAuth device flow response from GitHub: {e}")
            })
            .or(Err(AuthenticationError::InternalError(
                "Failed to parse response from GitHub".into(),
            )))?;

        github_login_attempts::create(
            ip,
            body.device_code,
            body.interval,
            body.expires_in,
            &body.verification_uri,
            &body.user_code,
            &mut *pool,
        )
        .await
        .map_err(|e| e.into())
    }

    pub async fn poll_github_web(
        &self,
        code: &str,
        redirect_uri: Option<&str>,
    ) -> Result<String, AuthenticationError> {
        let json = {
            let mut value = json!({
                "client_id": &self.client_id,
                "client_secret": &self.client_secret,
                "code": code,
            });

            if let Some(r) = redirect_uri {
                value["redirect_uri"] = json!(format!("{}/login/github/callback", r));
            }
            value
        };

        let resp = self
            .http_client
            .post("https://github.com/login/oauth/access_token")
            .header("Accept", HeaderValue::from_str("application/json").unwrap())
            .header(
                "Content-Type",
                HeaderValue::from_str("application/json").unwrap(),
            )
            .basic_auth(&self.client_id, Some(&self.client_secret))
            .json(&json)
            .send()
            .await
            .inspect_err(|e| {
                tracing::error!("Failed to poll GitHub for developer access token: {e}")
            })?;

        Ok(resp
            .json::<serde_json::Value>()
            .await
            .inspect_err(|e| tracing::error!("Failed to decode GitHub response: {e}"))?
            .get("access_token")
            .ok_or(AuthenticationError::UserAuthPending)?
            .as_str()
            .ok_or_else(|| {
                tracing::error!("Invalid access_token received from GitHub");
                AuthenticationError::InternalError(
                    "Failed to retrieve access token from GitHub".into(),
                )
            })?
            .to_string())
    }

    pub async fn poll_github_device(&self, device_code: &str) -> Result<DevicePollResult, AuthenticationError> {
        let body: AccessTokenResponse = self
            .http_client
            .post("https://github.com/login/oauth/access_token")
            .header("Accept", HeaderValue::from_str("application/json").unwrap())
            .header(
                "Content-Type",
                HeaderValue::from_str("application/json").unwrap(),
            )
            .json(&json!({
                "client_id": &self.client_id,
                "device_code": device_code,
                "grant_type": "urn:ietf:params:oauth:grant-type:device_code"
            }))
            .send()
            .await
            .inspect_err(|e| {
                tracing::error!("Failed to poll GitHub for developer access token: {e}")
            })?
            .json()
            .await
            .inspect_err(|e| tracing::error!("Failed to decode GitHub response: {e}"))?;
    
        if let Some(token) = body.access_token {
            return Ok(DevicePollResult::Token(token));
        }

        match body.error.as_deref() {
            Some("authorization_pending") => Ok(DevicePollResult::Pending),
            Some("slow_down") => Ok(DevicePollResult::SlowDown { interval: body.interval }),
            Some("expired_token") => Ok(DevicePollResult::Expired),
            Some("access_denied") => Ok(DevicePollResult::Denied),
            other => {
                tracing::error!("Unexpected GitHub device poll error: {other:?}");
                Err(AuthenticationError::InternalError("Failed to retrieve access token from GitHub".into()))
            }
        }
    }

    pub async fn get_user(&self, token: &str) -> Result<GitHubFetchedUser, AuthenticationError> {
        let resp = self
            .http_client
            .get("https://api.github.com/user")
            .header("Accept", HeaderValue::from_str("application/json").unwrap())
            .header("User-Agent", "geode_index")
            .bearer_auth(token)
            .send()
            .await?;

        if !resp.status().is_success() {
            tracing::error!(
                "github::get_user: received non-2xx response: {}. Body: {}",
                resp.status(),
                resp.text().await.unwrap_or("No response body".into())
            );
            return Err(AuthenticationError::InternalError(
                "Failed to fetch user from GitHub API, received non 2xx response".into(),
            ));
        }

        resp.json::<GitHubFetchedUser>()
            .await
            .inspect_err(|e| tracing::error!("github::get_user: failed to parse response: {e}"))
            .or(Err(AuthenticationError::InternalError(
                "Failed to parse user JSON received from GitHub".into(),
            )))
    }
}
