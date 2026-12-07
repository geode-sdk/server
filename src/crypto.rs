use std::{collections::HashMap, fmt};

use base64::{Engine, engine::general_purpose::STANDARD};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, Generate, KeyInit, Payload, common::getrandom},
};
use zeroize::Zeroizing;

use crate::http::error::ApiError;

use Error::{DecryptionFailed, EncryptionFailed};

pub const KEY_SIZE: usize = 32;

pub type RawKey = Zeroizing<[u8; KEY_SIZE]>;

#[derive(thiserror::Error, Debug, PartialEq, Eq)]
pub enum KeyringError {
    #[error("no keys configured")]
    Empty,
    #[error("entry {0} is not in the form <version>:<base64 key>")]
    InvalidEntry(usize),
    #[error("entry {0} has an invalid version, expected 0-255")]
    InvalidVersion(usize),
    #[error("key version {0} is not valid base64")]
    InvalidBase64(u8),
    #[error("key version {0} must be exactly {KEY_SIZE} bytes")]
    InvalidKeyLength(u8),
    #[error("key version {0} is defined more than once")]
    DuplicateVersion(u8),
    #[error("current key version {0} is not configured")]
    MissingCurrentVersion(u8),
}

pub fn parse_keys(value: &str) -> std::result::Result<Vec<(u8, RawKey)>, KeyringError> {
    value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .enumerate()
        .map(|(index, entry)| {
            let position = index + 1;
            let (version, key) = entry
                .split_once(':')
                .ok_or(KeyringError::InvalidEntry(position))?;
            let version = version
                .trim()
                .parse::<u8>()
                .map_err(|_| KeyringError::InvalidVersion(position))?;
            let decoded = Zeroizing::new(
                STANDARD
                    .decode(key.trim())
                    .map_err(|_| KeyringError::InvalidBase64(version))?,
            );
            let key = <[u8; KEY_SIZE]>::try_from(decoded.as_slice())
                .map_err(|_| KeyringError::InvalidKeyLength(version))?;

            Ok((version, Zeroizing::new(key)))
        })
        .collect()
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("malformed")]
    Malformed,
    #[error("unknown key version: {0}")]
    UnknownKeyVersion(u8),
    #[error("failed to encrypt payload")]
    EncryptionFailed(chacha20poly1305::Error),
    #[error("decryption failed")]
    DecryptionFailed(chacha20poly1305::Error),
    #[error("failed to generate nonce")]
    FailedNonce(#[from] getrandom::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl From<Error> for ApiError {
    fn from(value: Error) -> Self {
        match &value {
            Error::UnknownKeyVersion(version) => tracing::error!(
                "encrypted data uses key version {version}, which is missing from ENCRYPTION_KEYS"
            ),
            _ => tracing::error!("encryption error: {value:?}"),
        }

        ApiError::InternalError("Internal server error".into())
    }
}

#[derive(sqlx::Type)]
#[sqlx(transparent)]
pub struct Encrypted(Vec<u8>);

#[repr(u8)]
#[derive(Clone, Copy, Debug)]
pub enum Purpose {
    TotpSecret = 1,
}

const VERSION_SIZE: usize = 1;
const NONCE_SIZE: usize = 24;
const TAG_SIZE: usize = 16;

pub struct Encryptor {
    keys: HashMap<u8, XChaCha20Poly1305>,
    current_version: u8,
}

impl fmt::Debug for Encryptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut versions: Vec<_> = self.keys.keys().collect();
        versions.sort_unstable();

        f.debug_struct("Encryptor")
            .field("versions", &versions)
            .field("current_version", &self.current_version)
            .finish()
    }
}

impl Encryptor {
    pub fn new(
        keys: impl IntoIterator<Item = (u8, RawKey)>,
        current_version: u8,
    ) -> std::result::Result<Self, KeyringError> {
        let mut map = HashMap::new();

        for (version, key) in keys {
            let cipher = XChaCha20Poly1305::new((&*key).into());
            if map.insert(version, cipher).is_some() {
                return Err(KeyringError::DuplicateVersion(version));
            }
        }

        if map.is_empty() {
            return Err(KeyringError::Empty);
        }

        if !map.contains_key(&current_version) {
            return Err(KeyringError::MissingCurrentVersion(current_version));
        }

        Ok(Self {
            keys: map,
            current_version,
        })
    }

    pub fn encrypt(&self, data: &[u8], purpose: Purpose, context: &[u8]) -> Result<Encrypted> {
        let nonce = XNonce::try_generate()?;
        let version = self.current_version;
        let aad = self.build_aad(version, purpose, context);

        let current_key = self
            .keys
            .get(&self.current_version)
            .expect("current version validated in constructor");

        let encrypted = current_key
            .encrypt(
                &nonce,
                Payload {
                    msg: data,
                    aad: &aad,
                },
            )
            .map_err(EncryptionFailed)?;

        let mut out = Vec::with_capacity(VERSION_SIZE + nonce.len() + encrypted.len());
        out.push(version);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&encrypted);

        Ok(Encrypted(out))
    }

    pub fn decrypt(
        &self,
        encrypted: Encrypted,
        purpose: Purpose,
        context: &[u8],
    ) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        let bytes = encrypted.0;

        let Some((version, rest)) = bytes.split_first() else {
            return Err(Error::Malformed);
        };

        let Some(key) = self.keys.get(version) else {
            return Err(Error::UnknownKeyVersion(*version));
        };

        let Some((nonce, rest)) = rest.split_first_chunk::<NONCE_SIZE>() else {
            return Err(Error::Malformed);
        };

        if rest.len() < TAG_SIZE {
            return Err(Error::Malformed);
        }

        let aad = self.build_aad(*version, purpose, context);

        key.decrypt(
            nonce.into(),
            Payload {
                msg: rest,
                aad: &aad,
            },
        )
        .map_err(DecryptionFailed)
        .map(|x| x.into())
    }

    fn build_aad(&self, version: u8, purpose: Purpose, context: &[u8]) -> Vec<u8> {
        let mut aad = Vec::with_capacity(VERSION_SIZE + 1 + context.len());
        aad.push(version);
        aad.push(purpose as u8);
        aad.extend_from_slice(context);

        aad
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTEXT: &[u8] = &42i32.to_be_bytes();

    fn key() -> RawKey {
        let mut key = Zeroizing::new([0u8; KEY_SIZE]);
        getrandom::fill(key.as_mut_slice()).unwrap();
        key
    }

    fn encryptor(keys: Vec<(u8, RawKey)>, current_version: u8) -> Encryptor {
        Encryptor::new(keys, current_version).unwrap()
    }

    fn single() -> Encryptor {
        encryptor(vec![(1, key())], 1)
    }

    fn seal(enc: &Encryptor, data: &[u8]) -> Vec<u8> {
        enc.encrypt(data, Purpose::TotpSecret, CONTEXT).unwrap().0
    }

    fn open(
        enc: &Encryptor,
        bytes: Vec<u8>,
        context: &[u8],
    ) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        enc.decrypt(Encrypted(bytes), Purpose::TotpSecret, context)
    }

    #[test]
    fn round_trips() {
        let enc = single();
        for data in [&b""[..], b"x", &[7u8; 20], &[0u8; 1000]] {
            let bytes = seal(&enc, data);
            assert_eq!(
                bytes.len(),
                VERSION_SIZE + NONCE_SIZE + data.len() + TAG_SIZE
            );
            assert_eq!(open(&enc, bytes, CONTEXT).unwrap().as_slice(), data);
        }
    }

    #[test]
    fn prefixes_current_version() {
        let enc = encryptor(vec![(1, key()), (7, key())], 7);
        assert_eq!(seal(&enc, b"secret")[0], 7);
    }

    #[test]
    fn uses_fresh_nonce_each_time() {
        let enc = single();
        assert_ne!(seal(&enc, b"secret"), seal(&enc, b"secret"));
    }

    #[test]
    fn rejects_any_flipped_byte() {
        let enc = single();
        let bytes = seal(&enc, b"secret");
        for i in 0..bytes.len() {
            let mut tampered = bytes.clone();
            tampered[i] ^= 0x01;
            assert!(
                open(&enc, tampered, CONTEXT).is_err(),
                "byte {i} not authenticated"
            );
        }
    }

    #[test]
    fn rejects_wrong_context() {
        let enc = single();
        let bytes = seal(&enc, b"secret");
        let result = open(&enc, bytes, &43i32.to_be_bytes());
        assert!(matches!(result, Err(Error::DecryptionFailed(_))));
    }

    #[test]
    fn rejects_wrong_key() {
        let bytes = seal(&single(), b"secret");
        let result = open(&single(), bytes, CONTEXT);
        assert!(matches!(result, Err(Error::DecryptionFailed(_))));
    }

    #[test]
    fn decrypts_old_version_after_rotation() {
        let old = key();
        let new = key();
        let bytes = seal(&encryptor(vec![(1, old.clone())], 1), b"secret");

        let rotated = encryptor(vec![(1, old), (2, new)], 2);
        assert_eq!(
            open(&rotated, bytes, CONTEXT).unwrap().as_slice(),
            b"secret"
        );
        assert_eq!(seal(&rotated, b"secret")[0], 2);
    }

    #[test]
    fn rejects_unknown_version() {
        let mut bytes = seal(&single(), b"secret");
        bytes[0] = 9;
        let result = open(&single(), bytes, CONTEXT);
        assert!(matches!(result, Err(Error::UnknownKeyVersion(9))));
    }

    #[test]
    fn rejects_short_blobs() {
        let enc = single();
        let bytes = seal(&enc, b"");
        for len in 0..bytes.len() {
            let result = open(&enc, bytes[..len].to_vec(), CONTEXT);
            assert!(matches!(result, Err(Error::Malformed)), "length {len}");
        }
    }

    fn encoded(bytes: &[u8]) -> String {
        STANDARD.encode(bytes)
    }

    #[test]
    fn parses_keys() {
        let one = [1u8; KEY_SIZE];
        let two = [2u8; KEY_SIZE];
        let value = format!(" 1:{} , 2: {} ,", encoded(&one), encoded(&two));

        let keys = parse_keys(&value).unwrap();
        let keys: Vec<_> = keys.iter().map(|(v, k)| (*v, **k)).collect();
        assert_eq!(keys, vec![(1, one), (2, two)]);
    }

    #[test]
    fn parses_empty_value_as_no_keys() {
        assert!(parse_keys("").unwrap().is_empty());
        assert!(parse_keys(" , ").unwrap().is_empty());
    }

    #[test]
    fn rejects_invalid_key_entries() {
        let valid = encoded(&[0u8; KEY_SIZE]);
        let cases = [
            (valid.clone(), KeyringError::InvalidEntry(1)),
            (format!("x:{valid}"), KeyringError::InvalidVersion(1)),
            (format!("256:{valid}"), KeyringError::InvalidVersion(1)),
            (
                format!("1:{valid},-1:{valid}"),
                KeyringError::InvalidVersion(2),
            ),
            ("3:not base64!".to_string(), KeyringError::InvalidBase64(3)),
            (
                format!("4:{}", encoded(&[0u8; KEY_SIZE - 1])),
                KeyringError::InvalidKeyLength(4),
            ),
            (
                format!("5:{}", encoded(&[0u8; KEY_SIZE + 1])),
                KeyringError::InvalidKeyLength(5),
            ),
        ];

        for (value, expected) in cases {
            assert_eq!(parse_keys(&value).err(), Some(expected), "{value}");
        }
    }

    #[test]
    fn errors_never_contain_key_material() {
        let secret = encoded(&[0xAB; KEY_SIZE - 1]);
        let err = parse_keys(&format!("1:{secret}")).unwrap_err();
        assert!(!err.to_string().contains(&secret));
    }

    #[test]
    fn rejects_empty_keyring() {
        assert_eq!(
            Encryptor::new(Vec::new(), 1).err(),
            Some(KeyringError::Empty)
        );
    }

    #[test]
    fn rejects_duplicate_versions() {
        let result = Encryptor::new(vec![(1, key()), (1, key())], 1);
        assert_eq!(result.err(), Some(KeyringError::DuplicateVersion(1)));
    }

    #[test]
    fn rejects_missing_current_version() {
        let result = Encryptor::new(vec![(1, key())], 2);
        assert_eq!(result.err(), Some(KeyringError::MissingCurrentVersion(2)));
    }

    #[test]
    fn debug_hides_keys() {
        let enc = encryptor(vec![(2, key()), (1, key())], 2);
        assert_eq!(
            format!("{enc:?}"),
            "Encryptor { versions: [1, 2], current_version: 2 }"
        );
    }
}
