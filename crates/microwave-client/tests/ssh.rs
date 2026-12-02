use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY_PEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/key.pem"
));

struct Env {
    home: PathBuf,
    key: PathBuf,
    log: PathBuf,
}

fn setup(dir: &Path) -> Env {
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let key = dir.join("pivotal.pem");
    std::fs::write(&key, KEY_PEM).unwrap();
    let log = dir.join("ssh.log");
    let ssh = home.join("ssh");
    std::fs::write(
        &ssh,
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$MWC_TEST_SSH_LOG"
target=
prev=
for a in "$@"; do target=$prev; prev=$a; done
echo "out-$target"
echo "err-$target" >&2
case "$target" in *bad*) exit 7;; *) exit 0;; esac
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    Env { home, key, log }
}

fn mwc(server: &MockServer, env: &Env) -> Command {
    let mut command = Command::cargo_bin("mwc").unwrap();
    command
        .env("HOME", &env.home)
        .current_dir(&env.home)
        .env("MWC_SSH", env.home.join("ssh"))
        .env("MWC_TEST_SSH_LOG", &env.log)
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
            env.key.to_str().unwrap(),
        ]);
    command
}

async fn search(server: &MockServer, rows: serde_json::Value) {
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/search/node"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total": rows.as_array().map(Vec::len).unwrap_or(0),
            "start": 0,
            "rows": rows
        })))
        .mount(server)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn searches_runs_every_host_and_prefixes_output() {
    let server = MockServer::start().await;
    search(
        &server,
        json!([
            {"name": "a", "fqdn": "a.example"},
            {"name": "b", "fqdn": "b.example"}
        ]),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let env = setup(dir.path());

    mwc(&server, &env)
        .args(["ssh", "role:web", "hostname"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("out-a.example")
                .and(predicate::str::contains("out-b.example")),
        )
        .stderr(
            predicate::str::contains("err-a.example")
                .and(predicate::str::contains("err-b.example")),
        );

    let log = std::fs::read_to_string(&env.log).unwrap();
    assert!(log.contains("a.example"), "{log}");
    assert!(log.contains("b.example"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn explicit_attribute_skips_nodes_without_it() {
    let server = MockServer::start().await;
    search(
        &server,
        json!([
            {"name": "a", "wt0": "100.64.0.1", "fqdn": "a.example"},
            {"name": "b", "fqdn": "b.example"}
        ]),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let env = setup(dir.path());

    mwc(&server, &env)
        .args(["ssh", "-a", "wt0", "role:web", "hostname"])
        .assert()
        .code(0);

    let log = std::fs::read_to_string(&env.log).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains("100.64.0.1"), "{log}");
    assert!(!log.contains("b.example"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_list_bypasses_search() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let env = setup(dir.path());

    mwc(&server, &env)
        .args(["ssh", "-m", "a.example b.example", "hostname"])
        .assert()
        .code(0);

    let log = std::fs::read_to_string(&env.log).unwrap();
    assert_eq!(log.lines().count(), 2, "{log}");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn no_search_results_exit_10() {
    let server = MockServer::start().await;
    search(&server, json!([])).await;
    let dir = tempfile::tempdir().unwrap();
    let env = setup(dir.path());

    mwc(&server, &env)
        .args(["ssh", "role:web", "hostname"])
        .assert()
        .code(10)
        .stderr(predicate::str::contains("No nodes returned"));
}

#[tokio::test(flavor = "multi_thread")]
async fn max_remote_status_is_returned() {
    let server = MockServer::start().await;
    search(
        &server,
        json!([
            {"name": "a", "fqdn": "a.example"},
            {"name": "b", "fqdn": "bad.example"}
        ]),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let env = setup(dir.path());

    mwc(&server, &env)
        .args(["ssh", "role:web", "hostname"])
        .assert()
        .code(7);
}

#[tokio::test(flavor = "multi_thread")]
async fn exit_on_error_stops_after_the_first_failure() {
    let server = MockServer::start().await;
    search(
        &server,
        json!([
            {"name": "a", "fqdn": "bad.example"},
            {"name": "b", "fqdn": "b.example"}
        ]),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let env = setup(dir.path());

    mwc(&server, &env)
        .args(["ssh", "-C", "1", "--exit-on-error", "role:web", "hostname"])
        .assert()
        .code(7);

    let log = std::fs::read_to_string(&env.log).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains("bad.example"), "{log}");
}
