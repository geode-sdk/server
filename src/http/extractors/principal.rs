use std::pin::Pin;

use actix_web::{FromRequest, HttpRequest, web};
use sqlx::PgConnection;

use crate::{
    auth::AuthenticationError, config::AppData, database::repository::{developers, trusted_publishers}, http::{
        error::ApiError,
        extractors::{BearerToken, parse_token},
    }, types::models::{developer::Developer, trusted_publisher::{ModVersionProvenance, TrustedPublisher}},
};

pub enum Principal {
    Developer(Developer),
    Publisher {
        publisher: TrustedPublisher,
        developer: Developer,
        provenance: ModVersionProvenance,
    },
}

impl Principal {
    pub async fn authorize_mod(
        &self,
        mod_id: &str,
        conn: &mut PgConnection,
    ) -> Result<(), ApiError> {
        match self {
            Principal::Developer(dev) => {
                if let Some(ban) = developers::check_ban(dev.id, conn).await? {
                    return Err(ApiError::Banned(ban.reason));
                }

                if !developers::has_access_to_mod(dev.id, mod_id, conn).await? {
                    return Err(ApiError::Authorization);
                }
            }
            Principal::Publisher { publisher, .. } => {
                if publisher.mod_id != mod_id {
                    return Err(ApiError::Authorization);
                }

                if let Some(ban) = developers::check_ban(publisher.created_by, conn).await? {
                    return Err(ApiError::Banned(ban.reason));
                }

                if !developers::has_access_to_mod(publisher.created_by, mod_id, conn).await? {
                    return Err(ApiError::Authorization);
                }
            }
        };

        Ok(())
    }

    pub fn as_dev(&self) -> &Developer {
        match self {
            Principal::Developer(dev) => dev,
            Principal::Publisher { developer, .. } => developer,
        }
    }

    pub fn provenance(&self) -> Option<(i32, &ModVersionProvenance)> {
        match self {
            Principal::Developer(_) => None,
            Principal::Publisher { provenance, publisher, .. } => Some((publisher.id, provenance)),
        }
    }
}

impl FromRequest for Principal {
    type Error = ApiError;
    type Future = Pin<Box<dyn Future<Output = Result<Self, Self::Error>>>>;

    fn from_request(req: &HttpRequest, _: &mut actix_web::dev::Payload) -> Self::Future {
        let data = req.app_data::<web::Data<AppData>>().unwrap().clone();
        let headers = req.headers().clone();
        Box::pin(async move {
            let token = match parse_token(&headers) {
                Some(t) => t,
                None => {
                    return Err(ApiError::Authentication(AuthenticationError::NoToken));
                }
            };

            let mut pool = data.db().acquire().await?;
            match token {
                BearerToken::Access(token) => {
                    match developers::find_by_token(&token, &mut pool).await? {
                        None => {
                            return Err(ApiError::Authentication(AuthenticationError::InvalidToken));
                        }
                        Some(dev) => Ok(Principal::Developer(dev)),
                    }
                }
                BearerToken::Publish(token) => {
                    let hash = sha256::digest(token);
                    let (publisher, provenance) =
                        trusted_publishers::get_publisher_from_token_hash(hash, &mut pool)
                            .await?
                            .ok_or(ApiError::Authentication(AuthenticationError::InvalidToken))?;

                    let developer = developers::get_one(publisher.created_by, &mut pool)
                        .await?
                        .ok_or(ApiError::Authentication(AuthenticationError::InvalidToken))?;

                    Ok(Principal::Publisher {
                        publisher,
                        developer,
                        provenance,
                    })
                }
            }
        })
    }
}
