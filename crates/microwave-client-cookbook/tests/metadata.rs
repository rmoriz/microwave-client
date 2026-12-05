#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::{Path, PathBuf};

use microwave_client_cookbook::{load_metadata, Metadata};

fn cookbook(name: &str, metadata: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("mwc-metadata-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("metadata.json"), metadata).unwrap();
    base
}

fn load(name: &str, metadata: &str) -> Result<Metadata, String> {
    let dir = cookbook(name, metadata);
    let result = load_metadata(&dir).map_err(|error| error.to_string());
    let _ = std::fs::remove_dir_all(&dir);
    result
}

#[test]
fn accepts_one_two_and_three_component_versions() {
    for version in ["1", "1.2", "1.2.3"] {
        let metadata = load(
            "versions",
            &format!(r#"{{"name":"x","version":"{version}"}}"#),
        )
        .unwrap();
        assert_eq!(metadata.version, version);
    }
}

#[test]
fn rejects_invalid_versions() {
    for version in ["", "1.", "1.2.3.4", "1.a", "v1.2.3"] {
        let error = load(
            "bad-version",
            &format!(r#"{{"name":"x","version":"{version}"}}"#),
        )
        .unwrap_err();
        assert!(error.contains("version"), "{version}: {error}");
    }
}

#[test]
fn falls_back_to_the_directory_name_and_rejects_bad_names() {
    let dir = cookbook("fallback", r#"{"version":"1.0.0"}"#);
    let metadata = load_metadata(&dir).unwrap();
    assert_eq!(metadata.name, dir.file_name().unwrap().to_str().unwrap());
    let _ = std::fs::remove_dir_all(&dir);

    for metadata in [
        r#"{"name":42,"version":"1.0.0"}"#,
        r#"{"name":"bad name","version":"1.0.0"}"#,
    ] {
        assert!(load("bad-name", metadata).is_err(), "{metadata}");
    }

    let empty = load("empty-name", r#"{"name":"","version":"1.0.0"}"#).unwrap();
    assert!(empty.name.ends_with("empty-name"), "{}", empty.name);
}

#[test]
fn rejects_invalid_json_and_non_objects() {
    assert!(load("bad-json", "{").is_err());
    assert!(load("array", "[]").is_err());
}

#[test]
fn dependencies_accept_null_strings_and_nothing() {
    let metadata = load(
        "deps",
        r#"{"name":"x","version":"1.0.0","dependencies":{"a":null,"b":">= 2.0.0"}}"#,
    )
    .unwrap();
    assert_eq!(metadata.dependencies.get("a").unwrap(), ">= 0.0.0");
    assert_eq!(metadata.dependencies.get("b").unwrap(), ">= 2.0.0");

    let metadata = load("no-deps", r#"{"name":"x","version":"1.0.0"}"#).unwrap();
    assert!(metadata.dependencies.is_empty());
}

#[test]
fn dependencies_reject_non_string_values_and_non_objects() {
    for dependencies in [r#""nope""#, r#"{"a":42}"#] {
        let error = load(
            "bad-deps",
            &format!(r#"{{"name":"x","version":"1.0.0","dependencies":{dependencies}}}"#),
        )
        .unwrap_err();
        assert!(error.contains("dependenc"), "{dependencies}: {error}");
    }
}

#[test]
fn validate_path_rejects_escapes() {
    let root = Path::new("/tmp/cookbook");
    assert!(microwave_client_cookbook::metadata::validate_path(
        root,
        &root.join("recipes/default.rb")
    )
    .is_ok());
    assert!(
        microwave_client_cookbook::metadata::validate_path(root, Path::new("/tmp/other/file"))
            .is_err()
    );
}
