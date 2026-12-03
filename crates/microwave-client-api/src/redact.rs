//! Secret redaction for request logging and echoed objects.

use serde_json::Value;

/// Object keys whose values must never reach a log or an echoed response.
const SECRET_KEYS: &[&str] = &["password", "private_key", "chef_key"];

/// Remove secrets from `value` in place.
///
/// Drops `password`, `private_key` and whole `chef_key` payloads at any depth,
/// including inside arrays. Other fields are preserved.
pub fn redact_secrets(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|key, _| !SECRET_KEYS.contains(&key.as_str()));
            for nested in map.values_mut() {
                redact_secrets(nested);
            }
        }
        Value::Array(values) => {
            for nested in values {
                redact_secrets(nested);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::redact_secrets;

    #[test]
    fn top_level_secrets_are_removed() {
        let mut value = json!({
            "username": "bob",
            "password": "s3cret",
            "private_key": "-----BEGIN RSA PRIVATE KEY-----"
        });

        redact_secrets(&mut value);

        assert_eq!(value, json!({"username": "bob"}));
    }

    #[test]
    fn nested_and_array_secrets_are_removed() {
        let mut value = json!({
            "name": "bob",
            "chef_key": {"name": "default", "private_key": "pem"},
            "items": [
                {"password": "one", "value": 1},
                {"nested": {"private_key": "two"}, "value": 2}
            ]
        });

        redact_secrets(&mut value);

        assert_eq!(
            value,
            json!({
                "name": "bob",
                "items": [
                    {"value": 1},
                    {"nested": {}, "value": 2}
                ]
            })
        );
    }

    #[test]
    fn unrelated_and_non_object_values_are_unchanged() {
        let mut value = json!(["plain", 1, true, null]);
        redact_secrets(&mut value);
        assert_eq!(value, json!(["plain", 1, true, null]));
    }
}
