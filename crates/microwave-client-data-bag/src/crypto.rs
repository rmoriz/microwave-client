//! Chef-compatible v1/v2/v3 encryption and decryption.

use aes::Aes256;
use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce, Tag};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockDecryptMut, KeyIvInit};
use hmac::{Hmac, Mac};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::envelope::{item_state, ItemState};
use super::{DataBagError, Secret};

type HmacSha256 = Hmac<Sha256>;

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
            plain.insert(key.clone(), decrypt_value(value, secret)?);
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
                return Err(DataBagError::InvalidEnvelope("CBC IV must be 16 bytes".into()));
            }
            let ciphertext = decode_b64(field(object, "encrypted_data")?)?;
            let key = aes_key(secret);
            let plaintext = cbc::Decryptor::<Aes256>::new_from_slices(&key, &iv)
                .map_err(|error| DataBagError::Decrypt(error.to_string()))?
                .decrypt_padded_vec_mut::<Pkcs7>(&ciphertext)
                .map_err(|error| DataBagError::Decrypt(format!("invalid padding: {error}")))?;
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
            cipher
                .decrypt_in_place_detached(
                    Nonce::from_slice(&nonce),
                    b"",
                    &mut plaintext,
                    Tag::from_slice(&tag),
                )
                .map_err(|_| DataBagError::Decrypt("invalid authentication tag".into()))?;
            unwrap_json(&plaintext)
        }
        other => Err(DataBagError::UnsupportedVersion(other)),
    }
}

fn verify_hmac(object: &Map<String, Value>, secret: &Secret) -> Result<(), DataBagError> {
    let stored = field(object, "encrypted_data")?;
    let expected = decode_b64(field(object, "hmac")?)?;
    let mut mac = <HmacSha256 as Mac>::new_from_slice(secret.bytes())
        .map_err(|error| DataBagError::Decrypt(error.to_string()))?;
    mac.update(stored.as_bytes());
    mac.verify_slice(&expected)
        .map_err(|_| DataBagError::Decrypt("invalid hmac".into()))
}

fn aes_key(secret: &Secret) -> [u8; 32] {
    Sha256::digest(secret.bytes()).into()
}

fn unwrap_json(plaintext: &[u8]) -> Result<Value, DataBagError> {
    let value: Value = serde_json::from_slice(plaintext)
        .map_err(|error| DataBagError::Decrypt(format!("invalid JSON: {error}")))?;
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
