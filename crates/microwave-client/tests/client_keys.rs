#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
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
async fn client_create_writes_the_server_private_key_with_0600() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/clients"))
        .and(body_partial_json(json!({"name": "ci", "create_key": true})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": "http://chef/clients/ci",
            "chef_key": {
                "name": "default",
                "private_key": "-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----\n"
            }
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let out = dir.path().join("ci.pem");

    mwc(&server, &home, &key)
        .args(["client", "create", "ci", "-d", "-f", out.to_str().unwrap()])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created client[ci]"));

    let written = std::fs::read_to_string(&out).unwrap();
    assert!(written.contains("BEGIN RSA PRIVATE KEY"));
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
async fn client_create_public_key_and_prevent_keygen_are_mutually_exclusive() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let public = dir.path().join("public.pem");
    std::fs::write(&public, "-----BEGIN PUBLIC KEY-----\n").unwrap();

    mwc(&server, &home, &key)
        .args([
            "client",
            "create",
            "ci",
            "-d",
            "-p",
            public.to_str().unwrap(),
            "--prevent-keygen",
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("public-key"));

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn key_list_and_create_require_name_or_public_key() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/ci/keys"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"name": "k1", "uri": "http://chef/clients/ci/keys/k1", "expired": false}
        ])))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["client", "key", "list", "ci"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "k1: http://chef/clients/ci/keys/k1",
        ));

    mwc(&server, &home, &key)
        .args(["client", "key", "create", "ci"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("--key-name"));
}

#[tokio::test(flavor = "multi_thread")]
async fn key_create_posts_public_key_or_asks_for_generated_material() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/clients/ci/keys"))
        .and(body_partial_json(json!({
            "name": "k1",
            "expiration_date": "infinity"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"uri": "x"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/clients/ci/keys"))
        .and(body_partial_json(json!({"name": "k2", "create_key": true})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": "x",
            "private_key": "-----BEGIN RSA PRIVATE KEY-----\nnew\n-----END RSA PRIVATE KEY-----\n"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let public = dir.path().join("public.pem");
    std::fs::write(&public, KEY_PEM).unwrap();
    let out = dir.path().join("k2.pem");

    mwc(&server, &home, &key)
        .args([
            "client",
            "key",
            "create",
            "ci",
            "--key-name",
            "k1",
            "-p",
            public.to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created key: k1"));

    mwc(&server, &home, &key)
        .args([
            "client",
            "key",
            "create",
            "ci",
            "--key-name",
            "k2",
            "-f",
            out.to_str().unwrap(),
        ])
        .assert()
        .code(0);
    assert!(std::fs::read_to_string(&out)
        .unwrap()
        .contains("BEGIN RSA PRIVATE KEY"));
}

#[tokio::test(flavor = "multi_thread")]
async fn key_delete_and_edit() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/clients/ci/keys/k1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/ci/keys/k2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "k2",
            "uri": "http://chef/clients/ci/keys/k2",
            "expiration_date": "infinity",
            "public_key": "pem"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/clients/ci/keys/k2"))
        .and(body_partial_json(json!({
            "expiration_date": "2030-01-01T00:00:00Z"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"uri": "x"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = dir.path().join("edit.sh");
    std::fs::write(
        &editor,
        "#!/bin/sh\nprintf '{\"name\":\"k2\",\"expiration_date\":\"2030-01-01T00:00:00Z\",\"public_key\":\"pem\"}' > \"$1\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    mwc(&server, &home, &key)
        .args(["-y", "client", "key", "delete", "ci", "k1"])
        .assert()
        .code(0);

    mwc(&server, &home, &key)
        .env("EDITOR", &editor)
        .args(["client", "key", "edit", "ci", "k2"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Updated key: k2"));
}
