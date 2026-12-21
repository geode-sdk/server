use actix_web::http::header::HeaderMap;
use uuid::Uuid;

pub mod auth;
pub mod ip;
pub mod principal;

pub enum BearerToken {
    Access(Uuid),
    Publish(String),
}

pub fn parse_token(map: &HeaderMap) -> Option<BearerToken> {
    map.get("Authorization")
        .and_then(|header| header.to_str().ok())
        .and_then(|str| -> Option<&str> {
            let split = str.split(' ').collect::<Vec<&str>>();
            if split.len() != 2 || split[0] != "Bearer" {
                None
            } else {
                Some(split[1])
            }
        })
        .and_then(|str| {
            if let Some(t) = str.strip_prefix("geode_pub_") {
                Some(BearerToken::Publish(t.to_string()))
            } else {
                Uuid::try_parse(str).ok().map(|t| BearerToken::Access(t))
            }
        })
}
