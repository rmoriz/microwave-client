#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::PathBuf;

use microwave_client_data_bag::{decrypt_item, item_state, ItemState, Secret};
use serde_json::{json, Value};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/encrypted-data-bags")
        .join(name)
}

fn load(name: &str) -> (serde_json::Map<String, Value>, Secret) {
    let raw: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture(name)).unwrap()).unwrap();
    let secret = Secret::from_file(&fixture("secret-short.txt")).unwrap();
    (raw.as_object().unwrap().clone(), secret)
}

#[test]
fn decrypts_v1_v2_and_v3_fixtures() {
    for name in ["v1.json", "v2.json", "v3.json"] {
        let (raw, secret) = load(name);
        assert_eq!(item_state(&raw), ItemState::Encrypted, "{name}");
        let plain = decrypt_item(&raw, &secret).unwrap();
        assert_eq!(plain["id"], json!("sample"), "{name}");
        assert_eq!(plain["string"], json!("hello world"), "{name}");
        assert_eq!(plain["number"], json!(42), "{name}");
        assert_eq!(plain["boolean"], json!(true), "{name}");
        assert_eq!(plain["nothing"], Value::Null, "{name}");
        assert_eq!(plain["array"], json!([1, "two", false]), "{name}");
        assert_eq!(plain["nested"], json!({"a": 1, "b": ["c"]}), "{name}");
    }
}

#[test]
fn decrypts_a_long_binary_secret() {
    let raw: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("v3-long-secret.json")).unwrap())
            .unwrap();
    let secret = Secret::from_file(&fixture("secret-long.txt")).unwrap();
    let plain = decrypt_item(raw.as_object().unwrap(), &secret).unwrap();
    assert_eq!(plain["string"], json!("hello world"));
}

#[test]
fn detects_a_v0_string_as_plaintext() {
    let raw: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("v0.json")).unwrap()).unwrap();
    assert_eq!(item_state(raw.as_object().unwrap()), ItemState::Plain);
}

#[test]
fn decryption_errors_name_the_value_and_the_likely_cause() {
    let (mut raw, _) = load("v2.json");
    raw.retain(|key, _| key == "id" || key == "string");
    let wrong = Secret::from_literal("wrong-secret").unwrap();
    let error = decrypt_item(&raw, &wrong).unwrap_err().to_string();
    assert!(error.contains("string"), "{error}");
    assert!(error.contains("key"), "{error}");
}

#[test]
fn a_tampered_v2_hmac_and_v3_tag_fail() {
    for name in ["tampered-v2.json", "tampered-v3.json"] {
        let (raw, secret) = load(name);
        let error = decrypt_item(&raw, &secret).unwrap_err().to_string();
        assert!(error.contains("decrypt"), "{name}: {error}");
    }
}
