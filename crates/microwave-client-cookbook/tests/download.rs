#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::PathBuf;

use microwave_client_api::ApiClient;
use microwave_client_config::Config;
use microwave_client_cookbook::download::{directory_exists, run, versions_of, DownloadOptions};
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

fn options(directory: PathBuf) -> DownloadOptions {
    DownloadOptions {
        download_directory: directory,
        latest: false,
        force: false,
    }
}

async fn manifest(server: &MockServer, version: &str, files: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path(format!(
            "/organizations/e2e/cookbooks/nginx/{version}"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "all_files": files
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn downloads_an_explicit_version_and_writes_files() {
    let server = MockServer::start().await;
    manifest(
        &server,
        "1.0.0",
        json!([
            {"path": "recipes/default.rb", "url": format!("{}/files/recipe", server.uri())},
            {"path": "files/default/app.conf", "url": format!("{}/files/app", server.uri())}
        ]),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/files/recipe"))
        .respond_with(ResponseTemplate::new(200).set_body_string("recipe"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/app"))
        .respond_with(ResponseTemplate::new(200).set_body_string("conf"))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let destination = run(
        &client(&server),
        "nginx",
        Some("1.0.0".into()),
        &options(dir.path().into()),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read(destination.join("recipes/default.rb")).unwrap(),
        b"recipe"
    );
    assert_eq!(
        std::fs::read(destination.join("files/default/app.conf")).unwrap(),
        b"conf"
    );
}

#[tokio::test]
async fn chooses_the_latest_or_the_only_version() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/nginx"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "nginx": {"versions": [
                {"version": "1.0.0"},
                {"version": "2.0.0"}
            ]}
        })))
        .mount(&server)
        .await;
    manifest(
        &server,
        "2.0.0",
        json!([{"path": "README.md", "url": format!("{}/files/readme", server.uri())}]),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/files/readme"))
        .respond_with(ResponseTemplate::new(200).set_body_string("readme"))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let mut opts = options(dir.path().into());
    opts.latest = true;
    let destination = run(&client(&server), "nginx", None, &opts).await.unwrap();
    assert_eq!(destination.file_name().unwrap(), "nginx-2.0.0");
}

#[tokio::test]
async fn several_versions_without_latest_are_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/nginx"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "nginx": {"versions": [{"version": "1.0.0"}, {"version": "2.0.0"}]}
        })))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let error = run(&client(&server), "nginx", None, &options(dir.path().into()))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("several versions"), "{error}");
}

#[tokio::test]
async fn an_existing_directory_needs_force() {
    let server = MockServer::start().await;
    manifest(
        &server,
        "1.0.0",
        json!([{"path": "README.md", "url": format!("{}/files/readme", server.uri())}]),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/files/readme"))
        .respond_with(ResponseTemplate::new(200).set_body_string("readme"))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("nginx-1.0.0");
    std::fs::create_dir(&existing).unwrap();
    std::fs::write(existing.join("old"), "old").unwrap();

    let error = run(
        &client(&server),
        "nginx",
        Some("1.0.0".into()),
        &options(dir.path().into()),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("--force"), "{error}");

    let mut opts = options(dir.path().into());
    opts.force = true;
    let destination = run(&client(&server), "nginx", Some("1.0.0".into()), &opts)
        .await
        .unwrap();
    assert!(!destination.join("old").exists());
    assert_eq!(
        std::fs::read(destination.join("README.md")).unwrap(),
        b"readme"
    );
}

#[tokio::test]
async fn unsafe_manifest_paths_are_rejected() {
    let server = MockServer::start().await;
    manifest(
        &server,
        "1.0.0",
        json!([{"path": "../escape", "url": format!("{}/files/escape", server.uri())}]),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let error = run(
        &client(&server),
        "nginx",
        Some("1.0.0".into()),
        &options(dir.path().into()),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("unsafe"), "{error}");
}

#[tokio::test]
async fn a_manifest_without_files_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/nginx/1.0.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let error = run(
        &client(&server),
        "nginx",
        Some("1.0.0".into()),
        &options(dir.path().into()),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("has no files"), "{error}");
}

#[tokio::test]
async fn a_manifest_entry_without_path_or_url_is_an_error() {
    for entry in [
        json!({"url": "http://example/file"}),
        json!({"path": "file"}),
    ] {
        let server = MockServer::start().await;
        manifest(&server, "1.0.0", json!([entry])).await;
        let dir = tempfile::tempdir().unwrap();
        let error = run(
            &client(&server),
            "nginx",
            Some("1.0.0".into()),
            &options(dir.path().into()),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("manifest"), "{error}");
    }
}

#[tokio::test]
async fn root_files_are_used_when_all_files_is_absent() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/nginx/1.0.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "root_files": [{"path": "README.md", "url": format!("{}/files/readme", server.uri())}]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/readme"))
        .respond_with(ResponseTemplate::new(200).set_body_string("readme"))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let destination = run(
        &client(&server),
        "nginx",
        Some("1.0.0".into()),
        &options(dir.path().into()),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read(destination.join("README.md")).unwrap(),
        b"readme"
    );
}

#[tokio::test]
async fn a_cookbook_without_versions_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/nginx"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"nginx": {"versions": []}})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let error = run(&client(&server), "nginx", None, &options(dir.path().into()))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("no versions"), "{error}");
}

#[test]
fn version_listing_and_directory_helpers() {
    let response = json!({"nginx": {"versions": [{"version": "1.0.0"}, {"version": "2.0.0"}]}});
    assert_eq!(versions_of(&response, "nginx"), vec!["1.0.0", "2.0.0"]);
    assert_eq!(versions_of(&response, "missing"), Vec::<String>::new());
    assert!(!directory_exists(std::path::Path::new(
        "/nonexistent/mwc-download"
    )));
}
