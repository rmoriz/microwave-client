use microwave_client_config::{Config, ConfigError};

#[test]
fn derives_the_root_from_the_organization_url() {
    for (url, root) in [
        (
            "https://chef.example/organizations/acme",
            "https://chef.example",
        ),
        (
            "https://chef.example:8443/chef/organizations/acme/",
            "https://chef.example:8443/chef",
        ),
        ("https://chef.example", "https://chef.example"),
        ("https://chef.example/", "https://chef.example"),
    ] {
        let config = Config {
            chef_server_url: Some(url.into()),
            ..Config::default()
        };
        assert_eq!(config.chef_server_root().unwrap(), root, "{url}");
    }
}

#[test]
fn cuts_at_the_last_organization_segment() {
    let config = Config {
        chef_server_url: Some("https://chef.example/organizations/a/organizations/b".into()),
        ..Config::default()
    };
    assert_eq!(
        config.chef_server_root().unwrap(),
        "https://chef.example/organizations/a"
    );
}

#[test]
fn an_explicit_root_wins() {
    let mut config = Config {
        chef_server_url: Some("https://chef.example/organizations/acme".into()),
        ..Config::default()
    };
    config.knife.insert(
        "chef_server_root".into(),
        serde_json::json!("https://root.example/chef"),
    );
    assert_eq!(
        config.chef_server_root().unwrap(),
        "https://root.example/chef"
    );
}

#[test]
fn an_explicit_root_in_extra_also_wins() {
    let mut config = Config {
        chef_server_url: Some("https://chef.example/organizations/acme".into()),
        ..Config::default()
    };
    config.extra.insert(
        "chef_server_root".into(),
        serde_json::json!("https://extra.example/chef"),
    );
    assert_eq!(
        config.chef_server_root().unwrap(),
        "https://extra.example/chef"
    );
}

#[test]
fn an_empty_explicit_root_falls_back_to_the_url() {
    let mut config = Config {
        chef_server_url: Some("https://chef.example/organizations/acme".into()),
        ..Config::default()
    };
    config
        .knife
        .insert("chef_server_root".into(), serde_json::json!(""));
    assert_eq!(config.chef_server_root().unwrap(), "https://chef.example");
}

#[test]
fn a_non_string_explicit_root_is_invalid() {
    let mut config = Config {
        chef_server_url: Some("https://chef.example/organizations/acme".into()),
        ..Config::default()
    };
    config
        .knife
        .insert("chef_server_root".into(), serde_json::json!(42));

    let error = config.chef_server_root().unwrap_err();
    assert!(
        matches!(&error, ConfigError::InvalidValue { key, .. } if key == "chef_server_root"),
        "{error}"
    );
}

#[test]
fn a_missing_server_url_is_unsupported() {
    let error = Config::default().chef_server_root().unwrap_err();
    assert!(
        matches!(&error, ConfigError::Unsupported(message) if message == "chef_server_url is not configured"),
        "{error}"
    );
}
