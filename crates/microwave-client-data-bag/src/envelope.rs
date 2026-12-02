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
    let encrypted = values.iter().filter(|value| looks_encrypted(value)).count();
    if encrypted == values.len() {
        ItemState::Encrypted
    } else if encrypted > 0 {
        ItemState::Mixed
    } else {
        ItemState::Plain
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_incomplete_future_or_mislabeled_envelopes() {
        let v3 = json!({
            "encrypted_data": "x", "iv": "y", "auth_tag": "z",
            "version": 3, "cipher": "aes-256-gcm"
        });
        assert!(looks_encrypted(&v3));

        let mut extra = v3.clone();
        extra["extra"] = json!(1);
        assert!(!looks_encrypted(&extra));

        let mut missing = v3.clone();
        missing.as_object_mut().unwrap().remove("auth_tag");
        assert!(!looks_encrypted(&missing));

        let mut future = v3.clone();
        future["version"] = json!(4);
        assert!(!looks_encrypted(&future));

        let v1_with_hmac = json!({
            "encrypted_data": "x", "iv": "y", "hmac": "z",
            "version": 1, "cipher": "aes-256-cbc"
        });
        assert!(!looks_encrypted(&v1_with_hmac));
    }

    #[test]
    fn distinguishes_plain_encrypted_and_mixed_items() {
        let mut plain = Map::new();
        plain.insert("id".into(), json!("x"));
        plain.insert("value".into(), json!("plain"));
        assert_eq!(item_state(&plain), ItemState::Plain);

        let mut encrypted = Map::new();
        encrypted.insert("id".into(), json!("x"));
        encrypted.insert(
            "value".into(),
            json!({
                "encrypted_data": "x", "iv": "y", "auth_tag": "z",
                "version": 3, "cipher": "aes-256-gcm"
            }),
        );
        assert_eq!(item_state(&encrypted), ItemState::Encrypted);

        let mut mixed = encrypted.clone();
        mixed.insert("other".into(), json!("plain"));
        assert_eq!(item_state(&mixed), ItemState::Mixed);

        let only_id = {
            let mut map = Map::new();
            map.insert("id".into(), json!("x"));
            map
        };
        assert_eq!(item_state(&only_id), ItemState::Plain);
    }
}
