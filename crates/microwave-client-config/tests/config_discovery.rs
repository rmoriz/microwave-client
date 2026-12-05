#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::Path;
use std::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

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

fn config_with_url(url: &str) -> String {
    format!("chef_server_url {url:?}\n")
}

fn resolve(locations: &Locations, overrides: &Overrides) -> Result<Config, String> {
    Config::resolve(locations, overrides).map_err(|error| error.to_string())
}

#[test]
fn explicit_config_wins_and_must_exist() {
    let dir = tempfile::tempdir().unwrap();
    let mut locations = locations(dir.path());
    write(
        &locations.home.join(".chef/credentials"),
        "[default]\nchef_server_url = \"https://credentials\"\n",
    );
    write(
        &locations.cwd.join("knife.rb"),
        &config_with_url("https://cwd"),
    );
    let explicit = dir.path().join("explicit.rb");
    write(&explicit, &config_with_url("https://explicit"));

    let overrides = Overrides {
        config_file: Some(explicit.clone()),
        ..Overrides::default()
    };
    let config = resolve(&locations, &overrides).unwrap();
    assert_eq!(config.chef_server_url.as_deref(), Some("https://explicit"));
    assert_eq!(config.config_file.as_deref(), Some(explicit.as_path()));

    locations.cwd = dir.path().join("other");
    std::fs::create_dir_all(&locations.cwd).unwrap();
    let overrides = Overrides {
        config_file: Some(dir.path().join("missing.rb")),
        ..Overrides::default()
    };
    let error = resolve(&locations, &overrides).unwrap_err();
    assert!(error.contains("missing.rb"), "{error}");
}

#[test]
fn discovery_order_is_knife_home_cwd_ancestor_then_home() {
    let dir = tempfile::tempdir().unwrap();
    let mut locations = locations(dir.path());
    let knife_home = dir.path().join("knife-home");
    std::fs::create_dir_all(&knife_home).unwrap();
    locations.knife_home = Some(knife_home.clone());
    std::fs::create_dir_all(&locations.cwd).unwrap();

    write(
        &knife_home.join("knife.rb"),
        &config_with_url("https://knife-home"),
    );
    write(
        &locations.cwd.join("config.rb"),
        &config_with_url("https://cwd"),
    );
    write(
        &dir.path().join("project/.chef/config.rb"),
        &config_with_url("https://ancestor"),
    );
    write(
        &locations.home.join(".chef/knife.rb"),
        &config_with_url("https://home"),
    );

    assert_eq!(
        resolve(&locations, &Overrides::default())
            .unwrap()
            .chef_server_url
            .as_deref(),
        Some("https://knife-home")
    );
    std::fs::remove_file(knife_home.join("knife.rb")).unwrap();
    assert_eq!(
        resolve(&locations, &Overrides::default())
            .unwrap()
            .chef_server_url
            .as_deref(),
        Some("https://cwd")
    );
    std::fs::remove_file(locations.cwd.join("config.rb")).unwrap();
    assert_eq!(
        resolve(&locations, &Overrides::default())
            .unwrap()
            .chef_server_url
            .as_deref(),
        Some("https://ancestor")
    );
    std::fs::remove_file(dir.path().join("project/.chef/config.rb")).unwrap();
    assert_eq!(
        resolve(&locations, &Overrides::default())
            .unwrap()
            .chef_server_url
            .as_deref(),
        Some("https://home")
    );
}

#[test]
fn config_file_overrides_credentials_and_cli_overrides_both() {
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();
    write(
        &locations.home.join(".chef/credentials"),
        "[default]\nchef_server_url = \"https://credentials\"\nnode_name = \"from-credentials\"\n",
    );
    write(
        &locations.cwd.join("knife.rb"),
        &config_with_url("https://file"),
    );

    let config = resolve(&locations, &Overrides::default()).unwrap();
    assert_eq!(config.chef_server_url.as_deref(), Some("https://file"));
    assert_eq!(config.node_name.as_deref(), Some("from-credentials"));

    let overrides = Overrides {
        server_url: Some("https://cli".into()),
        node_name: Some("from-cli".into()),
        ..Overrides::default()
    };
    let config = resolve(&locations, &overrides).unwrap();
    assert_eq!(config.chef_server_url.as_deref(), Some("https://cli"));
    assert_eq!(config.node_name.as_deref(), Some("from-cli"));
}

#[test]
fn defaults_fill_node_name_from_login_and_find_the_default_key() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();
    std::env::set_var("USER", "mwc-user");
    std::env::set_var("LOGNAME", "mwc-user");
    write(
        &locations.home.join(".chef/mwc-user.pem"),
        "-----BEGIN RSA PRIVATE KEY-----\n",
    );

    let config = resolve(&locations, &Overrides::default()).unwrap();
    assert_eq!(config.node_name.as_deref(), Some("mwc-user"));
    assert_eq!(
        config.client_key.as_deref(),
        Some(locations.home.join(".chef/mwc-user.pem").as_path())
    );
}

#[test]
fn user_pem_is_the_key_fallback() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();
    std::env::set_var("USER", "nobody-here");
    std::fs::remove_file(locations.home.join(".chef/nobody-here.pem")).ok();
    write(
        &locations.home.join(".chef/user.pem"),
        "-----BEGIN RSA PRIVATE KEY-----\n",
    );

    let config = resolve(&locations, &Overrides::default()).unwrap();
    assert_eq!(
        config.client_key.as_deref(),
        Some(locations.home.join(".chef/user.pem").as_path())
    );
}

#[test]
fn config_d_dir_files_apply_in_sorted_order() {
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();
    let dot_d = dir.path().join("config.d");
    write(&dot_d.join("10-a.rb"), &config_with_url("https://a"));
    write(&dot_d.join("20-b.rb"), &config_with_url("https://b"));
    write(
        &locations.home.join(".chef/knife.rb"),
        &format!("config_d_dir {:?}\n", dot_d.to_string_lossy()),
    );
    std::fs::write(dot_d.join("README"), "not ruby").unwrap();

    let config = resolve(&locations, &Overrides::default()).unwrap();
    assert_eq!(config.chef_server_url.as_deref(), Some("https://b"));
}

#[test]
fn local_mode_and_old_signing_versions_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();

    let overrides = Overrides {
        local_mode: true,
        ..Overrides::default()
    };
    let error = resolve(&locations, &overrides).unwrap_err();
    assert!(error.contains("local mode"), "{error}");

    let overrides = Overrides {
        config_options: vec![(
            "authentication_protocol_version".to_string(),
            serde_json::Value::String("1.1".into()),
        )],
        ..Overrides::default()
    };
    let error = resolve(&locations, &overrides).unwrap_err();
    assert!(error.contains("1.3"), "{error}");
}

#[test]
fn missing_username_does_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();

    let config = resolve(&locations, &Overrides::default()).unwrap();
    assert!(config.node_name.is_some());
}

#[test]
fn config_file_error_names_the_file_and_line() {
    let dir = tempfile::tempdir().unwrap();
    let mut locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();
    let config_file = locations.cwd.join("knife.rb");
    write(&config_file, "node_name \"x\"\nrequire \"json\"\n");

    let error = Config::resolve(&locations, &Overrides::default())
        .unwrap_err()
        .to_string();
    assert!(error.contains("knife.rb:2"), "{error}");

    // The explicit override path also reports the file:line.
    locations.credentials_file = None;
    let overrides = Overrides {
        config_file: Some(config_file),
        ..Overrides::default()
    };
    let error = Config::resolve(&locations, &overrides)
        .unwrap_err()
        .to_string();
    assert!(error.contains("knife.rb:2"), "{error}");
}

#[test]
fn a_relative_client_key_resolves_against_the_config_file_directory() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    // The classic layout: .chef/knife.rb next to admin.pem, invoked from below.
    let config_file = dir.path().join("project/.chef/knife.rb");
    write(&config_file, "client_key 'admin.pem'\n");
    let key = dir.path().join("project/.chef/admin.pem");
    write(&key, "-----BEGIN RSA PRIVATE KEY-----\n");

    let config = resolve(&locations, &Overrides::default()).unwrap();
    assert_eq!(config.config_file.as_deref(), Some(config_file.as_path()));
    assert_eq!(
        config.client_key.as_deref(),
        Some(key.as_path()),
        "resolved from cwd {}",
        locations.cwd.display()
    );
}

#[test]
fn a_key_next_to_the_config_file_wins_over_home() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let locations = locations(dir.path());
    std::fs::create_dir_all(&locations.cwd).unwrap();
    std::env::set_var("USER", "local-user");
    let config_file = locations.cwd.join("knife.rb");
    write(&config_file, &config_with_url("https://file"));
    let local_key = locations.cwd.join("local-user.pem");
    write(&local_key, "-----BEGIN RSA PRIVATE KEY-----\n");
    write(
        &locations.home.join(".chef/local-user.pem"),
        "-----BEGIN RSA PRIVATE KEY-----\n",
    );

    let config = resolve(&locations, &Overrides::default()).unwrap();
    assert_eq!(config.client_key.as_deref(), Some(local_key.as_path()));
}
