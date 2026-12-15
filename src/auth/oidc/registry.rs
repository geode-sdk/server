use std::{collections::HashMap, sync::{Arc, RwLock}, time::{Duration, Instant}};

use jsonwebtoken::{DecodingKey, jwk::JwkSet};
use reqwest::Client;
use tokio::sync::Mutex;

use crate::auth::oidc::{OidcError, providers::{ForgeKind, ForgeProvider}};

pub struct JwksCache {
    keys: RwLock<HashMap<String, DecodingKey>>,
    last_refresh: Mutex<Option<Instant>>,
    http_client: Client,
    jwks_url: String,
}

impl JwksCache {
    pub fn new(http_client: Client, jwks_url: String) -> Self {
        JwksCache {
            keys: RwLock::new(HashMap::new()),
            last_refresh: Mutex::new(None),
            http_client,
            jwks_url,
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
            .get(self.jwks_url.clone())
            .header("Accept", "application/json")
            .header("User-Agent", "geode_index")
            .send()
            .await?;

        if !res.status().is_success() {
            return Err(OidcError::InternalError(
                format!("Failed to fetch JWKS: {}", res.status()).into(),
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
pub struct ForgeRegistry {
    registry: HashMap<String, (Arc<dyn ForgeProvider>, Arc<JwksCache>)>,
    provider_registry: HashMap<ForgeKind, String>,
}

impl ForgeRegistry {
    pub fn new(http_client: Client, providers: Vec<Arc<dyn ForgeProvider>>) -> Self {
        let mut registry = HashMap::new();
        let mut provider_registry = HashMap::new();

        for provider in providers {
            let issuer = provider.clone().issuer().to_owned();
            let kind = provider.kind();
            let jwks = Arc::new(JwksCache::new(http_client.clone(), provider.jwks_url().to_string()));
            provider_registry.insert(kind, issuer.clone());
            registry.insert(issuer, (provider, jwks));
        }

        Self {
            registry,
            provider_registry,
        }
    }

    pub fn lookup(&self, issuer: &str) -> Option<&(Arc<dyn ForgeProvider>, Arc<JwksCache>)> {
        self.registry.get(issuer)
    }

    pub fn lookup_kind(&self, kind: ForgeKind) -> Option<&(Arc<dyn ForgeProvider>, Arc<JwksCache>)> {
        self.lookup(self.provider_registry.get(&kind)?)
    }

    pub fn providers(&self) -> Vec<Arc<dyn ForgeProvider>> {
        self.registry
            .values()
            .map(|v| v.0.clone())
            .collect()
    }
}