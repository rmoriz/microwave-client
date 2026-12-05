#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::{Path, PathBuf};

use microwave_client_config::{Config, Locations, Overrides};

fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

fn locations(root: &Path) -> Locations {
    Locations {
        home: root.join("home"),
        cwd: root.join("project/sub"),
        knife_home: None,
        credentials_file: None,
        profile: None,
    }
}

fn resolve(locations: &Locations, overrides: &Overrides) -> Result<Config, String> {
    Config::resolve(locations, overrides).map_err(|error| error.to_string())
}

#[expect(
    clippy::too_many_lines,
    reason = "one fixture exercises every typed TOML key and convenience table"
)]
#[test]
fn project_toml_applies_typed_keys_and_convenience_tables() {
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();
    write(
        &dir.path().join("project/.microwave/client.toml"),
        r#"
node_name = "alice"
chef_server_url = "https://project.example/organizations/acme"
client_key = "keys/alice.pem"
cookbook_path = ["cookbooks", "/srv/cookbooks"]
editor = "vim"
ssl_verify_mode = "verify_none"
api_version = 2

[knife]
log_level = "warn"

[bastion]
host = "bastion.example.net"
user = "alice"
network = "corp"
local_port = 4443
auto_start = false
timeout = 120

[http]
no_proxy = "localhost,127.0.0.1"
"#,
    );

    let config = resolve(&locations, &Overrides::default()).unwrap();
    assert_eq!(config.node_name.as_deref(), Some("alice"));
    assert_eq!(
        config.chef_server_url.as_deref(),
        Some("https://project.example/organizations/acme")
    );
    assert_eq!(
        config.client_key.as_deref(),
        Some(dir.path().join("project/keys/alice.pem").as_path())
    );
    assert_eq!(
        config.cookbook_path,
        vec![
            dir.path().join("project/cookbooks"),
            PathBuf::from("/srv/cookbooks")
        ]
    );
    assert_eq!(config.editor.as_deref(), Some("vim"));
    assert_eq!(
        config.ssl_verify_mode,
        microwave_client_config::SslVerifyMode::VerifyNone
    );
    assert_eq!(config.api_version, "2");
    assert_eq!(
        config
            .knife
            .get("log_level")
            .and_then(|value| value.as_str()),
        Some("warn")
    );
    assert_eq!(
        config
            .knife
            .get("bastion_host")
            .and_then(|value| value.as_str()),
        Some("bastion.example.net")
    );
    assert_eq!(
        config
            .knife
            .get("bastion_user")
            .and_then(|value| value.as_str()),
        Some("alice")
    );
    assert_eq!(
        config
            .knife
            .get("bastion_network")
            .and_then(|value| value.as_str()),
        Some("corp")
    );
    assert_eq!(
        config
            .knife
            .get("bastion_local_port")
            .and_then(serde_json::value::Value::as_u64),
        Some(4443)
    );
    assert_eq!(
        config
            .knife
            .get("bastion_auto_start")
            .and_then(serde_json::value::Value::as_bool),
        Some(false)
    );
    assert_eq!(
        config
            .knife
            .get("bastion_timeout")
            .and_then(serde_json::value::Value::as_u64),
        Some(120)
    );
    assert_eq!(
        config
            .extra
            .get("no_proxy")
            .and_then(|value| value.as_str()),
        Some("localhost,127.0.0.1")
    );
}

#[test]
fn the_nearest_project_file_wins_over_home() {
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();
    write(
        &locations.home.join(".microwave/client.toml"),
        "chef_server_url = \"https://home.example\"\n",
    );
    write(
        &dir.path().join("project/.microwave/client.toml"),
        "chef_server_url = \"https://project.example\"\n",
    );

    let config = resolve(&locations, &Overrides::default()).unwrap();
    assert_eq!(
        config.chef_server_url.as_deref(),
        Some("https://project.example")
    );

    std::fs::remove_file(dir.path().join("project/.microwave/client.toml")).unwrap();
    let config = resolve(&locations, &Overrides::default()).unwrap();
    assert_eq!(
        config.chef_server_url.as_deref(),
        Some("https://home.example")
    );
}

#[test]
fn every_ancestor_file_applies_and_the_nearest_wins() {
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();
    write(
        &dir.path().join("project/.microwave/client.toml"),
        r#"
node_name = "outer"
chef_server_url = "https://outer.example"

[knife]
log_level = "debug"
"#,
    );
    write(
        &dir.path().join("project/sub/.microwave/client.toml"),
        "node_name = \"inner\"\nchef_server_url = \"https://inner.example\"\n",
    );

    let config = resolve(&locations, &Overrides::default()).unwrap();
    assert_eq!(config.node_name.as_deref(), Some("inner"));
    assert_eq!(
        config.chef_server_url.as_deref(),
        Some("https://inner.example")
    );
    assert_eq!(
        config
            .knife
            .get("log_level")
            .and_then(|value| value.as_str()),
        Some("debug")
    );
}

#[test]
fn toml_wins_over_knife_rb_and_cli_wins_over_toml() {
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();
    write(
        &locations.home.join(".chef/credentials"),
        "[default]\nchef_server_url = \"https://credentials.example\"\n",
    );
    write(
        &dir.path().join("project/knife.rb"),
        "chef_server_url \"https://knife-rb.example\"\n",
    );
    write(
        &locations.home.join(".microwave/client.toml"),
        "chef_server_url = \"https://toml.example\"\n",
    );

    let config = resolve(&locations, &Overrides::default()).unwrap();
    assert_eq!(
        config.chef_server_url.as_deref(),
        Some("https://toml.example")
    );

    let config = resolve(
        &locations,
        &Overrides {
            server_url: Some("https://cli.example".into()),
            ..Overrides::default()
        },
    )
    .unwrap();
    assert_eq!(
        config.chef_server_url.as_deref(),
        Some("https://cli.example")
    );
}

#[test]
fn malformed_toml_names_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();
    write(
        &locations.home.join(".microwave/client.toml"),
        "node_name = \"alice\"\n[bastion\n",
    );

    let error = resolve(&locations, &Overrides::default()).unwrap_err();
    assert!(error.contains("client.toml"), "{error}");
}
