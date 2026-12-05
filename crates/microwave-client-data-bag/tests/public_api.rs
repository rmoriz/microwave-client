#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::PathBuf;

use microwave_client_data_bag::{
    decrypt_value, encrypt_value, item_state, looks_encrypted, DataBagError, EncryptVersion,
    ItemState, Secret,
};
use serde_json::{json, Map, Value};

fn secret() -> Secret {
    Secret::from_literal("supersekret_from_file").unwrap()
}

#[test]
fn secret_files_are_stripped_like_ruby_and_debug_is_redacted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secret");
    std::fs::write(&path, b"\x00 \t inner-secret \r\n\x00").unwrap();

    let secret = Secret::from_file(&path).unwrap();
    assert!(
        !format!("{secret:?}").contains("inner-secret"),
        "{secret:?}"
    );
    assert_eq!(
        decrypt_value(
            &encrypt_value(&json!("x"), &secret, EncryptVersion::V3).unwrap(),
            &secret
        )
        .unwrap(),
        json!("x")
    );

    std::fs::write(&path, b" \n\x00").unwrap();
    assert!(matches!(
        Secret::from_file(&path),
        Err(DataBagError::EmptySecret)
    ));
    assert!(matches!(
        Secret::from_literal(""),
        Err(DataBagError::EmptySecret)
    ));
    assert!(matches!(
        Secret::from_file(&dir.path().join("missing")),
        Err(DataBagError::SecretIo { .. })
    ));
}

#[test]
fn encrypt_version_accepts_only_one_two_three() {
    assert_eq!(EncryptVersion::try_from(1u64).unwrap(), EncryptVersion::V1);
    assert_eq!(EncryptVersion::try_from(2u64).unwrap(), EncryptVersion::V2);
    assert_eq!(EncryptVersion::try_from(3u64).unwrap(), EncryptVersion::V3);
    for invalid in [0u64, 4, 99] {
        assert!(matches!(
            EncryptVersion::try_from(invalid),
            Err(DataBagError::UnsupportedVersion(_))
        ));
    }
}

#[test]
fn round_trips_every_json_shape_in_every_version() {
    let values = [
        Value::Null,
        json!(true),
        json!(42),
        json!("héllo \"quoted\" \n"),
        json!([1, "two", false, null]),
        json!({"nested": {"a": [1, 2, 3]}, "empty": {}}),
    ];
    for version in [EncryptVersion::V1, EncryptVersion::V2, EncryptVersion::V3] {
        for value in &values {
            let encrypted = encrypt_value(value, &secret(), version).unwrap();
            assert!(looks_encrypted(&encrypted), "{version:?}: {value}");
            assert_eq!(
                decrypt_value(&encrypted, &secret()).unwrap(),
                *value,
                "{version:?}: {value}"
            );
        }
    }
}

#[test]
fn envelope_shapes_are_chef_compatible() {
    let v1 = encrypt_value(&json!("x"), &secret(), EncryptVersion::V1).unwrap();
    let v1 = v1.as_object().unwrap();
    assert_eq!(v1["version"], json!(1));
    assert_eq!(v1["cipher"], json!("aes-256-cbc"));
    assert!(!v1.contains_key("hmac"));
    assert!(!v1.contains_key("auth_tag"));

    let v2 = encrypt_value(&json!("x"), &secret(), EncryptVersion::V2).unwrap();
    let v2 = v2.as_object().unwrap();
    assert_eq!(v2["version"], json!(2));
    assert!(v2.contains_key("hmac"));
    assert!(!v2.contains_key("auth_tag"));

    let v3 = encrypt_value(&json!("x"), &secret(), EncryptVersion::V3).unwrap();
    let v3 = v3.as_object().unwrap();
    assert_eq!(v3["version"], json!(3));
    assert!(v3.contains_key("auth_tag"));
    assert!(!v3.contains_key("hmac"));
}

#[test]
fn rejects_malformed_envelopes_with_actionable_errors() {
    for value in [
        json!({"encrypted_data": "x", "iv": "y", "auth_tag": "z", "version": 4, "cipher": "aes-256-gcm"}),
        json!({"encrypted_data": "x", "iv": "y", "auth_tag": "z", "version": 3, "cipher": "aes-256-cbc"}),
        json!({"encrypted_data": "%%%", "iv": "y", "auth_tag": "z", "version": 3, "cipher": "aes-256-gcm"}),
        json!({"encrypted_data": "x", "iv": "", "auth_tag": "", "version": 3, "cipher": "aes-256-gcm"}),
        json!({"encrypted_data": "x", "iv": "", "version": 2, "cipher": "aes-256-cbc"}),
        json!({"encrypted_data": "x", "iv": "", "version": 1, "cipher": "aes-256-cbc"}),
        json!("not an envelope"),
    ] {
        let error = decrypt_value(&value, &secret()).unwrap_err().to_string();
        assert!(!error.is_empty(), "{value}");
    }
}

#[test]
fn detection_requires_the_exact_chef_key_sets() {
    let v3 = encrypt_value(&json!("x"), &secret(), EncryptVersion::V3).unwrap();
    assert!(looks_encrypted(&v3));
    let mut extra = v3.clone();
    extra["extra"] = json!(1);
    assert!(!looks_encrypted(&extra));

    let mut item = Map::new();
    item.insert("id".into(), json!("x"));
    item.insert("value".into(), v3);
    assert_eq!(item_state(&item), ItemState::Encrypted);
    item.insert("plain".into(), json!("x"));
    assert_eq!(item_state(&item), ItemState::Mixed);
    item.remove("value");
    assert_eq!(item_state(&item), ItemState::Plain);
}

#[test]
fn a_secret_file_with_a_trailing_nul_still_decrypts_the_fixture() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/encrypted-data-bags");
    let raw: Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("v3-long-secret.json")).unwrap())
            .unwrap();
    let secret = Secret::from_file(&root.join("secret-long.txt")).unwrap();
    let plain = microwave_client_data_bag::decrypt_item(raw.as_object().unwrap(), &secret).unwrap();
    assert_eq!(plain["string"], json!("hello world"));
}
