#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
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

/// `GET /organizations/moriz/groups/admins` captured from a Chef server.
const GROUP_ADMINS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/admin/group-admins.json"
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

#[tokio::test(flavor = "multi_thread")]
async fn group_list_hides_usags_and_sorts_names() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/groups"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "devs": "http://chef/organizations/e2e/groups/devs",
            "0123456789abcdef0123456789abcdef": "http://chef/organizations/e2e/groups/usag",
            "admins": "http://chef/organizations/e2e/groups/admins",
            "0123456789ABCDEF0123456789ABCDEF": "http://chef/organizations/e2e/groups/upper"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["group", "list"])
        .assert()
        .code(0)
        .stdout("0123456789ABCDEF0123456789ABCDEF\nadmins\ndevs\n");

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url.path(), "/organizations/e2e/groups");
}

#[tokio::test(flavor = "multi_thread")]
async fn group_show_is_organization_scoped_and_reads_the_flat_shape() {
    let server = MockServer::start().await;
    let fixture: serde_json::Value = serde_json::from_str(GROUP_ADMINS).unwrap();
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/groups/admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["group", "show", "admins"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("\"groupname\": \"admins\""))
        .stdout(predicate::str::contains("\"users\""))
        .stdout(predicate::str::contains("\"admin\""));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["GET /organizations/e2e/groups/admins"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn group_create_posts_the_groupname() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/groups"))
        .and(body_json(json!({"groupname": "devs"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": "http://chef/organizations/e2e/groups/devs"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["group", "create", "devs"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created group[devs]"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["POST /organizations/e2e/groups"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn group_destroy_refuses_protected_groups_before_any_request() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    for name in ["admins", "billing-admins", "clients", "users"] {
        mwc(&server, &home, &key)
            .args(["-y", "group", "destroy", name])
            .assert()
            .code(1)
            .stderr(predicate::str::contains("cannot be destroyed"));
    }

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn group_destroy_declined_confirmation_sends_nothing() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["group", "destroy", "devs"])
        .write_stdin("n\n")
        .assert()
        .code(1);

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn group_destroy_deletes_the_group_after_confirmation() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/groups/devs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["-y", "group", "destroy", "devs"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Deleted group[devs]"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["DELETE /organizations/e2e/groups/devs"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn group_add_user_puts_the_merged_actor_lists() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"username": "bob"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/groups/admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "admins",
            "orgname": "e2e",
            "actors": ["pivotal"],
            "users": ["pivotal"],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/groups/admins"))
        .and(body_json(json!({
            "groupname": "admins",
            "orgname": "e2e",
            "actors": {"users": ["pivotal", "bob"], "clients": [], "groups": []}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["group", "add", "user", "bob", "admins"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Added user[bob] to group[admins]"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/users/bob",
            "GET /organizations/e2e/groups/admins",
            "PUT /organizations/e2e/groups/admins"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn group_add_client_and_group_members_use_their_org_endpoints() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"clientname": "web1"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/groups/devs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "devs",
            "actors": [],
            "users": [],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/groups/devs"))
        .and(body_json(json!({
            "groupname": "devs",
            "actors": {"users": [], "clients": ["web1"], "groups": []}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/groups/sysadmins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "sysadmins",
            "actors": [],
            "users": [],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/groups/sysadmins"))
        .and(body_json(json!({
            "groupname": "sysadmins",
            "actors": {"users": [], "clients": [], "groups": ["devs"]}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["group", "add", "client", "web1", "devs"])
        .assert()
        .code(0);

    mwc(&server, &home, &key)
        .args(["group", "add", "group", "devs", "sysadmins"])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/clients/web1",
            "GET /organizations/e2e/groups/devs",
            "PUT /organizations/e2e/groups/devs",
            "GET /organizations/e2e/groups/devs",
            "GET /organizations/e2e/groups/sysadmins",
            "PUT /organizations/e2e/groups/sysadmins"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn group_add_skips_the_put_when_the_member_is_present() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"username": "bob"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/groups/admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "admins",
            "orgname": "e2e",
            "actors": ["pivotal", "bob"],
            "users": ["pivotal", "bob"],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["group", "add", "user", "bob", "admins"])
        .assert()
        .code(0)
        .stdout("");

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/users/bob",
            "GET /organizations/e2e/groups/admins"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn group_add_failed_put_prints_no_success_line() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"username": "bob"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/groups/admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "admins",
            "orgname": "e2e",
            "actors": ["pivotal"],
            "users": ["pivotal"],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/groups/admins"))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({"error": "boom"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["group", "add", "user", "bob", "admins"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(predicate::str::contains("HTTP 500"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/users/bob",
            "GET /organizations/e2e/groups/admins",
            "PUT /organizations/e2e/groups/admins"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn group_remove_puts_the_group_without_the_member() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"username": "bob"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/groups/admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "admins",
            "orgname": "e2e",
            "actors": ["pivotal", "bob"],
            "users": ["pivotal", "bob"],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/groups/admins"))
        .and(body_json(json!({
            "groupname": "admins",
            "orgname": "e2e",
            "actors": {"users": ["pivotal"], "clients": [], "groups": []}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["-y", "group", "remove", "user", "bob", "admins"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "Removed user[bob] from group[admins]",
        ));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/users/bob",
            "GET /organizations/e2e/groups/admins",
            "PUT /organizations/e2e/groups/admins"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn group_remove_declined_confirmation_sends_nothing() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["group", "remove", "user", "bob", "admins"])
        .write_stdin("n\n")
        .assert()
        .code(1);

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn group_members_must_exist_in_the_organization() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    // Unmatched requests get a 404 from wiremock, like a missing org member.
    for (kind, message) in [
        ("user", "user 'nobody' does not exist"),
        ("client", "client 'nobody' does not exist"),
        ("group", "group 'nobody' does not exist"),
    ] {
        mwc(&server, &home, &key)
            .args(["group", "add", kind, "nobody", "devs"])
            .assert()
            .code(1)
            .stderr(predicate::str::contains(message));
    }

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/users/nobody",
            "GET /organizations/e2e/clients/nobody",
            "GET /organizations/e2e/groups/nobody"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_users_group_cannot_be_modified() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    for args in [
        vec!["group", "add", "user", "bob", "users"],
        vec!["group", "remove", "client", "web1", "users"],
    ] {
        mwc(&server, &home, &key)
            .args(args)
            .assert()
            .code(1)
            .stderr(predicate::str::contains("cannot be modified"));
    }

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_group_and_member_names_fail_before_any_request() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    for name in ["..", "a/b", "a b"] {
        mwc(&server, &home, &key)
            .args(["group", "show", name])
            .assert()
            .code(1)
            .stderr(predicate::str::contains("group name"));
    }

    mwc(&server, &home, &key)
        .args(["group", "add", "user", "a b", "devs"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("user name"));

    mwc(&server, &home, &key)
        .args(["group", "add", "user", "bob", ".."])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("group name"));

    assert!(server.received_requests().await.unwrap().is_empty());
}
