//! Encrypted item detection, matching Chef's exact-key-set rules.

use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemState {
    Plain,
    Encrypted,
    Mixed,
}

/// True when a value is a complete v1, v2 or v3 envelope.
pub fn looks_encrypted(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    let expected: &[&str] = match object.get("version").and_then(Value::as_u64) {
        Some(1) => &["cipher", "encrypted_data", "iv", "version"],
        Some(2) => &["cipher", "encrypted_data", "hmac", "iv", "version"],
        Some(3) => &["auth_tag", "cipher", "encrypted_data", "iv", "version"],
        _ => return false,
    };
    keys.as_slice() == expected
}

/// Classify a data bag item by its non-`id` values.
pub fn item_state(item: &Map<String, Value>) -> ItemState {
    let values: Vec<&Value> = item
        .iter()
        .filter(|(key, _)| key.as_str() != "id")
        .map(|(_, value)| value)
        .collect();
    if values.is_empty() {
        return ItemState::Plain;
    }
    let encrypted = values
        .iter()
        .filter(|value| looks_encrypted(value))
        .count();
    if encrypted == values.len() {
        ItemState::Encrypted
    } else if encrypted > 0 {
        ItemState::Mixed
    } else {
        ItemState::Plain
    }
}

/// True when at least one non-`id` value looks like an envelope.
pub fn has_envelope_values(item: &Map<String, Value>) -> bool {
    item.iter()
        .any(|(key, value)| key.as_str() != "id" && looks_encrypted(value))
}
