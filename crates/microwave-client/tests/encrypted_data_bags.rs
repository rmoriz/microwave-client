#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY_PEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/key.pem"
));
const V2_ITEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/encrypted-data-bags/v2.json"
));

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/encrypted-data-bags")
        .join(name)
}

fn setup(dir: &Path) -> (PathBuf, PathBuf) {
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
        .env_remove("EDITOR")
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

fn v2_item() -> Value {
    serde_json::from_str(V2_ITEM).unwrap()
}

fn write_json(dir: &Path, name: &str, value: &Value) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    path
}

fn editor_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

async fn encrypted_item_mock(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/secrets/passwords"))
        .respond_with(ResponseTemplate::new(200).set_body_json(v2_item()))
        .mount(server)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn show_decrypts_with_a_secret() {
    let server = MockServer::start().await;
    encrypted_item_mock(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "data",
            "bag",
            "show",
            "secrets",
            "passwords",
            "--secret-file",
            fixture("secret-short.txt").to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("hello world")
                .and(predicate::str::contains("encrypted_data").not())
                .and(predicate::str::contains("supersekret_from_file").not()),
        )
        .stderr(
            predicate::str::contains("decrypting")
                .and(predicate::str::contains("supersekret_from_file").not()),
        );
}

#[tokio::test(flavor = "multi_thread")]
async fn show_without_a_secret_displays_the_raw_item() {
    let server = MockServer::start().await;
    encrypted_item_mock(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["data", "bag", "show", "secrets", "passwords"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("encrypted_data")
                .and(predicate::str::contains("hello world").not()),
        )
        .stderr(predicate::str::contains("no secret provided"));
}

#[tokio::test(flavor = "multi_thread")]
async fn create_an_item_in_an_existing_bag_and_encrypt_it() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/secrets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"passwords": "x"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/data/secrets"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = editor_script(
        dir.path(),
        "item.sh",
        "printf '{\"id\":\"passwords\",\"value\":\"secret\"}' > \"$1\"",
    );

    mwc(&server, &home, &key)
        .env("EDITOR", &editor)
        .args([
            "data",
            "bag",
            "create",
            "secrets",
            "passwords",
            "--secret-file",
            fixture("secret-short.txt").to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created data_bag_item[passwords]"))
        .stderr(predicate::str::contains("Encrypting data bag"));

    let requests = server.received_requests().await.unwrap();
    let post = requests
        .iter()
        .find(|request| request.method.as_str() == "POST")
        .unwrap();
    let body: Value = serde_json::from_slice(&post.body).unwrap();
    assert_eq!(body["id"], json!("passwords"));
    assert_eq!(body["value"]["version"], json!(3));
    assert_eq!(body["value"]["cipher"], json!("aes-256-gcm"));
    assert!(!body.to_string().contains("\"secret\""), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn create_encryption_without_a_secret_fails_before_the_bag_is_created() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/newbag"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/data"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["data", "bag", "create", "newbag", "item", "--encrypt", "-d"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("secret"));

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn create_with_conflicting_secret_flags_fails_before_the_bag_is_created() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/newbag"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/data"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "data",
            "bag",
            "create",
            "newbag",
            "item",
            "--secret",
            "x",
            "--secret-file",
            "y",
            "-d",
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("only one"));

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn create_with_an_invalid_version_fails_before_the_editor() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/newbag"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/data"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let config = dir.path().join("knife.rb");
    std::fs::write(&config, "knife[:data_bag_encrypt_version] = 4\n").unwrap();

    mwc(&server, &home, &key)
        .args([
            "-c",
            config.to_str().unwrap(),
            "data",
            "bag",
            "create",
            "newbag",
            "item",
            "--secret-file",
            fixture("secret-short.txt").to_str().unwrap(),
            "-d",
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("data_bag_encrypt_version"));

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn show_with_conflicting_secret_flags_fails_before_the_get() {
    let server = MockServer::start().await;
    encrypted_item_mock(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "data",
            "bag",
            "show",
            "secrets",
            "passwords",
            "--secret",
            "x",
            "--secret-file",
            "y",
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("only one"));

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn create_bag_without_an_item_ignores_the_missing_secret() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/secrets"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/data"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let config = dir.path().join("knife.rb");
    std::fs::write(
        &config,
        "knife[:secret_file] = \"/nonexistent/mwc-secret\"\n",
    )
    .unwrap();

    mwc(&server, &home, &key)
        .args([
            "-c",
            config.to_str().unwrap(),
            "data",
            "bag",
            "create",
            "secrets",
            "--encrypt",
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created data_bag[secrets]"));
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_decrypts_a_v2_item_and_writes_v3_by_default() {
    let server = MockServer::start().await;
    encrypted_item_mock(&server).await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/data/secrets/passwords"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = editor_script(
        dir.path(),
        "edit.sh",
        "printf '{\"id\":\"passwords\",\"string\":\"changed\"}' > \"$1\"",
    );

    mwc(&server, &home, &key)
        .env("EDITOR", &editor)
        .args([
            "data",
            "bag",
            "edit",
            "secrets",
            "passwords",
            "--secret-file",
            fixture("secret-short.txt").to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Saved data_bag_item[passwords]"));

    let requests = server.received_requests().await.unwrap();
    let put = requests
        .iter()
        .find(|request| request.method.as_str() == "PUT")
        .unwrap();
    let body: Value = serde_json::from_slice(&put.body).unwrap();
    assert_eq!(body["id"], json!("passwords"));
    assert_eq!(body["string"]["version"], json!(3));
    assert_eq!(body["string"]["cipher"], json!("aes-256-gcm"));
    assert!(!body.to_string().contains("hello world"), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_an_encrypted_item_without_a_secret_fails_before_put() {
    let server = MockServer::start().await;
    encrypted_item_mock(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["data", "bag", "edit", "secrets", "passwords"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("encrypted data bag"));

    let requests = server.received_requests().await.unwrap();
    assert!(requests
        .iter()
        .all(|request| request.method.as_str() != "PUT"));
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_with_conflicting_secret_flags_fails_before_the_get() {
    let server = MockServer::start().await;
    encrypted_item_mock(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "data",
            "bag",
            "edit",
            "secrets",
            "passwords",
            "--secret",
            "x",
            "--secret-file",
            "y",
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("only one"));

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_decrypts_a_v1_item_and_writes_the_configured_version() {
    let server = MockServer::start().await;
    let v1: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("v1.json")).unwrap()).unwrap();
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/secrets/passwords"))
        .respond_with(ResponseTemplate::new(200).set_body_json(v1))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/data/secrets/passwords"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = editor_script(
        dir.path(),
        "edit.sh",
        "printf '{\"id\":\"passwords\",\"string\":\"changed\"}' > \"$1\"",
    );

    mwc(&server, &home, &key)
        .env("EDITOR", &editor)
        .args([
            "data",
            "bag",
            "edit",
            "secrets",
            "passwords",
            "--secret-file",
            fixture("secret-short.txt").to_str().unwrap(),
        ])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    let put = requests
        .iter()
        .find(|request| request.method.as_str() == "PUT")
        .unwrap();
    let body: Value = serde_json::from_slice(&put.body).unwrap();
    assert_eq!(body["string"]["version"], json!(3));
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_respects_data_bag_encrypt_version_two() {
    let server = MockServer::start().await;
    encrypted_item_mock(&server).await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/data/secrets/passwords"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = editor_script(
        dir.path(),
        "edit.sh",
        "printf '{\"id\":\"passwords\",\"string\":\"changed\"}' > \"$1\"",
    );
    let config = dir.path().join("knife.rb");
    std::fs::write(&config, "knife[:data_bag_encrypt_version] = 2\n").unwrap();

    mwc(&server, &home, &key)
        .env("EDITOR", &editor)
        .args([
            "-c",
            config.to_str().unwrap(),
            "data",
            "bag",
            "edit",
            "secrets",
            "passwords",
            "--secret-file",
            fixture("secret-short.txt").to_str().unwrap(),
        ])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    let put = requests
        .iter()
        .find(|request| request.method.as_str() == "PUT")
        .unwrap();
    let body: Value = serde_json::from_slice(&put.body).unwrap();
    assert_eq!(body["string"]["version"], json!(2));
    assert_eq!(body["string"]["cipher"], json!("aes-256-cbc"));
    assert!(body["string"].get("hmac").is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn from_file_uses_a_config_secret_to_prevent_a_downgrade() {
    let server = MockServer::start().await;
    encrypted_item_mock(&server).await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/data/secrets/passwords"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let file = write_json(
        dir.path(),
        "passwords.json",
        &json!({"id": "passwords", "string": "new plaintext"}),
    );
    let config = dir.path().join("knife.rb");
    std::fs::write(
        &config,
        format!("knife[:secret_file] = {:?}\n", fixture("secret-short.txt")),
    )
    .unwrap();

    mwc(&server, &home, &key)
        .args([
            "-c",
            config.to_str().unwrap(),
            "data",
            "bag",
            "from",
            "file",
            "secrets",
            file.to_str().unwrap(),
        ])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    let put = requests
        .iter()
        .find(|request| request.method.as_str() == "PUT")
        .unwrap();
    let body: Value = serde_json::from_slice(&put.body).unwrap();
    assert_eq!(body["string"]["version"], json!(3));
    assert!(!body.to_string().contains("new plaintext"), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn from_file_updates_an_encrypted_item_with_an_encrypted_file() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/secrets/sample"))
        .respond_with(ResponseTemplate::new(200).set_body_json(v2_item()))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/data/secrets/sample"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "data",
            "bag",
            "from",
            "file",
            "secrets",
            fixture("v2.json").to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Updated data_bag_item[sample]"));

    let requests = server.received_requests().await.unwrap();
    let put = requests
        .iter()
        .find(|request| request.method.as_str() == "PUT")
        .unwrap();
    let body: Value = serde_json::from_slice(&put.body).unwrap();
    assert_eq!(body, v2_item());
}

#[tokio::test(flavor = "multi_thread")]
async fn from_file_processes_a_folder_in_sorted_order() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/secrets/a"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/secrets/b"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/data/secrets"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let folder = dir.path().join("items");
    std::fs::create_dir(&folder).unwrap();
    write_json(&folder, "b.json", &json!({"id": "b", "value": 2}));
    write_json(&folder, "a.json", &json!({"id": "a", "value": 1}));

    mwc(&server, &home, &key)
        .args([
            "data",
            "bag",
            "from",
            "file",
            "secrets",
            folder.to_str().unwrap(),
        ])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    let ids: Vec<String> = requests
        .iter()
        .filter(|request| request.method.as_str() == "POST")
        .map(|request| {
            serde_json::from_slice::<Value>(&request.body).unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(ids, vec!["a", "b"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn from_file_never_downgrades_an_encrypted_item() {
    let server = MockServer::start().await;
    encrypted_item_mock(&server).await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/data/secrets/passwords"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let file = write_json(
        dir.path(),
        "passwords.json",
        &json!({"id": "passwords", "string": "new plaintext"}),
    );

    mwc(&server, &home, &key)
        .args([
            "data",
            "bag",
            "from",
            "file",
            "secrets",
            file.to_str().unwrap(),
            "--secret-file",
            fixture("secret-short.txt").to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Updated data_bag_item[passwords]"))
        .stderr(predicate::str::contains("Encrypting data bag"));

    let requests = server.received_requests().await.unwrap();
    let put = requests
        .iter()
        .find(|request| request.method.as_str() == "PUT")
        .unwrap();
    let body: Value = serde_json::from_slice(&put.body).unwrap();
    assert_eq!(body["string"]["version"], json!(3));
    assert!(!body.to_string().contains("new plaintext"), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn from_file_without_a_secret_refuses_to_overwrite_encrypted_data() {
    let server = MockServer::start().await;
    encrypted_item_mock(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let file = write_json(
        dir.path(),
        "passwords.json",
        &json!({"id": "passwords", "string": "new plaintext"}),
    );

    mwc(&server, &home, &key)
        .args([
            "data",
            "bag",
            "from",
            "file",
            "secrets",
            file.to_str().unwrap(),
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("secret"));

    let requests = server.received_requests().await.unwrap();
    assert!(requests
        .iter()
        .all(|request| request.method.as_str() != "PUT"));
}

#[tokio::test(flavor = "multi_thread")]
async fn from_file_uploads_a_fully_encrypted_file_unchanged() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/secrets/sample"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/data/secrets"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let file = fixture("v2.json");

    mwc(&server, &home, &key)
        .args([
            "data",
            "bag",
            "from",
            "file",
            "secrets",
            file.to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created data_bag_item[sample]"));

    let requests = server.received_requests().await.unwrap();
    let post = requests
        .iter()
        .find(|request| request.method.as_str() == "POST")
        .unwrap();
    let body: Value = serde_json::from_slice(&post.body).unwrap();
    assert_eq!(body, v2_item());
}

#[tokio::test(flavor = "multi_thread")]
async fn from_file_rejects_a_mixed_item_before_the_api_write() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let v3: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("v3.json")).unwrap()).unwrap();
    let file = write_json(
        dir.path(),
        "mixed.json",
        &json!({
            "id": "mixed",
            "plain": "value",
            "encrypted": v3["string"]
        }),
    );

    mwc(&server, &home, &key)
        .args([
            "data",
            "bag",
            "from",
            "file",
            "secrets",
            file.to_str().unwrap(),
        ])
        .assert()
        .code(1);

    let requests = server.received_requests().await.unwrap();
    assert!(requests
        .iter()
        .all(|request| { request.method.as_str() != "POST" && request.method.as_str() != "PUT" }));
}

#[tokio::test(flavor = "multi_thread")]
async fn show_warns_when_a_secret_is_given_for_plaintext() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/data/secrets/passwords"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "passwords",
            "value": "plain"
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "data",
            "bag",
            "show",
            "secrets",
            "passwords",
            "--secret-file",
            fixture("secret-short.txt").to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("plain"))
        .stderr(predicate::str::contains("Unencrypted data bag"));
}
