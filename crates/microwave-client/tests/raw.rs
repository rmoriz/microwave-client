#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use wiremock::matchers::{body_string, method, path};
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

fn command(server: &MockServer, home: &Path, key: &Path) -> Command {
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
async fn raw_get_prints_json() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"name": "web1"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    command(&server, &home, &key)
        .args(["raw", "/nodes/web1"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("\"name\":\"web1\""));
}

#[tokio::test(flavor = "multi_thread")]
async fn raw_post_reads_the_input_file() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/nodes"))
        .and(body_string("{\"name\":\"web1\"}"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({"uri": "x"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let input = dir.path().join("body.json");
    std::fs::write(&input, "{\"name\":\"web1\"}").unwrap();

    command(&server, &home, &key)
        .args(["raw", "-m", "POST", "-i", input.to_str().unwrap(), "/nodes"])
        .assert()
        .code(0);
}

#[tokio::test(flavor = "multi_thread")]
async fn raw_delete_with_empty_body_prints_nothing() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    command(&server, &home, &key)
        .args(["raw", "-m", "DELETE", "/nodes/web1"])
        .assert()
        .code(0)
        .stdout(predicate::str::is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn pretty_prints_indented_json_and_errors_exit_1() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"name": "web1"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/broken"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    command(&server, &home, &key)
        .args(["raw", "-p", "/nodes/web1"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("\n  \"name\""));

    command(&server, &home, &key)
        .args(["raw", "/broken"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("ERROR"));
}

#[tokio::test(flavor = "multi_thread")]
async fn verbose_logs_the_request_and_pp_is_ruby_style() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"name": "web1"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    command(&server, &home, &key)
        .args(["-V", "raw", "/nodes/web1"])
        .assert()
        .code(0)
        .stderr(predicate::str::contains("GET").and(predicate::str::contains("/nodes/web1")));

    command(&server, &home, &key)
        .args(["raw", "-F", "pp", "/nodes/web1"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("\"name\" => \"web1\""));
}
