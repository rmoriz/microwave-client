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

fn editor_script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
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

async fn role_mock(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/roles/web"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "web",
            "description": "original",
            "run_list": []
        })))
        .mount(server)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_json_is_put_and_reports_saved() {
    let server = MockServer::start().await;
    role_mock(&server).await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/roles/web"))
        .and(body_partial_json(json!({"description": "changed"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"name": "web"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = editor_script(
        dir.path(),
        "changed.sh",
        "printf '{\"name\":\"web\",\"description\":\"changed\",\"run_list\":[]}' > \"$1\"",
    );

    mwc(&server, &home, &key)
        .env("EDITOR", &editor)
        .args(["role", "edit", "web"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Saved role[web]"));
}

#[tokio::test(flavor = "multi_thread")]
async fn unchanged_json_is_not_put() {
    let server = MockServer::start().await;
    role_mock(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = editor_script(dir.path(), "unchanged.sh", "exit 0");

    mwc(&server, &home, &key)
        .env("EDITOR", &editor)
        .args(["role", "edit", "web"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Object unchanged, not saving"));

    assert_eq!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.method.as_str() == "PUT")
            .count(),
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_json_exits_1_and_does_not_put() {
    let server = MockServer::start().await;
    role_mock(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = editor_script(dir.path(), "invalid.sh", "printf '{' > \"$1\"");

    mwc(&server, &home, &key)
        .env("EDITOR", &editor)
        .args(["role", "edit", "web"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("invalid"));

    assert_eq!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.method.as_str() == "PUT")
            .count(),
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn node_edit_disable_editing_aborts_but_role_edit_continues() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"name": "web"})))
        .mount(&server)
        .await;
    role_mock(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "edit", "web", "-d"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("nothing to edit"));

    mwc(&server, &home, &key)
        .args(["role", "edit", "web", "-d"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Object unchanged"));
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_editor_is_an_error() {
    let server = MockServer::start().await;
    role_mock(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .env_remove("EDITOR")
        .args(["role", "edit", "web"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("EDITOR"));
}

#[tokio::test(flavor = "multi_thread")]
async fn role_create_uses_the_editor_and_posts() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/roles"))
        .and(body_partial_json(json!({
            "name": "web",
            "description": "created",
            "run_list": ["recipe[a]"]
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"name": "web"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = editor_script(
        dir.path(),
        "create.sh",
        "printf '{\"name\":\"web\",\"description\":\"created\",\"run_list\":[\"recipe[a]\"]}' > \"$1\"",
    );

    mwc(&server, &home, &key)
        .env("EDITOR", &editor)
        .args(["role", "create", "web", "--description", "created"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created role[web]"));
}

#[tokio::test(flavor = "multi_thread")]
async fn knife_rb_editor_is_used_when_editor_is_unset() {
    let server = MockServer::start().await;
    role_mock(&server).await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/roles/web"))
        .and(body_partial_json(json!({"description": "from knife.rb"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"name": "web"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = editor_script(
        dir.path(),
        "from-config.sh",
        "printf '{\"name\":\"web\",\"description\":\"from knife.rb\",\"run_list\":[]}' > \"$1\"",
    );
    let config = dir.path().join("knife.rb");
    std::fs::write(
        &config,
        format!("knife[:editor] = {:?}\n", editor.to_string_lossy()),
    )
    .unwrap();

    mwc(&server, &home, &key)
        .env_remove("EDITOR")
        .args(["-c", config.to_str().unwrap(), "role", "edit", "web"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Saved role[web]"));
}
