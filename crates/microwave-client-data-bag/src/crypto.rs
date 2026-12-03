//! Chef-compatible v1/v2/v3 encryption and decryption.

use aes::Aes256;
use aes_gcm::aead::AeadInOut;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce, Tag};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::envelope::{item_state, ItemState};
use super::{DataBagError, Secret};

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncryptVersion {
    V1,
    V2,
    V3,
}

impl TryFrom<u64> for EncryptVersion {
    type Error = DataBagError;

    fn try_from(version: u64) -> Result<Self, Self::Error> {
        match version {
            1 => Ok(Self::V1),
            2 => Ok(Self::V2),
            3 => Ok(Self::V3),
            other => Err(DataBagError::UnsupportedVersion(other)),
        }
    }
}

impl From<EncryptVersion> for u64 {
    fn from(version: EncryptVersion) -> Self {
        match version {
            EncryptVersion::V1 => 1,
            EncryptVersion::V2 => 2,
            EncryptVersion::V3 => 3,
        }
    }
}

/// Encrypt every non-`id` value of a plaintext item.
pub fn encrypt_item(
    item: &Map<String, Value>,
    secret: &Secret,
    version: EncryptVersion,
) -> Result<Map<String, Value>, DataBagError> {
    match item_state(item) {
        ItemState::Encrypted => return Err(DataBagError::AlreadyEncrypted),
        ItemState::Mixed => return Err(DataBagError::MixedItem),
        ItemState::Plain => {}
    }
    let mut encrypted = Map::new();
    for (key, value) in item {
        if key == "id" {
            encrypted.insert(key.clone(), value.clone());
        } else {
            encrypted.insert(key.clone(), encrypt_value(value, secret, version)?);
        }
    }
    Ok(encrypted)
}

/// Encrypt one value into a Chef envelope with a fresh IV/nonce.
pub fn encrypt_value(
    value: &Value,
    secret: &Secret,
    version: EncryptVersion,
) -> Result<Value, DataBagError> {
    let length = match version {
        EncryptVersion::V1 | EncryptVersion::V2 => 16,
        EncryptVersion::V3 => 12,
    };
    let mut iv = vec![0u8; length];
    rand::rngs::OsRng.fill_bytes(&mut iv);
    encrypt_value_with_iv(value, secret, version, &iv)
}

fn encrypt_value_with_iv(
    value: &Value,
    secret: &Secret,
    version: EncryptVersion,
    iv: &[u8],
) -> Result<Value, DataBagError> {
    let plaintext = serde_json::to_vec(&json!({ "json_wrapper": value }))
        .map_err(|error| DataBagError::Encrypt(error.to_string()))?;
    match version {
        EncryptVersion::V1 | EncryptVersion::V2 => {
            let key = aes_key(secret);
            let cipher_iv = iv;
            let ciphertext = cbc::Encryptor::<Aes256>::new_from_slices(&key, cipher_iv)
                .map_err(|error| DataBagError::Encrypt(error.to_string()))?
                .encrypt_padded_vec::<Pkcs7>(&plaintext);
            let encoded = STANDARD.encode(&ciphertext);
            let mut envelope = json!({
                "encrypted_data": encoded,
                "iv": STANDARD.encode(cipher_iv),
                "version": u64::from(version),
                "cipher": "aes-256-cbc",
            });
            if version == EncryptVersion::V2 {
                envelope["hmac"] = json!(STANDARD.encode(hmac(secret, encoded.as_bytes())));
            }
            Ok(envelope)
        }
        EncryptVersion::V3 => {
            if iv.len() != 12 {
                return Err(DataBagError::Encrypt("GCM nonce must be 12 bytes".into()));
            }
            let key = aes_key(secret);
            let cipher = Aes256Gcm::new_from_slice(&key)
                .map_err(|error| DataBagError::Encrypt(error.to_string()))?;
            let nonce = Nonce::try_from(iv)
                .map_err(|_| DataBagError::Encrypt("GCM nonce must be 12 bytes".into()))?;
            let mut buffer = plaintext;
            let tag = cipher
                .encrypt_inout_detached(&nonce, b"", buffer.as_mut_slice().into())
                .map_err(|error| DataBagError::Encrypt(error.to_string()))?;
            Ok(json!({
                "encrypted_data": STANDARD.encode(&buffer),
                "iv": STANDARD.encode(iv),
                "auth_tag": STANDARD.encode(tag.as_slice()),
                "version": 3,
                "cipher": "aes-256-gcm",
            }))
        }
    }
}

fn hmac(secret: &Secret, message: &[u8]) -> [u8; 32] {
    let mut mac = <HmacSha256 as hmac::KeyInit>::new_from_slice(secret.bytes())
        .expect("HMAC accepts keys of any length");
    mac.update(message);
    mac.finalize().into_bytes().into()
}

/// Decrypt every non-`id` value of an encrypted item.
pub fn decrypt_item(
    item: &Map<String, Value>,
    secret: &Secret,
) -> Result<Map<String, Value>, DataBagError> {
    if item_state(item) != ItemState::Encrypted {
        return Err(DataBagError::NotEncrypted);
    }
    let mut plain = Map::new();
    for (key, value) in item {
        if key == "id" {
            plain.insert(key.clone(), value.clone());
        } else {
            let decrypted = decrypt_value(value, secret).map_err(|error| match error {
                DataBagError::Decrypt(message) => {
                    DataBagError::Decrypt(format!("{key}: {message}"))
                }
                other => other,
            })?;
            plain.insert(key.clone(), decrypted);
        }
    }
    Ok(plain)
}

/// Decrypt one Chef envelope.
pub fn decrypt_value(value: &Value, secret: &Secret) -> Result<Value, DataBagError> {
    let object = value
        .as_object()
        .ok_or_else(|| DataBagError::InvalidEnvelope("not an object".into()))?;
    let version = object
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| DataBagError::InvalidEnvelope("missing version".into()))?;
    let cipher = field(object, "cipher")?;
    match version {
        1 | 2 => {
            if cipher != "aes-256-cbc" {
                return Err(DataBagError::InvalidEnvelope(format!(
                    "unexpected cipher {cipher:?} for version {version}"
                )));
            }
            if version == 2 {
                verify_hmac(object, secret)?;
            }
            let iv = decode_b64(field(object, "iv")?)?;
            if iv.len() != 16 {
                return Err(DataBagError::InvalidEnvelope(
                    "CBC IV must be 16 bytes".into(),
                ));
            }
            let ciphertext = decode_b64(field(object, "encrypted_data")?)?;
            let key = aes_key(secret);
            let plaintext = cbc::Decryptor::<Aes256>::new_from_slices(&key, &iv)
                .map_err(|error| DataBagError::Decrypt(error.to_string()))?
                .decrypt_padded_vec::<Pkcs7>(&ciphertext)
                .map_err(|error| {
                    DataBagError::Decrypt(format!(
                        "invalid padding (the provided key is incorrect): {error}"
                    ))
                })?;
            unwrap_json(&plaintext)
        }
        3 => {
            if cipher != "aes-256-gcm" {
                return Err(DataBagError::InvalidEnvelope(format!(
                    "unexpected cipher {cipher:?} for version 3"
                )));
            }
            let nonce = decode_b64(field(object, "iv")?)?;
            if nonce.len() != 12 {
                return Err(DataBagError::InvalidEnvelope(
                    "GCM nonce must be 12 bytes".into(),
                ));
            }
            let tag = decode_b64(field(object, "auth_tag")?)?;
            if tag.len() != 16 {
                return Err(DataBagError::InvalidEnvelope(
                    "GCM tag must be 16 bytes".into(),
                ));
            }
            let mut plaintext = decode_b64(field(object, "encrypted_data")?)?;
            let key = aes_key(secret);
            let cipher = Aes256Gcm::new_from_slice(&key)
                .map_err(|error| DataBagError::Decrypt(error.to_string()))?;
            let nonce = Nonce::try_from(nonce.as_slice())
                .map_err(|_| DataBagError::InvalidEnvelope("GCM nonce must be 12 bytes".into()))?;
            let tag = Tag::try_from(tag.as_slice())
                .map_err(|_| DataBagError::InvalidEnvelope("GCM tag must be 16 bytes".into()))?;
            cipher
                .decrypt_inout_detached(&nonce, b"", plaintext.as_mut_slice().into(), &tag)
                .map_err(|_| {
                    DataBagError::Decrypt(
                        "invalid authentication tag (the key or the data is wrong)".into(),
                    )
                })?;
            unwrap_json(&plaintext)
        }
        other => Err(DataBagError::UnsupportedVersion(other)),
    }
}

fn verify_hmac(object: &Map<String, Value>, secret: &Secret) -> Result<(), DataBagError> {
    let stored = field(object, "encrypted_data")?;
    let expected = decode_b64(field(object, "hmac")?)?;
    let mut mac = <HmacSha256 as hmac::KeyInit>::new_from_slice(secret.bytes())
        .map_err(|error| DataBagError::Decrypt(error.to_string()))?;
    mac.update(stored.as_bytes());
    mac.verify_slice(&expected)
        .map_err(|_| DataBagError::Decrypt("invalid hmac (the provided key is incorrect)".into()))
}

fn aes_key(secret: &Secret) -> [u8; 32] {
    Sha256::digest(secret.bytes()).into()
}

fn unwrap_json(plaintext: &[u8]) -> Result<Value, DataBagError> {
    let value: Value = serde_json::from_slice(plaintext).map_err(|error| {
        DataBagError::Decrypt(format!(
            "invalid JSON (the provided key is incorrect): {error}"
        ))
    })?;
    value
        .get("json_wrapper")
        .cloned()
        .ok_or_else(|| DataBagError::Decrypt("missing json_wrapper".into()))
}

fn field<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str, DataBagError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| DataBagError::InvalidEnvelope(format!("missing {key}")))
}

fn decode_b64(text: &str) -> Result<Vec<u8>, DataBagError> {
    let cleaned: String = text
        .chars()
        .filter(|character| !character.is_ascii_whitespace())
        .collect();
    STANDARD
        .decode(cleaned)
        .map_err(|error| DataBagError::InvalidEnvelope(format!("invalid base64: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v3_fixed_nonce_matches_the_chef_fixture() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/encrypted-data-bags");
        let fixture: Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("v3-fixed.json")).unwrap())
                .unwrap();
        let expected = fixture["value"].as_object().unwrap();
        let secret = Secret::from_file(&root.join("secret-short.txt")).unwrap();

        let actual = encrypt_value_with_iv(
            &json!("hello"),
            &secret,
            EncryptVersion::V3,
            b"0123456789ab",
        )
        .unwrap();
        let actual = actual.as_object().unwrap();

        for field in ["encrypted_data", "iv", "auth_tag"] {
            let actual = decode_b64(actual[field].as_str().unwrap()).unwrap();
            let expected = decode_b64(expected[field].as_str().unwrap()).unwrap();
            assert_eq!(actual, expected, "{field}");
        }
    }
}
