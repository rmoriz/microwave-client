//! Encrypted data bag errors.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum DataBagError {
    #[error("could not read secret {path}: {source}")]
    SecretIo {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("the data bag secret is empty")]
    EmptySecret,
    #[error("invalid encrypted data bag value: {0}")]
    InvalidEnvelope(String),
    #[error("encrypted data bag format version {0} is not supported")]
    UnsupportedVersion(u64),
    #[error("could not decrypt the data bag value: {0}")]
    Decrypt(String),
    #[error("could not encrypt the data bag value: {0}")]
    Encrypt(String),
    #[error("the data bag item is already encrypted; decrypt it first")]
    AlreadyEncrypted,
    #[error("the data bag item mixes encrypted and plaintext values")]
    MixedItem,
    #[error("the data bag item is not encrypted")]
    NotEncrypted,
}
