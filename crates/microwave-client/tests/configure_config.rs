#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;

fn mwc(home: &Path) -> Command {
    std::fs::create_dir_all(home).unwrap();
    let mut command = Command::cargo_bin("mwc").unwrap();
    command
        .env("HOME", home)
        .current_dir(home)
        .env_remove("CHEF_PROFILE")
        .env_remove("CHEF_CREDENTIALS_FILE")
        .env_remove("KNIFE_HOME");
    command
}

#[test]
fn configure_writes_the_default_credentials_profile() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();

    mwc(&home)
        .arg("configure")
        .write_stdin(
            "https://chef.example/organizations/acme\nalice\n/home/alice/.chef/alice.pem\n",
        )
        .assert()
        .code(0)
        .stdout(predicate::str::contains("configuration file written"));

    let credentials = std::fs::read_to_string(home.join(".chef/credentials")).unwrap();
    assert_eq!(
        credentials,
        "[default]\nclient_name     = 'alice'\nclient_key       = '/home/alice/.chef/alice.pem'\nchef_server_url  = 'https://chef.example/organizations/acme'\n"
    );
}

#[test]
fn configure_refuses_to_overwrite_without_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join(".chef")).unwrap();
    let path = home.join(".chef/credentials");
    std::fs::write(&path, "[default]\nclient_name = 'old'\n").unwrap();

    mwc(&home)
        .arg("configure")
        .write_stdin("https://new.example/organizations/acme\nnew\n/new.pem\nn\n")
        .assert()
        .code(1);

    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "[default]\nclient_name = 'old'\n"
    );
}

#[test]
fn config_use_writes_context_and_unknown_profile_errors() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join(".chef")).unwrap();
    std::fs::write(
        home.join(".chef/credentials"),
        "[default]\nclient_name = \"d\"\n[work]\nclient_name = \"w\"\n",
    )
    .unwrap();

    mwc(&home)
        .args(["config", "use", "work"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Set default profile to work"));
    assert_eq!(
        std::fs::read_to_string(home.join(".chef/context")).unwrap(),
        "work\n"
    );

    mwc(&home)
        .args(["config", "use", "nope"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("nope"));

    mwc(&home)
        .args(["config", "use"])
        .assert()
        .code(0)
        .stdout("work\n");
}

#[test]
fn config_list_marks_the_active_profile() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join(".chef")).unwrap();
    std::fs::write(
        home.join(".chef/credentials"),
        "[default]\nclient_name = \"d\"\nchef_server_url = \"https://default\"\n[work]\nclient_name = \"w\"\nchef_server_url = \"https://work\"\n",
    )
    .unwrap();

    mwc(&home).args(["config", "list"]).assert().code(0).stdout(
        predicate::str::contains("Profile")
            .and(predicate::str::contains("*default"))
            .and(predicate::str::contains("work")),
    );
}

#[test]
fn config_show_and_get_render_the_effective_config() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let config = dir.path().join("knife.rb");
    std::fs::write(
        &config,
        "node_name \"alice\"\nchef_server_url \"https://chef.example/organizations/acme\"\nchef_repo_path \"/srv/repo\"\n",
    )
    .unwrap();

    let output = mwc(&home)
        .args([
            "-c",
            config.to_str().unwrap(),
            "config",
            "show",
            "-F",
            "json",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["node_name"], "alice");
    assert_eq!(value["chef_repo_path"], "/srv/repo");
    assert_eq!(
        value["chef_server_url"],
        "https://chef.example/organizations/acme"
    );

    mwc(&home)
        .args([
            "-c",
            config.to_str().unwrap(),
            "config",
            "show",
            "chef_server_url",
        ])
        .assert()
        .code(0)
        .stdout("chef_server_url: https://chef.example/organizations/acme\n");

    mwc(&home)
        .args([
            "-c",
            config.to_str().unwrap(),
            "config",
            "show",
            "node_name",
            "-r",
        ])
        .assert()
        .code(0)
        .stdout("alice\n");

    mwc(&home)
        .args([
            "-c",
            config.to_str().unwrap(),
            "config",
            "get",
            "-F",
            "json",
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("\"node_name\": \"alice\""));
}

#[test]
fn configure_defaults_accepts_flags_without_reading_stdin() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();

    mwc(&home)
        .args([
            "-s",
            "https://chef.example/organizations/acme",
            "-u",
            "alice",
            "-k",
            "/keys/alice.pem",
            "configure",
            "--defaults",
        ])
        .assert()
        .code(0);

    let credentials = std::fs::read_to_string(home.join(".chef/credentials")).unwrap();
    assert!(
        credentials.contains("client_name     = 'alice'"),
        "{credentials}"
    );
    assert!(
        credentials.contains("client_key       = '/keys/alice.pem'"),
        "{credentials}"
    );
    assert!(
        credentials.contains("chef_server_url  = 'https://chef.example/organizations/acme'"),
        "{credentials}"
    );
}
