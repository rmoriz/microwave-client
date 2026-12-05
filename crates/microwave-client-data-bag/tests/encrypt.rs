#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use microwave_client_data_bag::{
    decrypt_item, encrypt_item, item_state, DataBagError, EncryptVersion, ItemState, Secret,
};
use serde_json::{json, Map, Value};

fn plain() -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("id".into(), json!("sample"));
    map.insert("string".into(), json!("hello world"));
    map.insert("number".into(), json!(42));
    map.insert("array".into(), json!([1, "two", false]));
    map
}

fn secret() -> Secret {
    Secret::from_literal("supersekret_from_file").unwrap()
}

#[test]
fn round_trips_v1_v2_and_v3() {
    for version in [EncryptVersion::V1, EncryptVersion::V2, EncryptVersion::V3] {
        let encrypted = encrypt_item(&plain(), &secret(), version).unwrap();
        assert_eq!(item_state(&encrypted), ItemState::Encrypted);
        assert_eq!(decrypt_item(&encrypted, &secret()).unwrap(), plain());
    }
}

#[test]
fn refuses_to_double_encrypt() {
    let encrypted = encrypt_item(&plain(), &secret(), EncryptVersion::V3).unwrap();
    let error = encrypt_item(&encrypted, &secret(), EncryptVersion::V3).unwrap_err();
    assert!(matches!(error, DataBagError::AlreadyEncrypted));
}

#[test]
fn refuses_a_mixed_item() {
    let mut mixed = plain();
    mixed.insert(
        "encrypted".into(),
        encrypt_item(&plain(), &secret(), EncryptVersion::V3).unwrap()["string"].clone(),
    );
    let error = encrypt_item(&mixed, &secret(), EncryptVersion::V3).unwrap_err();
    assert!(matches!(error, DataBagError::MixedItem));
}

#[test]
fn v3_envelope_has_the_chef_shape() {
    let encrypted = encrypt_item(&plain(), &secret(), EncryptVersion::V3).unwrap();
    let value = encrypted["string"].as_object().unwrap();
    assert_eq!(value["version"], json!(3));
    assert_eq!(value["cipher"], json!("aes-256-gcm"));
    assert!(value.contains_key("encrypted_data"));
    assert!(value.contains_key("iv"));
    assert!(value.contains_key("auth_tag"));
    assert!(!value.contains_key("hmac"));
}
