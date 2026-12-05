#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::{Path, PathBuf};

use microwave_client_api::ApiClient;
use microwave_client_config::Config;
use microwave_client_cookbook::build_manifest;
use microwave_client_cookbook::upload::{run, UploadOptions};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY_PEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/key.pem"
));

fn client(server: &MockServer) -> ApiClient {
    let config = Config {
        chef_server_url: Some(format!("{}/organizations/e2e", server.uri())),
        node_name: Some("pivotal".into()),
        client_key_contents: Some(KEY_PEM.into()),
        ..Config::default()
    };
    ApiClient::new(&config, 0, None).unwrap()
}

fn cookbook(root: &Path, name: &str, dependencies: &str) -> PathBuf {
    let directory = root.join(name);
    std::fs::create_dir_all(directory.join("recipes")).unwrap();
    std::fs::write(
        directory.join("metadata.json"),
        format!(r#"{{"name":"{name}","version":"1.0.0","dependencies":{dependencies}}}"#),
    )
    .unwrap();
    std::fs::write(directory.join("recipes/default.rb"), "log 'hi'\n").unwrap();
    directory
}

fn options(root: &Path, name: &str) -> UploadOptions {
    UploadOptions {
        cookbook_paths: vec![root.to_path_buf()],
        names: vec![name.to_string()],
        all: false,
        freeze: false,
        force: false,
        include_dependencies: false,
        check_dependencies: false,
        environment: None,
        concurrency: 2,
    }
}

async fn sandbox(server: &MockServer, checksums: serde_json::Value) {
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/sandboxes"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": format!("{}/sandboxes/1", server.uri()),
            "checksums": checksums
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn uploads_sandbox_manifest_and_environment() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let directory = cookbook(dir.path(), "simple", "{}");
    let manifest = build_manifest(&directory).unwrap();
    let file = manifest.files.first().unwrap();
    let checksum = file.checksum.clone();

    sandbox(
        &server,
        json!({
            checksum.clone(): {
                "needs_upload": true,
                "url": format!("{}/upload/{checksum}", server.uri())
            }
        }),
    )
    .await;
    Mock::given(method("PUT"))
        .and(path(format!("/upload/{checksum}")))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/sandboxes/1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/cookbooks/simple/1.0.0"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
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
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let mut opts = options(dir.path(), "simple");
    opts.environment = Some("prod".into());
    run(&client(&server), &opts).await.unwrap();

    let requests = server.received_requests().await.unwrap();
    let uploaded = requests.iter().any(|request| {
        request.method.as_str() == "PUT" && request.url.path() == format!("/upload/{checksum}")
    });
    assert!(uploaded);
}

#[tokio::test]
async fn a_frozen_manifest_names_the_conflict() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    cookbook(dir.path(), "simple", "{}");
    sandbox(&server, json!({})).await;
    Mock::given(method("PUT"))
        .and(path("/sandboxes/1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/cookbooks/simple/1.0.0"))
        .respond_with(ResponseTemplate::new(409).set_body_string("frozen"))
        .mount(&server)
        .await;

    let error = run(&client(&server), &options(dir.path(), "simple"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("frozen"), "{error}");
    assert!(error.contains("--force"), "{error}");
}

#[tokio::test]
async fn a_sandbox_without_a_uri_is_an_error() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    cookbook(dir.path(), "simple", "{}");
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/sandboxes"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;

    let error = run(&client(&server), &options(dir.path(), "simple"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("uri"), "{error}");
}

#[tokio::test]
async fn checksums_without_needs_upload_are_skipped() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let directory = cookbook(dir.path(), "simple", "{}");
    let checksum = build_manifest(&directory)
        .unwrap()
        .files
        .first()
        .unwrap()
        .checksum
        .clone();
    sandbox(&server, json!({checksum.clone(): {"needs_upload": false}})).await;
    Mock::given(method("PUT"))
        .and(path("/sandboxes/1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/cookbooks/simple/1.0.0"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;

    run(&client(&server), &options(dir.path(), "simple"))
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    assert!(requests
        .iter()
        .all(|request| !request.url.path().starts_with("/upload/")));
}

#[tokio::test]
async fn an_upload_failure_names_the_checksum() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let directory = cookbook(dir.path(), "simple", "{}");
    let checksum = build_manifest(&directory)
        .unwrap()
        .files
        .first()
        .unwrap()
        .checksum
        .clone();
    sandbox(
        &server,
        json!({
            checksum.clone(): {
                "needs_upload": true,
                "url": format!("{}/upload/{checksum}", server.uri())
            }
        }),
    )
    .await;
    Mock::given(method("PUT"))
        .and(path(format!("/upload/{checksum}")))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;

    let error = run(&client(&server), &options(dir.path(), "simple"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains(&checksum), "{error}");
}

#[tokio::test]
async fn environment_must_be_an_object_with_cookbook_versions() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    cookbook(dir.path(), "simple", "{}");
    sandbox(&server, json!({})).await;
    Mock::given(method("PUT"))
        .and(path("/sandboxes/1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/cookbooks/simple/1.0.0"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/environments/prod"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "cookbook_versions": []
        })))
        .mount(&server)
        .await;

    let mut opts = options(dir.path(), "simple");
    opts.environment = Some("prod".into());
    let error = run(&client(&server), &opts).await.unwrap_err().to_string();
    assert!(error.contains("cookbook_versions"), "{error}");
}

#[tokio::test]
async fn no_cookbooks_is_an_error() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mut opts = options(dir.path(), "none");
    opts.all = true;
    let error = run(&client(&server), &opts).await.unwrap_err().to_string();
    assert!(error.contains("no cookbooks"), "{error}");
}

#[tokio::test]
async fn sandbox_creation_failure_is_an_error() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    cookbook(dir.path(), "simple", "{}");
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/sandboxes"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;
    let error = run(&client(&server), &options(dir.path(), "simple"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("sandbox"), "{error}");
}

#[tokio::test]
async fn sandbox_commit_failure_is_an_error() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    cookbook(dir.path(), "simple", "{}");
    sandbox(&server, json!({})).await;
    Mock::given(method("PUT"))
        .and(path("/sandboxes/1"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;
    let error = run(&client(&server), &options(dir.path(), "simple"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("commit the sandbox"), "{error}");
}

#[tokio::test]
async fn manifest_put_failure_is_an_error() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    cookbook(dir.path(), "simple", "{}");
    sandbox(&server, json!({})).await;
    Mock::given(method("PUT"))
        .and(path("/sandboxes/1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/cookbooks/simple/1.0.0"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;
    let error = run(&client(&server), &options(dir.path(), "simple"))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("500"), "{error}");
}

#[tokio::test]
async fn environment_get_failure_is_an_error() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    cookbook(dir.path(), "simple", "{}");
    sandbox(&server, json!({})).await;
    Mock::given(method("PUT"))
        .and(path("/sandboxes/1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/cookbooks/simple/1.0.0"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/environments/prod"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;
    let mut opts = options(dir.path(), "simple");
    opts.environment = Some("prod".into());
    let error = run(&client(&server), &opts).await.unwrap_err().to_string();
    assert!(error.contains("environment"), "{error}");
}

#[tokio::test]
async fn dependency_check_rejects_a_missing_constraint() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    cookbook(dir.path(), "simple", r#"{"base":">= 2.0.0"}"#);
    sandbox(&server, json!({})).await;
    Mock::given(method("PUT"))
        .and(path("/sandboxes/1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/base"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "base": {"versions": [{"version": "1.0.0"}]}
        })))
        .mount(&server)
        .await;

    let mut opts = options(dir.path(), "simple");
    opts.check_dependencies = true;
    let error = run(&client(&server), &opts).await.unwrap_err().to_string();
    assert!(error.contains("base"), "{error}");
    assert!(error.contains("not available"), "{error}");
}
