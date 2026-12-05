#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
//! `mwc user key …` and the `client key …` regression it shares code with.

use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::json;
use wiremock::matchers::{body_json, method, path};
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

fn editor_script(dir: &Path, body: &str) -> std::path::PathBuf {
    let path = dir.join("edit.sh");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

fn wire(requests: &[wiremock::Request]) -> Vec<String> {
    requests
        .iter()
        .map(|request| format!("{} {}", request.method.as_str(), request.url.path()))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn user_key_list_uses_the_root_base() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob/keys"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"name": "default", "uri": "http://chef/users/bob/keys/default", "expired": false}
        ])))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "key", "list", "bob"])
        .assert()
        .code(0)
        .stdout("default: http://chef/users/bob/keys/default\n");

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["GET /users/bob/keys"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn client_key_list_stays_organization_scoped() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/web1/keys"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"name": "default", "uri": "http://chef/clients/web1/keys/default", "expired": false}
        ])))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["client", "key", "list", "web1"])
        .assert()
        .code(0)
        .stdout("default: http://chef/clients/web1/keys/default\n");

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        ["GET /organizations/e2e/clients/web1/keys"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_key_create_writes_the_private_key_to_the_file_only() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/users/bob/keys"))
        .and(body_json(json!({
            "name": "k1",
            "expiration_date": "infinity",
            "create_key": true
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": "http://chef/users/bob/keys/k1",
            "private_key": "-----BEGIN RSA PRIVATE KEY-----\ngenerated\n-----END RSA PRIVATE KEY-----\n"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let out = dir.path().join("bob-key.pem");

    mwc(&server, &home, &key)
        .args([
            "user",
            "key",
            "create",
            "bob",
            "--key-name",
            "k1",
            "-f",
            out.to_str().unwrap(),
            "--print-after",
        ])
        .assert()
        .code(0)
        .stdout("Created key: k1\n")
        .stdout(predicate::str::contains("BEGIN RSA PRIVATE KEY").not())
        .stdout(predicate::str::contains("private_key").not());

    let written = std::fs::read_to_string(&out).unwrap();
    assert!(written.contains("BEGIN RSA PRIVATE KEY"), "{written}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&out).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn user_key_create_prints_the_generated_key_without_a_file() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/users/bob/keys"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": "http://chef/users/bob/keys/k1",
            "private_key": "-----BEGIN RSA PRIVATE KEY-----\ngenerated\n-----END RSA PRIVATE KEY-----\n"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "key", "create", "bob", "--key-name", "k1"])
        .assert()
        .code(0)
        .stdout(predicate::str::starts_with("Created key: k1\n"))
        .stdout(predicate::str::contains("BEGIN RSA PRIVATE KEY"));
}

#[tokio::test(flavor = "multi_thread")]
async fn user_key_show_reads_and_edits_the_root_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob/keys/k1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "k1",
            "uri": "http://chef/users/bob/keys/k1",
            "expiration_date": "infinity",
            "public_key": "pem"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/users/bob/keys/k1"))
        .and(body_json(json!({
            "name": "k1",
            "expiration_date": "2030-01-01T00:00:00Z",
            "public_key": "pem"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"uri": "x"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = editor_script(
        dir.path(),
        "printf '{\"name\":\"k1\",\"expiration_date\":\"2030-01-01T00:00:00Z\",\"public_key\":\"pem\"}' > \"$1\"",
    );

    mwc(&server, &home, &key)
        .args(["user", "key", "show", "bob", "k1"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("\"name\": \"k1\""));

    mwc(&server, &home, &key)
        .env("EDITOR", &editor)
        .args(["user", "key", "edit", "bob", "k1"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Updated key: k1"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /users/bob/keys/k1",
            "GET /users/bob/keys/k1",
            "PUT /users/bob/keys/k1"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_key_delete_confirms_then_deletes_on_the_root() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/users/bob/keys/k1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "key", "delete", "bob", "k1"])
        .write_stdin("n\n")
        .assert()
        .code(1);
    assert!(server.received_requests().await.unwrap().is_empty());

    mwc(&server, &home, &key)
        .args(["-y", "user", "key", "delete", "bob", "k1"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Deleted key: k1"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["DELETE /users/bob/keys/k1"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_user_names_for_keys_fail_before_any_request() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "key", "list", ".."])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("user name"));

    assert!(server.received_requests().await.unwrap().is_empty());
}
