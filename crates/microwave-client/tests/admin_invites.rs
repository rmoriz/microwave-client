#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
//! `mwc user invite list|add|rescind` against the organization association
//! requests.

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

fn wire(requests: &[wiremock::Request]) -> Vec<String> {
    requests
        .iter()
        .map(|request| format!("{} {}", request.method.as_str(), request.url.path()))
        .collect()
}

async fn pending(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/association_requests"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "abc123", "username": "bob"},
            {"id": "def456", "username": "alice"}
        ])))
        .mount(server)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_list_prints_the_pending_usernames() {
    let server = MockServer::start().await;
    pending(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "invite", "list"])
        .assert()
        .code(0)
        .stdout("bob\nalice\n");

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        ["GET /organizations/e2e/association_requests"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_add_posts_one_association_request_per_username() {
    let server = MockServer::start().await;
    for name in ["bob", "alice"] {
        Mock::given(method("POST"))
            .and(path("/organizations/e2e/association_requests"))
            .and(body_json(json!({"user": name})))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "uri": format!("http://chef/organizations/e2e/association_requests/{name}")
            })))
            .mount(&server)
            .await;
    }

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "invite", "add", "bob", "alice"])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "POST /organizations/e2e/association_requests",
            "POST /organizations/e2e/association_requests"
        ]
    );
    let bodies: Vec<_> = requests
        .iter()
        .map(|request| serde_json::from_slice::<serde_json::Value>(&request.body).unwrap())
        .collect();
    assert_eq!(bodies, [json!({"user": "bob"}), json!({"user": "alice"})]);
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_rescind_deletes_the_named_request() {
    let server = MockServer::start().await;
    pending(&server).await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/association_requests/abc123"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["-y", "user", "invite", "rescind", "bob"])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/association_requests",
            "DELETE /organizations/e2e/association_requests/abc123"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_rescind_all_deletes_every_pending_request() {
    let server = MockServer::start().await;
    pending(&server).await;
    for id in ["abc123", "def456"] {
        Mock::given(method("DELETE"))
            .and(path(format!(
                "/organizations/e2e/association_requests/{id}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;
    }

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["-y", "user", "invite", "rescind", "--all"])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/association_requests",
            "DELETE /organizations/e2e/association_requests/abc123",
            "DELETE /organizations/e2e/association_requests/def456"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_rescind_unknown_user_fails_before_deleting() {
    let server = MockServer::start().await;
    pending(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["-y", "user", "invite", "rescind", "carol"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "No association request for carol.",
        ));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        ["GET /organizations/e2e/association_requests"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn declining_an_invite_rescind_sends_nothing() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "invite", "rescind", "bob"])
        .write_stdin("n\n")
        .assert()
        .code(1);

    mwc(&server, &home, &key)
        .args(["user", "invite", "rescind", "--all"])
        .write_stdin("n\n")
        .assert()
        .code(1);

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_commands_require_a_target() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "invite", "add"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("You must specify a username."));

    mwc(&server, &home, &key)
        .args(["user", "invite", "rescind"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("You must specify a username."));

    assert!(server.received_requests().await.unwrap().is_empty());
}
