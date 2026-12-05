#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY_PEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/key.pem"
));

fn setup(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let key = dir.join("pivotal.pem");
    std::fs::write(&key, KEY_PEM).unwrap();
    (dir.join("home"), key)
}

fn mwc(server: &MockServer, home: &Path, key: &Path) -> Command {
    std::fs::create_dir_all(home).unwrap();
    let mut command = Command::cargo_bin("mwc").unwrap();
    command
        .env("HOME", home)
        .current_dir(home)
        .env_remove("CHEF_PROFILE")
        .env_remove("CHEF_CREDENTIALS_FILE")
        .env_remove("KNIFE_HOME")
        .args([
            "-s",
            &format!("{}/organizations/e2e", server.uri()),
            "-u",
            "pivotal",
            "-k",
            key.to_str().unwrap(),
        ]);
    command
}

#[tokio::test(flavor = "multi_thread")]
async fn node_list_prints_names_and_supports_json_and_uris() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "web2": "http://chef/nodes/web2",
            "web1": "http://chef/nodes/web1"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "list"])
        .assert()
        .code(0)
        .stdout("web1\nweb2\n");

    let output = mwc(&server, &home, &key)
        .args(["node", "list", "-F", "json"])
        .output()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
        json!(["web1", "web2"])
    );

    mwc(&server, &home, &key)
        .args(["node", "list", "-w"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("web1: http://chef/nodes/web1"));
}

#[tokio::test(flavor = "multi_thread")]
async fn node_show_summary_and_subsets() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "web1",
            "chef_environment": "prod",
            "run_list": ["role[web]"],
            "normal": {"tags": ["a", "b"]},
            "automatic": {
                "fqdn": "web1.example",
                "ipaddress": "10.0.0.5",
                "roles": ["web"],
                "recipes": ["apache::default"],
                "platform": "ubuntu",
                "platform_version": "22.04"
            }
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "show", "web1"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("Node Name:   web1")
                .and(predicate::str::contains("Environment: prod"))
                .and(predicate::str::contains("FQDN:        web1.example"))
                .and(predicate::str::contains("IP:          10.0.0.5"))
                .and(predicate::str::contains("Run List:    role[web]"))
                .and(predicate::str::contains("Tags:        a, b")),
        );

    mwc(&server, &home, &key)
        .args(["node", "show", "web1", "-r"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Run List: role[web]"))
        .stdout(predicate::str::contains("Environment:").not());

    mwc(&server, &home, &key)
        .args(["-E", "other", "node", "show", "web1"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Environment: prod"))
        .stdout(predicate::str::contains("Run List:").not());

    mwc(&server, &home, &key)
        .args(["node", "show", "web1", "-a", "automatic.fqdn"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("automatic.fqdn")
                .and(predicate::str::contains("web1.example")),
        );
}

#[tokio::test(flavor = "multi_thread")]
async fn role_environment_and_client_show_render() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/roles/web"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "web",
            "description": "web role",
            "run_list": ["recipe[apache]"]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/environments/prod"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "prod",
            "description": "production",
            "cookbook_versions": {"apache": "= 1.0.0"}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/ci"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "ci",
            "admin": false,
            "validator": true
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["role", "show", "web"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("Role Name:   web")
                .and(predicate::str::contains("Description: web role"))
                .and(predicate::str::contains("  recipe[apache]")),
        );

    mwc(&server, &home, &key)
        .args(["environment", "show", "prod"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("Environment Name: prod")
                .and(predicate::str::contains("  apache: = 1.0.0")),
        );

    mwc(&server, &home, &key)
        .args(["client", "show", "ci"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("Client Name: ci")
                .and(predicate::str::contains("Admin:       false"))
                .and(predicate::str::contains("Validator:   true")),
        );
}

#[tokio::test(flavor = "multi_thread")]
async fn data_bag_list_and_show() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "secrets": "http://chef/data/secrets"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/secrets/item1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "item1",
            "password": "s3cret"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["data", "bag", "list"])
        .assert()
        .code(0)
        .stdout("secrets\n");

    mwc(&server, &home, &key)
        .args(["data", "bag", "show", "secrets", "item1"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("\"id\": \"item1\"")
                .and(predicate::str::contains("\"password\": \"s3cret\"")),
        );
}

#[tokio::test(flavor = "multi_thread")]
async fn recipe_list_prints_sorted_names() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/_recipes"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!(["nginx::default", "apache::default"])),
        )
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["recipe", "list"])
        .assert()
        .code(0)
        .stdout("apache::default\nnginx::default\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn data_bag_show_without_an_item_lists_the_bag() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/secrets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "item1": "http://chef/data/secrets/item1",
            "item2": "http://chef/data/secrets/item2"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args(["data", "bag", "show", "secrets"])
        .assert()
        .code(0)
        .stdout("item1\nitem2\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn node_list_honours_the_environment_flag() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/environments/prod/nodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "web1": "http://chef/nodes/web1"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args(["-E", "prod", "node", "list"])
        .assert()
        .code(0)
        .stdout("web1\n");
}
