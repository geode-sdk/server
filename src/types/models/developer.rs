use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Deserialize, Serialize, Clone, Debug, ToSchema)]
pub struct ModDeveloper {
    pub id: i32,
    pub username: String,
    pub display_name: String,
    pub is_owner: bool,
}

#[derive(sqlx::FromRow, Serialize, Clone, Debug, ToSchema)]
pub struct Developer {
    pub id: i32,
    pub username: String,
    pub display_name: String,
    pub verified: bool,
    pub admin: bool,
    pub github_id: Option<i64>,
}

pub struct DeveloperEmailLogin {
    pub id: i32,
    pub email: String,
    pub password_hash: String,
}

#[derive(sqlx::FromRow, Serialize, Clone, Debug, ToSchema)]
pub struct SelfDeveloper {
    pub id: i32,
    pub username: String,
    pub display_name: String,
    pub verified: bool,
    pub admin: bool,
    pub github_id: Option<i64>,
    pub has_accepted_mod: bool,
    pub email: Option<String>,
    pub totp_enabled: bool,
    /// Unused recovery codes, `null` when TOTP is not enabled
    pub recovery_codes_remaining: Option<i64>,
}

impl Developer {
    pub fn to_self_developer(
        &self,
        has_accepted_mod: bool,
        email: Option<String>,
        recovery_codes_remaining: Option<i64>,
    ) -> SelfDeveloper {
        SelfDeveloper {
            id: self.id,
            username: self.username.clone(),
            display_name: self.display_name.clone(),
            verified: self.verified,
            admin: self.admin,
            github_id: self.github_id,
            has_accepted_mod,
            email,
            totp_enabled: recovery_codes_remaining.is_some(),
            recovery_codes_remaining,
        }
    }
}

#[derive(sqlx::FromRow, Serialize, Clone, Debug, ToSchema)]
pub struct DeveloperBan {
    pub id: i32,
    pub developer_id: i32,
    pub reason: Option<String>,
    pub admin_id: Option<i32>,
    pub created_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

pub const USERNAME_MAX: usize = 39;

#[derive(thiserror::Error, Debug, PartialEq, Eq)]
pub enum UsernameError {
    #[error("Username must be between 1 and {USERNAME_MAX} characters")]
    Length,
    #[error(
        "Username may only contain letters, digits and single hyphens, and cannot start or end with a hyphen"
    )]
    InvalidCharacters,
}

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq, Eq, ToSchema)]
#[serde(try_from = "String", into = "String")]
#[schema(value_type = String)]
pub struct NewUsername(String);

impl NewUsername {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for NewUsername {
    type Error = UsernameError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty() || value.len() > USERNAME_MAX {
            return Err(UsernameError::Length);
        }

        let valid_chars = value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !valid_chars || value.starts_with('-') || value.ends_with('-') || value.contains("--") {
            return Err(UsernameError::InvalidCharacters);
        }

        Ok(NewUsername(value))
    }
}

impl FromStr for NewUsername {
    type Err = UsernameError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::try_from(s.to_owned())
    }
}

impl From<NewUsername> for String {
    fn from(value: NewUsername) -> Self {
        value.0
    }
}

impl std::fmt::Display for NewUsername {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_length() {
        assert_eq!("".parse::<NewUsername>(), Err(UsernameError::Length));
        assert_eq!(
            "x".repeat(USERNAME_MAX + 1).parse::<NewUsername>(),
            Err(UsernameError::Length)
        );
    }

    #[test]
    fn rejects_invalid_characters() {
        for name in [
            "-lead",
            "trail-",
            "dou--ble",
            "under_score",
            "spa ce",
            "dot.ted",
            "ünï",
            "name_2",
        ] {
            assert_eq!(
                name.parse::<NewUsername>(),
                Err(UsernameError::InvalidCharacters),
                "{name:?}"
            );
        }
    }

    #[test]
    fn deserializes_with_validation() {
        assert!(serde_json::from_str::<NewUsername>("\"good-name\"").is_ok());
        assert!(serde_json::from_str::<NewUsername>("\"bad_name\"").is_err());
    }
}
