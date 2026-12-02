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
                .and(predicate::str::contains("encrypted_data").not()),
        )
        .stderr(predicate::str::contains("decrypting"));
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
