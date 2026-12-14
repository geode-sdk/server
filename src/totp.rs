use std::fmt::Debug;

use serde::{Deserialize, Serialize};
use totp_rs::{Secret, TotpError};
use utoipa::{
    PartialSchema, ToSchema,
    openapi::{ObjectBuilder, RefOr, Schema, Type},
};
use zeroize::Zeroizing;

use crate::http::error::ApiError;

const TOTP_DIGITS: u8 = 6;
const TOTP_DURATION: u64 = 30;
const TOTP_ISSUER: &str = "GeodeSDK";

pub const RECOVERY_CODE_COUNT: usize = 10;
const RECOVERY_CODE_LENGTH: usize = 10;
const RECOVERY_CODE_ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";

pub fn create(username: &str) -> Result<totp_rs::Totp, TotpError> {
    totp(username, None)
}

pub fn create_from_existing(secret: &[u8], username: &str) -> Result<totp_rs::Totp, TotpError> {
    totp(username, Some(Secret::new(Box::from(secret))))
}

fn totp(username: &str, secret: Option<totp_rs::Secret>) -> Result<totp_rs::Totp, TotpError> {
    totp_rs::Builder::new()
        .with_issuer(Some(TOTP_ISSUER))
        .with_account_name(username)
        .with_digits(TOTP_DIGITS)
        .with_step_duration(TOTP_DURATION)
        .with_algorithm(totp_rs::Algorithm::SHA1)
        .with_secret(secret.unwrap_or_else(totp_rs::Secret::generate))
        .build()
}

pub fn generate_recovery_codes() -> Result<Vec<String>, getrandom::Error> {
    let mut bytes = Zeroizing::new([0u8; RECOVERY_CODE_COUNT * RECOVERY_CODE_LENGTH]);
    getrandom::fill(bytes.as_mut_slice())?;

    Ok(bytes
        .as_chunks::<RECOVERY_CODE_LENGTH>()
        .0
        .iter()
        .map(|chunk| {
            let chars: String = chunk
                .iter()
                .map(|byte| RECOVERY_CODE_ALPHABET[usize::from(byte & 31)] as char)
                .collect();
            let (first, second) = chars.split_at(RECOVERY_CODE_LENGTH / 2);
            format!("{first}-{second}")
        })
        .collect())
}

pub fn hash_recovery_code(code: &str) -> String {
    sha256::digest(normalize_recovery_code(code))
}

fn normalize_recovery_code(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(try_from = "String")]
pub struct TotpCode(String);

impl TotpCode {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for TotpCode {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() != TOTP_DIGITS as usize {
            return Err("TOTP code must be 6 digits");
        }

        if value.chars().any(|c| !c.is_ascii_digit()) {
            return Err("TOTP code must only contain digits");
        }

        Ok(Self(value))
    }
}

impl Debug for TotpCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TotpCode(***)")
    }
}

impl Serialize for TotpCode {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str("***")
    }
}

impl PartialSchema for TotpCode {
    fn schema() -> RefOr<Schema> {
        RefOr::T(Schema::Object(
            ObjectBuilder::new()
                .schema_type(Type::String)
                .pattern(Some("^[0-9]{6}$"))
                .examples(["123456", "051235"])
                .min_length(Some(TOTP_DIGITS as usize))
                .max_length(Some(TOTP_DIGITS as usize))
                .build(),
        ))
    }
}

impl ToSchema for TotpCode {}

#[derive(Clone, PartialEq, Eq)]
pub struct RecoveryCode(String);

impl RecoveryCode {
    pub fn hash(&self) -> String {
        sha256::digest(&self.0)
    }
}

impl TryFrom<String> for RecoveryCode {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let normalized = normalize_recovery_code(&value);

        if normalized.len() != RECOVERY_CODE_LENGTH
            || !normalized
                .bytes()
                .all(|b| RECOVERY_CODE_ALPHABET.contains(&b))
        {
            return Err("Invalid recovery code");
        }

        Ok(Self(normalized))
    }
}

impl Debug for RecoveryCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoveryCode(***)")
    }
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(try_from = "String")]
pub enum MfaCode {
    Totp(TotpCode),
    Recovery(RecoveryCode),
}

impl TryFrom<String> for MfaCode {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() == TOTP_DIGITS as usize && value.bytes().all(|b| b.is_ascii_digit()) {
            return TotpCode::try_from(value).map(Self::Totp);
        }

        RecoveryCode::try_from(value)
            .map(Self::Recovery)
            .map_err(|_| "Code must be a 6-digit TOTP code or a recovery code")
    }
}

impl Debug for MfaCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Totp(code) => code.fmt(f),
            Self::Recovery(code) => code.fmt(f),
        }
    }
}

impl Serialize for MfaCode {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str("***")
    }
}

impl PartialSchema for MfaCode {
    fn schema() -> RefOr<Schema> {
        RefOr::T(Schema::Object(
            ObjectBuilder::new()
                .schema_type(Type::String)
                .description(Some(
                    "A 6-digit TOTP code, or a recovery code (case-insensitive, hyphen optional)",
                ))
                .examples(["051235", "u4b5m-gtp32"])
                .build(),
        ))
    }
}

impl ToSchema for MfaCode {}

impl From<TotpError> for ApiError {
    fn from(err: TotpError) -> Self {
        tracing::error!("{:?}", err);
        ApiError::InternalError("Failed to generate TOTP secret".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(value: &str) -> Result<TotpCode, &'static str> {
        TotpCode::try_from(value.to_string())
    }

    fn parse_mfa(value: &str) -> Result<MfaCode, &'static str> {
        MfaCode::try_from(value.to_string())
    }

    #[test]
    fn accepts_six_digits() {
        for code in ["123456", "000000", "999999", "051235"] {
            assert_eq!(parse(code).unwrap().0, code);
        }
    }

    #[test]
    fn rejects_wrong_length() {
        for code in ["", "12345", "1234567", "123456789012"] {
            assert!(parse(code).is_err(), "{code:?}");
        }
    }

    #[test]
    fn rejects_non_digits() {
        for code in [
            "12345a", "abcdef", "123 456", " 12345", "12345 ", "-12345", "+12345", "12.345",
        ] {
            assert!(parse(code).is_err(), "{code:?}");
        }
    }

    #[test]
    fn rejects_non_ascii_digits() {
        for code in ["١٢٣", "１２３４５６", "12345٦"] {
            assert!(parse(code).is_err(), "{code:?}");
        }
    }

    #[test]
    fn deserializes_through_validation() {
        let code: TotpCode = serde_json::from_str(r#""051235""#).unwrap();
        assert_eq!(code.0, "051235");

        assert!(serde_json::from_str::<TotpCode>(r#""12345a""#).is_err());
        assert!(serde_json::from_str::<TotpCode>("123456").is_err());
    }

    #[test]
    fn never_exposes_the_code() {
        let code = parse("123456").unwrap();
        assert!(!format!("{code:?}").contains("123456"));
        assert!(!serde_json::to_string(&code).unwrap().contains("123456"));
    }

    #[test]
    fn generates_unique_well_formed_recovery_codes() {
        let codes = generate_recovery_codes().unwrap();
        assert_eq!(codes.len(), RECOVERY_CODE_COUNT);

        for code in &codes {
            let (first, second) = code.split_once('-').unwrap();
            assert_eq!(first.len() + second.len(), RECOVERY_CODE_LENGTH);
            assert!(
                first
                    .bytes()
                    .chain(second.bytes())
                    .all(|b| RECOVERY_CODE_ALPHABET.contains(&b))
            );
        }

        let unique: std::collections::HashSet<_> = codes.iter().collect();
        assert_eq!(unique.len(), codes.len());
    }

    #[test]
    fn recovery_code_alphabet_has_no_lookalikes() {
        assert_eq!(RECOVERY_CODE_ALPHABET.len(), 32);
        for c in b"lo01" {
            assert!(!RECOVERY_CODE_ALPHABET.contains(c));
        }
    }

    #[test]
    fn recovery_code_hash_ignores_formatting() {
        let hash = hash_recovery_code("abcde-fghij");
        assert_eq!(hash_recovery_code("ABCDE-FGHIJ"), hash);
        assert_eq!(hash_recovery_code("abcdefghij"), hash);
        assert_eq!(hash_recovery_code(" abcde fghij "), hash);
        assert_ne!(hash_recovery_code("abcde-fghik"), hash);
    }

    #[test]
    fn mfa_code_detects_totp_codes() {
        for code in ["123456", "051235"] {
            assert!(matches!(parse_mfa(code), Ok(MfaCode::Totp(_))), "{code:?}");
        }
    }

    #[test]
    fn mfa_code_detects_recovery_codes() {
        for code in [
            "u4b5m-gtp32",
            "U4B5M-GTP32",
            "u4b5mgtp32",
            " u4b5m gtp32 ",
            "2345678923",
        ] {
            assert!(
                matches!(parse_mfa(code), Ok(MfaCode::Recovery(_))),
                "{code:?}"
            );
        }
    }

    #[test]
    fn mfa_code_rejects_everything_else() {
        for code in [
            "",
            "12345",
            "1234567",
            "123 456",
            "12345a",
            "u4b5m-gtp3",
            "u4b5m-gtp321",
            "l4b5m-gtp32",
            "u4b5m-gtp30",
            "u4b5m_gtp32",
        ] {
            assert!(parse_mfa(code).is_err(), "{code:?}");
        }
    }

    #[test]
    fn recovery_code_hash_matches_generated_hash() {
        for code in generate_recovery_codes().unwrap() {
            let MfaCode::Recovery(parsed) = parse_mfa(&code.to_uppercase()).unwrap() else {
                panic!("{code:?} not parsed as a recovery code");
            };
            assert_eq!(parsed.hash(), hash_recovery_code(&code));
        }
    }

    #[test]
    fn mfa_code_never_exposes_the_code() {
        for code in ["123456", "u4b5m-gtp32"] {
            let parsed = parse_mfa(code).unwrap();
            assert!(!format!("{parsed:?}").contains(&code[..5]));
            assert!(!serde_json::to_string(&parsed).unwrap().contains(&code[..5]));
        }
    }
}
