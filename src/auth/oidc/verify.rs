use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

use jsonwebtoken::{Algorithm, DecodingKey, Validation, jwk::JwkSet};
use reqwest::Client;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::{
    auth::oidc::{
        OidcError,
        claims::{GithubOidcClaims, OidcClaims, OwnerId, RepositoryId},
    },
    http::error::ApiError,
    types::models::trusted_publisher::TrustedPublisher,
};

#[derive(Deserialize)]
pub struct GithubOwnerData {
    id: i64,
}

#[derive(Deserialize)]
pub struct GithubRepositoryData {
    id: i64,
    full_name: String,
    owner: GithubOwnerData,
}

#[derive(thiserror::Error, Debug)]
pub enum GithubRepositoryResolveError {
    #[error("Invalid repository format: {0}")]
    InvalidFormat(String),
    #[error("Repository {0} not found or not public")]
    NotFound(String),
    #[error("Failed to fetch: {0}")]
    Fetch(#[from] reqwest::Error),
    #[error("{0}")]
    InternalError(String),
}

impl From<GithubRepositoryResolveError> for ApiError {
    fn from(e: GithubRepositoryResolveError) -> Self {
        match e {
            GithubRepositoryResolveError::Fetch(e) => ApiError::Reqwest(e),
            GithubRepositoryResolveError::NotFound(e) => ApiError::BadRequest(e),
            GithubRepositoryResolveError::InvalidFormat(e) => ApiError::BadRequest(e),
            GithubRepositoryResolveError::InternalError(e) => ApiError::InternalError(e),
        }
    }
}

pub struct JwksCache {
    keys: RwLock<HashMap<String, DecodingKey>>,
    last_refresh: Mutex<Option<Instant>>,
    http_client: Client,
}

impl JwksCache {
    pub fn new(http_client: Client) -> Self {
        JwksCache {
            keys: RwLock::new(HashMap::new()),
            last_refresh: Mutex::new(None),
            http_client,
        }
    }

    pub fn get_cached(&self, kid: String) -> Option<DecodingKey> {
        self.keys.read().unwrap().get(&kid).cloned()
    }

    pub async fn get_key(&self, kid: String) -> Result<DecodingKey, OidcError> {
        if let Some(key) = self.get_cached(kid.clone()) {
            return Ok(key);
        }

        let mut last_refresh = self.last_refresh.lock().await;

        if let Some(key) = self.get_cached(kid.clone()) {
            return Ok(key);
        }

        if let Some(t) = *last_refresh
            && t.elapsed() < Duration::from_secs(3 * 60)
        {
            return Err(OidcError::UnknownKeyId(kid));
        }

        *last_refresh = Some(Instant::now());

        let keys = match self.fetch_keys().await {
            Ok(keys) => keys,
            Err(err) => {
                *last_refresh = None;
                return Err(err);
            }
        };

        *self.keys.write().unwrap() = keys;

        self.get_cached(kid.clone())
            .ok_or_else(|| OidcError::UnknownKeyId(kid))
    }

    async fn fetch_keys(&self) -> Result<HashMap<String, DecodingKey>, OidcError> {
        let res = self
            .http_client
            .get("https://token.actions.githubusercontent.com/.well-known/jwks")
            .header("Accept", "application/json")
            .header("User-Agent", "geode_index")
            .send()
            .await?;

        if !res.status().is_success() {
            return Err(OidcError::InternalError(
                format!("Failed to fetch JWKS from GitHub: {}", res.status()).into(),
            ));
        }

        let set = res
            .json::<JwkSet>()
            .await
            .map_err(|e| OidcError::InvalidJwks(e.to_string()))?;

        Ok(set
            .keys
            .iter()
            .filter_map(|jwk| {
                let kid = jwk.common.key_id.clone()?;
                let key = DecodingKey::from_jwk(jwk).ok()?;
                Some((kid, key))
            })
            .collect())
    }
}

#[derive(Clone)]
pub struct OidcVerifier {
    oidc_audience: String,
    cache: Arc<JwksCache>,
    http_client: Client,
}

impl OidcVerifier {
    pub fn new(oidc_audience: String, cache: Arc<JwksCache>, http_client: Client) -> Self {
        OidcVerifier {
            oidc_audience,
            cache,
            http_client,
        }
    }

    pub async fn verify(&self, token: String) -> Result<OidcClaims, OidcError> {
        let decoded = jsonwebtoken::decode_header(&token)?;
        let kid = decoded.kid.ok_or_else(|| OidcError::MissingKeyId)?;
        let key = self.cache.get_key(kid).await?;

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&["https://token.actions.githubusercontent.com"]);
        validation.set_audience(&[self.oidc_audience.to_owned()]);
        validation.set_required_spec_claims(&["exp", "iat", "nbf", "iss", "aud"]);
        validation.validate_nbf = true;
        validation.leeway = 30;

        let claims = jsonwebtoken::decode::<GithubOidcClaims>(token, &key, &validation)?;

        claims.claims.try_into()
    }

    pub fn check(&self, p: &TrustedPublisher, c: &OidcClaims) -> Result<(), &'static str> {
        if c.repository_id.0 != p.repository_id {
            return Err("repository_id");
        }
        if c.repository_owner_id.0 != p.repository_owner_id {
            return Err("owner_id");
        }
        let provenance = &c.provenance;
        if !provenance.repository.eq_ignore_ascii_case(&c.repository) {
            return Err("cross-repo workflow");
        }
        if provenance.workflow_path != p.workflow_path {
            return Err("workflow_path");
        }
        if !p.allowed_events.contains(&c.event) {
            return Err("event");
        }
        if let Some(env) = &p.environment {
            if !c
                .environment
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(env))
            {
                return Err("environment");
            }
        }
        if let Some(patterns) = &p.allowed_ref_patterns {
            let ok = patterns.iter().any(|pat| match pat.strip_suffix('*') {
                Some(prefix) => c.git_ref.starts_with(prefix),
                None => c.git_ref == *pat,
            });
            if !ok {
                return Err("ref");
            }
        }

        Ok(())
    }

    pub async fn resolve_repository(
        &self,
        repository: &str,
    ) -> Result<(RepositoryId, OwnerId, String), GithubRepositoryResolveError> {
        let mut parts = repository.split('/');
        let owner = parts.next().unwrap_or("");
        let repo = parts.next().unwrap_or("");

        if owner.is_empty() || repo.is_empty() || parts.next().is_some() {
            return Err(GithubRepositoryResolveError::InvalidFormat(
                repository.to_owned(),
            ));
        }

        let res = self
            .http_client
            .get(format!("https://api.github.com/repos/{owner}/{repo}"))
            .header("Accept", "application/json")
            .header("User-Agent", "geode_index")
            .send()
            .await?;

        match res.status() {
            s if s.is_success() => {}
            reqwest::StatusCode::NOT_FOUND => {
                return Err(GithubRepositoryResolveError::NotFound(
                    repository.to_owned(),
                ));
            }
            s => {
                return Err(GithubRepositoryResolveError::InternalError(format!(
                    "Failed to fetch repository from GitHub: {s}"
                )));
            }
        };

        let github_repository = res.json::<GithubRepositoryData>().await.map_err(|_| {
            GithubRepositoryResolveError::InternalError("Invalid repository format".into())
        })?;

        Ok((
            RepositoryId(github_repository.id),
            OwnerId(github_repository.owner.id),
            github_repository.full_name,
        ))
    }

    pub fn resolve_workflow_path(&self, workflow_path: &str) -> Option<String> {
        let file = if let Some(str) = workflow_path.strip_prefix(".github/workflows/") {
            str
        } else {
            workflow_path
        };

        if file.contains('/') || !(file.ends_with(".yml") || file.ends_with(".yaml")) {
            return None;
        }

        Some(format!(".github/workflows/{file}"))
    }

    pub fn invalid_events<'a>(&self, allowed_events: &'a [String]) -> Vec<&'a str> {
        const WORKFLOW_TRIGGERS: [&str; 5] = [
            "push",
            "release",
            "workflow_dispatch",
            "schedule",
            "repository_dispatch"
        ];

        allowed_events
            .iter()
            .map(String::as_str)
            .filter(|e| !WORKFLOW_TRIGGERS.contains(e))
            .collect()
    }
}
