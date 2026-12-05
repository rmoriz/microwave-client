#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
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
async fn list_prints_names_and_versions_or_all_versions() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks"))
        .and(query_param("num_versions", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "app": {"versions": [{"version": "1.0.0", "url": "http://chef/cookbooks/app/1.0.0"}]},
            "base": {"versions": [{"version": "2.0.0", "url": "http://chef/cookbooks/base/2.0.0"}]}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks"))
        .and(query_param("num_versions", "all"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "app": {"versions": [
                {"version": "1.0.0", "url": "x"}, {"version": "1.1.0", "url": "y"}
            ]}
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["cookbook", "list"])
        .assert()
        .code(0)
        .stdout("app: 1.0.0\nbase: 2.0.0\n");

    mwc(&server, &home, &key)
        .args(["cookbook", "list", "-F", "json"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("\"app\"").and(predicate::str::contains("1.0.0")));

    mwc(&server, &home, &key)
        .args(["cookbook", "list", "-a"])
        .assert()
        .code(0)
        .stdout("app: 1.0.0 1.1.0\n");

    mwc(&server, &home, &key)
        .args(["cookbook", "list", "-w"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "app: 1.0.0 http://chef/cookbooks/app/1.0.0",
        ));
}

#[tokio::test(flavor = "multi_thread")]
async fn show_lists_versions_or_prints_the_manifest() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/app"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "app": {"versions": [{"version": "1.0.0", "url": "x"}]}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/app/1.0.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "app-1.0.0",
            "version": "1.0.0",
            "metadata": {"name": "app", "version": "1.0.0"},
            "all_files": [{"name": "recipes/default.rb", "path": "recipes/default.rb"}]
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["cookbook", "show", "app"])
        .assert()
        .code(0)
        .stdout("app: 1.0.0\n");

    mwc(&server, &home, &key)
        .args(["cookbook", "show", "app", "1.0.0"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("\"name\": \"app-1.0.0\"")
                .and(predicate::str::contains("recipes/default.rb")),
        );
}

#[tokio::test(flavor = "multi_thread")]
async fn download_streams_files_and_respects_latest_and_force() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/app"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "app": {"versions": [
                {"version": "1.9.0", "url": "x"},
                {"version": "1.10.0", "url": "y"}
            ]}
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/app/1.10.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "all_files": [
                {"path": "recipes/default.rb", "url": format!("{}/files/rb", server.uri())},
                {"path": "metadata.json", "url": format!("{}/files/meta", server.uri())}
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/rb"))
        .respond_with(ResponseTemplate::new(200).set_body_string("package \"nginx\"\n"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/meta"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{}"))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let download_dir = dir.path().join("downloads");

    mwc(&server, &home, &key)
        .args([
            "cookbook",
            "download",
            "app",
            "--latest",
            "-D",
            download_dir.to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("app-1.10.0"));

    let recipe = download_dir.join("app-1.10.0/recipes/default.rb");
    assert_eq!(
        std::fs::read_to_string(&recipe).unwrap(),
        "package \"nginx\"\n"
    );

    mwc(&server, &home, &key)
        .args([
            "cookbook",
            "download",
            "app",
            "--latest",
            "-D",
            download_dir.to_str().unwrap(),
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("--force"));

    mwc(&server, &home, &key)
        .args([
            "cookbook",
            "download",
            "app",
            "--latest",
            "-D",
            download_dir.to_str().unwrap(),
            "--force",
        ])
        .assert()
        .code(0);
}

#[tokio::test(flavor = "multi_thread")]
async fn cookbook_delete_sends_delete_and_prompts() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/cookbooks/app/1.0.0"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args(["-y", "cookbook", "delete", "app", "1.0.0"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Deleted cookbook[app"));
}

#[tokio::test(flavor = "multi_thread")]
async fn download_rejects_paths_that_escape_the_download_directory() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/cookbooks/app/1.0.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "all_files": [
                {"path": "../../pwned", "url": format!("{}/files/rb", server.uri())},
                {"path": "/absolute/pwned", "url": format!("{}/files/rb", server.uri())}
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/files/rb"))
        .respond_with(ResponseTemplate::new(200).set_body_string("owned"))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let download_dir = dir.path().join("downloads");
    mwc(&server, &home, &key)
        .args([
            "cookbook",
            "download",
            "app",
            "1.0.0",
            "-D",
            download_dir.to_str().unwrap(),
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("unsafe"));

    assert!(!dir.path().join("pwned").exists());
    assert!(!Path::new("/absolute/pwned").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_looking_version_points_at_the_download_directory_flag() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args(["cookbook", "download", "app", "/tmp"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("-D"));
}
