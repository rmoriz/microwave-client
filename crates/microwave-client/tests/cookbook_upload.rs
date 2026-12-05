#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use base64::Engine;
use md5::{Digest, Md5};
use predicates::prelude::*;
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const KEY_PEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/key.pem"
));

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/cookbook")
}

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

fn recipe_checksum() -> String {
    use std::fmt::Write as _;

    let mut checksum = String::new();
    for byte in Md5::digest(b"package \"nginx\"\n") {
        let _ = write!(checksum, "{byte:02x}");
    }
    checksum
}

async fn mount_happy_path(server: &MockServer) -> (String, String, String) {
    let checksum = recipe_checksum();
    let upload_url = format!("{}/upload/{checksum}", server.uri());
    let sandbox_uri = format!("{}/organizations/e2e/sandboxes/sb1", server.uri());

    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/base"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "base": {"versions": [{"version": "2.1.0", "url": "x"}]}
        })))
        .mount(server)
        .await;

    Mock::given(method("POST"))
        .and(path("/organizations/e2e/sandboxes"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": sandbox_uri,
            "checksums": {
                checksum.clone(): {"needs_upload": true, "url": upload_url}
            }
        })))
        .mount(server)
        .await;

    Mock::given(method("PUT"))
        .and(path(format!("/upload/{checksum}")))
        .respond_with(ResponseTemplate::new(200))
        .mount(server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/sandboxes/sb1"))
        .and(body_partial_json(json!({"is_completed": true})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"checksums": {}})))
        .mount(server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/cookbooks/simple/1.0.0"))
        .and(body_partial_json(json!({
            "name": "simple-1.0.0",
            "cookbook_name": "simple",
            "version": "1.0.0",
            "frozen?": false
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"uri": "x"})))
        .mount(server)
        .await;

    (checksum, upload_url, sandbox_uri)
}

fn requests_with_path<'a>(requests: &'a [Request], needle: &str) -> Vec<&'a Request> {
    requests
        .iter()
        .filter(|request| request.url.path().contains(needle))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn uploads_only_needed_checksums_then_puts_the_manifest() {
    let server = MockServer::start().await;
    let (checksum, _, _) = mount_happy_path(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args([
            "cookbook",
            "upload",
            "simple",
            "-o",
            fixture_root().to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("Uploading simple [1.0.0]")
                .and(predicate::str::contains("Uploaded 1 cookbook(s)")),
        );

    let requests = server.received_requests().await.unwrap();
    let uploads = requests_with_path(&requests, &format!("/upload/{checksum}"));
    assert_eq!(uploads.len(), 1);

    let manifests = requests_with_path(&requests, "/cookbooks/simple/1.0.0");
    assert_eq!(manifests.len(), 1);
    let manifest: serde_json::Value = serde_json::from_slice(&manifests[0].body).unwrap();
    let files = manifest["all_files"].as_array().unwrap();
    assert!(files
        .iter()
        .any(|file| file["name"] == "root_files/metadata.json"));
    assert!(files
        .iter()
        .any(|file| file["path"] == "recipes/default.rb"));
    assert_eq!(manifest["metadata"]["name"], "simple");
    assert_eq!(manifest["metadata"]["dependencies"]["base"], ">= 2.0.0");

    // The uploaded bytes are the recipe and the content-md5 header is the digest.
    let uploaded = &uploads[0];
    assert_eq!(uploaded.body, b"package \"nginx\"\n");
    let expected =
        base64::engine::general_purpose::STANDARD.encode(Md5::digest(b"package \"nginx\"\n"));
    assert_eq!(
        uploaded
            .headers
            .get("content-md5")
            .unwrap()
            .to_str()
            .unwrap(),
        expected
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_dependency_aborts_before_any_upload() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/base"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "base": {"versions": [{"version": "1.0.0", "url": "x"}]}
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args([
            "cookbook",
            "upload",
            "simple",
            "-o",
            fixture_root().to_str().unwrap(),
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("depends on").and(predicate::str::contains("base")));

    let requests = server.received_requests().await.unwrap();
    assert!(requests_with_path(&requests, "/sandboxes").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn no_check_dependencies_skips_the_lookup() {
    let server = MockServer::start().await;
    mount_happy_path(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args([
            "cookbook",
            "upload",
            "simple",
            "-o",
            fixture_root().to_str().unwrap(),
            "--no-check-dependencies",
        ])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    assert!(requests_with_path(&requests, "/cookbooks/base").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn frozen_conflict_is_reported() {
    let server = MockServer::start().await;
    mount_happy_path(&server).await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/cookbooks/simple/1.0.0"))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({
            "error": ["Version 1.0.0 of cookbook simple is frozen"]
        })))
        .with_priority(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args([
            "cookbook",
            "upload",
            "simple",
            "-o",
            fixture_root().to_str().unwrap(),
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("frozen").and(predicate::str::contains("--force")));
}

#[tokio::test(flavor = "multi_thread")]
async fn environment_constraint_is_updated() {
    let server = MockServer::start().await;
    mount_happy_path(&server).await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/environments/prod"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "prod",
            "cookbook_versions": {}
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/environments/prod"))
        .and(body_partial_json(json!({
            "cookbook_versions": {"simple": "= 1.0.0"}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"name": "prod"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args([
            "-E",
            "prod",
            "cookbook",
            "upload",
            "simple",
            "-o",
            fixture_root().to_str().unwrap(),
        ])
        .assert()
        .code(0);
}

#[tokio::test(flavor = "multi_thread")]
async fn cookbook_without_metadata_json_is_rejected() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let parent = dir.path().join("cookbooks");
    std::fs::create_dir_all(parent.join("nometa")).unwrap();

    mwc(&server, &home, &key)
        .args([
            "cookbook",
            "upload",
            "nometa",
            "-o",
            parent.to_str().unwrap(),
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("metadata.json"));
}
