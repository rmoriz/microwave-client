//! RSA private-key loading and public-key helpers.

use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey, EncodeRsaPublicKey};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePublicKey, LineEnding};
use rsa::traits::PublicKeyParts;
use rsa::PrivateKey;
use sha1::{Digest, Sha1};

/// Minimum RSA key size accepted for signing.
pub const MIN_KEY_BITS: u32 = 2048;

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error("encrypted private keys are not supported; decrypt the key first")]
    Encrypted,
    #[error("unsupported private key format")]
    Unsupported,
    #[error("invalid private key: {0}")]
    Invalid(String),
    #[error("RSA key must be at least {MIN_KEY_BITS} bits, got {0}")]
    TooSmall(u32),
}

/// Load an unencrypted PKCS#1 or PKCS#8 PEM private key.
pub fn load_private_key(pem: &str) -> Result<PrivateKey, KeyError> {
    let pem = pem.trim();
    if pem.contains("ENCRYPTED PRIVATE KEY") {
        return Err(KeyError::Encrypted);
    }
    let key = if pem.contains("BEGIN RSA PRIVATE KEY") {
        PrivateKey::from_pkcs1_pem(pem).map_err(|error| KeyError::Invalid(error.to_string()))?
    } else if pem.contains("BEGIN PRIVATE KEY") {
        PrivateKey::from_pkcs8_pem(pem).map_err(|error| KeyError::Invalid(error.to_string()))?
    } else {
        return Err(KeyError::Unsupported);
    };

    let bits = key.n().bit_width();
    if bits < MIN_KEY_BITS {
        return Err(KeyError::TooSmall(bits));
    }
    Ok(key)
}

/// The public key as a PKCS#8/SPKI PEM document.
pub fn public_pem(key: &PrivateKey) -> Result<String, KeyError> {
    key.to_public_key()
        .to_public_key_pem(LineEnding::LF)
        .map_err(|error| KeyError::Invalid(error.to_string()))
}

/// Chef's key fingerprint: lowercase SHA-1 of the PKCS#1 DER public key,
/// colon-separated.
pub fn fingerprint(key: &PrivateKey) -> Result<String, KeyError> {
    fingerprint_der(&key.to_public_key())
}

/// Fingerprint a PEM public key (or a private key's public part).
pub fn fingerprint_public_pem(pem: &str) -> Result<String, KeyError> {
    let public = parse_public_key_pem(pem)?;
    fingerprint_der(&public)
}

fn fingerprint_der(public: &rsa::PublicKey) -> Result<String, KeyError> {
    let der = public
        .to_pkcs1_der()
        .map_err(|error| KeyError::Invalid(error.to_string()))?;
    let digest = Sha1::digest(der.as_bytes());
    Ok(digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(":"))
}

fn parse_public_key_pem(pem: &str) -> Result<rsa::PublicKey, KeyError> {
    let pem = pem.trim();
    if pem.contains("BEGIN RSA PUBLIC KEY") {
        rsa::PublicKey::from_pkcs1_pem(pem).map_err(|error| KeyError::Invalid(error.to_string()))
    } else if pem.contains("BEGIN PUBLIC KEY") {
        rsa::PublicKey::from_public_key_pem(pem)
            .map_err(|error| KeyError::Invalid(error.to_string()))
    } else if pem.contains("PRIVATE KEY") {
        load_private_key(pem).map(|key| key.to_public_key())
    } else {
        Err(KeyError::Unsupported)
    }
}
