#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::{Path, PathBuf};

use microwave_client_config::credentials::{active_profile, load_credentials};
use microwave_client_config::{Config, Locations, SslVerifyMode};

fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn fixture() -> (tempfile::TempDir, Locations) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let cwd = dir.path().join("project");
    std::fs::create_dir_all(home.join(".chef")).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    let locations = Locations {
        home,
        cwd,
        knife_home: None,
        credentials_file: None,
        profile: None,
    };
    (dir, locations)
}

fn credentials_file(locations: &Locations) -> PathBuf {
    locations.home.join(".chef/credentials")
}

#[test]
fn profile_order_is_override_then_env_then_context_then_default() {
    let (_dir, mut locations) = fixture();
    write(
        &credentials_file(&locations),
        "[default]\nclient_name = \"d\"\n[ctx]\nclient_name = \"c\"\n[env]\nclient_name = \"e\"\n[flag]\nclient_name = \"f\"\n",
    );

    assert_eq!(active_profile(&locations, Some("flag")).unwrap(), "flag");
    locations.profile = Some("env".into());
    assert_eq!(active_profile(&locations, None).unwrap(), "env");
    locations.profile = None;
    write(&locations.home.join(".chef/context"), "ctx\n");
    assert_eq!(active_profile(&locations, None).unwrap(), "ctx");
    std::fs::remove_file(locations.home.join(".chef/context")).unwrap();
    assert_eq!(active_profile(&locations, None).unwrap(), "default");
}

#[test]
fn maps_client_name_key_paths_and_the_knife_subtable() {
    let (_dir, locations) = fixture();
    write(
        &credentials_file(&locations),
        r#"
[default]
client_name = "alice"
client_key = "alice.pem"
chef_server_url = "https://chef.example/organizations/acme"
ssl_verify_mode = "verify_none"
knife = { editor = "vim" }
"#,
    );

    let credentials = load_credentials(&locations, None).unwrap().unwrap();
    let mut config = Config::default();
    credentials.apply_to(&mut config).unwrap();

    assert_eq!(config.node_name.as_deref(), Some("alice"));
    assert_eq!(
        config.client_key.as_deref(),
        Some(locations.home.join(".chef/alice.pem").as_path())
    );
    assert_eq!(
        config.chef_server_url.as_deref(),
        Some("https://chef.example/organizations/acme")
    );
    assert_eq!(config.ssl_verify_mode, SslVerifyMode::VerifyNone);
    assert_eq!(
        config.knife.get("editor").and_then(|value| value.as_str()),
        Some("vim")
    );
    assert_eq!(config.profile.as_deref(), Some("default"));
}

#[test]
fn unknown_non_default_profile_errors_but_missing_default_is_ignored() {
    let (_dir, locations) = fixture();
    write(
        &credentials_file(&locations),
        "[work]\nclient_name = \"w\"\n",
    );

    let error = load_credentials(&locations, Some("nope")).unwrap_err();
    assert!(
        error.to_string().contains("nope") && error.to_string().contains("credentials"),
        "{error}"
    );

    let default = load_credentials(&locations, None).unwrap();
    assert!(default.is_none());
}

#[test]
fn inline_private_key_pem_goes_to_contents() {
    let (_dir, locations) = fixture();
    write(
        &credentials_file(&locations),
        "[default]\nclient_name = \"alice\"\nclient_key = \"\"\"-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----\"\"\"\n",
    );

    let credentials = load_credentials(&locations, None).unwrap().unwrap();
    let mut config = Config::default();
    credentials.apply_to(&mut config).unwrap();

    assert!(config.client_key.is_none());
    assert_eq!(
        config.client_key_contents.as_deref(),
        Some("-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----")
    );
}

#[test]
fn explicit_credentials_file_must_exist() {
    let (_dir, mut locations) = fixture();
    let missing = locations.home.join("missing-credentials");
    locations.credentials_file = Some(missing);

    let error = load_credentials(&locations, None).unwrap_err();
    assert!(error.to_string().contains("missing-credentials"), "{error}");
}

#[test]
fn malformed_toml_names_the_file() {
    let (_dir, locations) = fixture();
    write(
        &credentials_file(&locations),
        "[default\nclient_name = \"x\"\n",
    );

    let error = load_credentials(&locations, None).unwrap_err();
    assert!(
        error.to_string().contains("credentials"),
        "error names the file: {error}"
    );
}

#[test]
fn both_client_name_and_node_name_is_an_error() {
    let (_dir, locations) = fixture();
    write(
        &credentials_file(&locations),
        "[default]\nclient_name = \"a\"\nnode_name = \"b\"\n",
    );

    let credentials = load_credentials(&locations, None).unwrap().unwrap();
    let error = credentials.apply_to(&mut Config::default()).unwrap_err();
    assert!(error.to_string().contains("client_name"), "{error}");
}
