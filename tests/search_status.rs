use std::path::Path;

use assert_cmd::Command;
use chrono::Utc;
use predicates::prelude::*;
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY_PEM: &str = include_str!("fixtures/signing/key.pem");

fn setup(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let key = dir.join("pivotal.pem");
    std::fs::write(&key, KEY_PEM).unwrap();
    (dir.join("home"), key)
}

fn mwk(server: &MockServer, home: &Path, key: &Path) -> Command {
    let mut command = Command::cargo_bin("mwk").unwrap();
    command
        .env("HOME", home)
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
async fn search_prints_total_rows_and_id_only() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/search/node"))
        .and(query_param("q", "role:web"))
        .and(query_param("rows", "1000"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total": 2,
            "start": 0,
            "rows": [{"name": "web1"}, {"name": "web2"}]
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwk(&server, &home, &key)
        .args(["search", "node", "role:web"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("2 items found")
                .and(predicate::str::contains("web1"))
                .and(predicate::str::contains("web2")),
        );

    mwk(&server, &home, &key)
        .args(["search", "node", "role:web", "-i"])
        .assert()
        .code(0)
        .stdout("web1\nweb2\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn search_filter_result_uses_partial_search() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/search/node"))
        .and(body_partial_json(json!({
            "Name": ["name"],
            "FQDN": ["automatic", "fqdn"]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total": 0,
            "start": 0,
            "rows": []
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwk(&server, &home, &key)
        .args([
            "search",
            "node",
            "*:*",
            "-f",
            "Name=name,FQDN=automatic.fqdn",
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("0 items found"));
}

#[tokio::test(flavor = "multi_thread")]
async fn status_computes_elapsed_and_hides_old_nodes() {
    let server = MockServer::start().await;
    let fresh = Utc::now().timestamp() as f64 - 5.0;
    let stale = Utc::now().timestamp() as f64 - 120.0;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/search/node"))
        .and(query_param("q", "*:*"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total": 2,
            "start": 0,
            "rows": [
                {"name": "web1", "chef_environment": "prod", "run_list": ["role[web]"],
                 "automatic": {"ohai_time": fresh, "fqdn": "web1.example", "ipaddress": "10.0.0.5"}},
                {"name": "old1", "chef_environment": "_default",
                 "automatic": {"ohai_time": stale, "fqdn": "old1.example", "ipaddress": "10.0.0.9"}}
            ]
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwk(&server, &home, &key)
        .args(["status"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("0 minutes 5 seconds")
                .and(predicate::str::contains("web1"))
                .and(predicate::str::contains("2 minutes 0 seconds")),
        );

    mwk(&server, &home, &key)
        .args(["status", "--hide-by-mins", "1"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("web1"))
        .stdout(predicate::str::contains("old1").not());
}

#[tokio::test(flavor = "multi_thread")]
async fn status_sort_reverse_puts_the_oldest_first() {
    let server = MockServer::start().await;
    let fresh = Utc::now().timestamp() as f64 - 5.0;
    let older = Utc::now().timestamp() as f64 - 50.0;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/search/node"))
        .and(query_param("q", "*:*"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total": 2,
            "start": 0,
            "rows": [
                {"name": "fresh", "automatic": {"ohai_time": fresh}},
                {"name": "older", "automatic": {"ohai_time": older}}
            ]
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    let output = mwk(&server, &home, &key)
        .args(["status", "--sort-reverse"])
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.find("older").unwrap() < stdout.find("fresh").unwrap(),
        "{stdout}"
    );
}
