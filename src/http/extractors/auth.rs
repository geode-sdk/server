use std::pin::Pin;

use crate::auth::AuthenticationError;
use crate::config::AppData;
use crate::database::repository::developers;
use crate::http::error::ApiError;
use crate::http::extractors::{BearerToken, parse_token};
use crate::types::models::developer::Developer;
use actix_web::{FromRequest, HttpRequest, web};
use futures::Future;
use uuid::Uuid;

pub struct Auth {
    developer: Option<Developer>,
    token: Option<Uuid>,
}

impl Auth {
    pub fn developer(&self) -> Result<Developer, AuthenticationError> {
        if self.token.is_none() {
            return Err(AuthenticationError::NoToken);
        }
        match &self.developer {
            None => Err(AuthenticationError::InvalidToken),
            Some(d) => Ok(d.clone()),
        }
    }

    fn check_auth(&self) -> Result<(), AuthenticationError> {
        if self.token.is_none() {
            return Err(AuthenticationError::NoToken);
        }
        if self.developer.is_none() {
            return Err(AuthenticationError::InvalidToken);
        }

        Ok(())
    }

    pub fn token(&self) -> Result<Uuid, AuthenticationError> {
        match self.token {
            None => Err(AuthenticationError::NoToken),
            Some(t) => Ok(t),
        }
    }

    pub fn check_admin(&self) -> Result<(), ApiError> {
        self.check_auth()?;

        match self.developer.as_ref().is_some_and(|dev| dev.admin) {
            false => Err(ApiError::Authorization),
            true => Ok(()),
        }
    }
}

impl FromRequest for Auth {
    type Error = ApiError;
    type Future = Pin<Box<dyn Future<Output = Result<Self, Self::Error>>>>;

    fn from_request(req: &HttpRequest, _: &mut actix_web::dev::Payload) -> Self::Future {
        let data = req.app_data::<web::Data<AppData>>().unwrap().clone();
        let headers = req.headers().clone();
        Box::pin(async move {
            let token = match parse_token(&headers) {
                Some(t) => t,
                None => {
                    return Ok(Auth {
                        developer: None,
                        token: None,
                    });
                }
            };

            let mut pool = data.db().acquire().await?;
            match token {
                BearerToken::Access(token) => {
                    match developers::find_by_token(&token, &mut pool).await? {
                        None => Ok(Auth {
                            developer: None,
                            token: Some(token),
                        }),
                        Some(dev) => Ok(Auth {
                            developer: Some(dev),
                            token: Some(token),
                        }),
                    }
                }
                BearerToken::Publish(_) => {
                    Err(ApiError::Authentication(AuthenticationError::InvalidToken))
                }
            }
        })
    }
}
