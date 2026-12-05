#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::json;
use wiremock::matchers::{body_json, method, path, query_param};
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

fn wire(requests: &[wiremock::Request]) -> Vec<String> {
    requests
        .iter()
        .map(|request| format!("{} {}", request.method.as_str(), request.url.path()))
        .collect()
}

/// A granular ACL with every permission, as Chef Infra Server returns it.
fn granular_acl() -> serde_json::Value {
    json!({
        "create": {"actors": ["pivotal"], "users": ["pivotal"], "clients": [], "groups": []},
        "read": {"actors": ["pivotal", "web1"], "users": ["pivotal"], "clients": ["web1"], "groups": []},
        "update": {"actors": ["pivotal"], "users": ["pivotal"], "clients": [], "groups": []},
        "delete": {"actors": ["pivotal"], "users": ["pivotal"], "clients": [], "groups": []},
        "grant": {"actors": ["pivotal"], "users": ["pivotal"], "clients": [], "groups": []}
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_show_requests_granular_detail_and_drops_actors() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1/_acl"))
        .and(query_param("detail", "granular"))
        .respond_with(ResponseTemplate::new(200).set_body_json(granular_acl()))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["acl", "show", "nodes", "web1"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("\"users\": ["))
        .stdout(predicate::str::contains("\"clients\": ["))
        .stdout(predicate::str::contains("\"actors\"").not());

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["GET /organizations/e2e/nodes/web1/_acl"]);
    assert_eq!(requests[0].url.query(), Some("detail=granular"));
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_add_client_puts_the_permission_body() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"clientname": "web1"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1/_acl"))
        .and(query_param("detail", "granular"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "create": {"users": ["pivotal"], "clients": [], "groups": []},
            "read": {"users": ["pivotal"], "clients": [], "groups": []},
            "update": {"users": ["pivotal"], "clients": [], "groups": []},
            "delete": {"users": ["pivotal"], "clients": [], "groups": []},
            "grant": {"users": ["pivotal"], "clients": [], "groups": []}
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/nodes/web1/_acl/read"))
        .and(body_json(json!({
            "read": {
                "actors": [],
                "users": ["pivotal"],
                "clients": ["web1"],
                "groups": []
            }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "read": {"users": ["pivotal"], "clients": ["web1"]}
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["acl", "add", "client", "web1", "nodes", "web1", "read"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "Adding 'web1' to 'read' ACE of 'web1'",
        ));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/clients/web1",
            "GET /organizations/e2e/nodes/web1/_acl",
            "PUT /organizations/e2e/nodes/web1/_acl/read"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_add_skips_the_put_when_the_member_is_present() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"clientname": "web1"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1/_acl"))
        .respond_with(ResponseTemplate::new(200).set_body_json(granular_acl()))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["acl", "add", "client", "web1", "nodes", "web1", "read"])
        .assert()
        .code(0)
        .stdout("");

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/clients/web1",
            "GET /organizations/e2e/nodes/web1/_acl"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_add_applies_every_requested_permission() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"clientname": "web1"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1/_acl"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "create": {"users": ["pivotal"], "clients": [], "groups": []},
            "read": {"users": ["pivotal"], "clients": [], "groups": []},
            "update": {"users": ["pivotal"], "clients": [], "groups": []},
            "delete": {"users": ["pivotal"], "clients": [], "groups": []},
            "grant": {"users": ["pivotal"], "clients": [], "groups": []}
        })))
        .mount(&server)
        .await;
    for permission in ["create", "update"] {
        Mock::given(method("PUT"))
            .and(path(format!(
                "/organizations/e2e/nodes/web1/_acl/{permission}"
            )))
            .and(body_json(json!({
                permission: {
                    "actors": [],
                    "users": ["pivotal"],
                    "clients": ["web1"],
                    "groups": []
                }
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;
    }

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "acl",
            "add",
            "client",
            "web1",
            "nodes",
            "web1",
            "create,update",
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "Adding 'web1' to 'create' ACE of 'web1'",
        ))
        .stdout(predicate::str::contains(
            "Adding 'web1' to 'update' ACE of 'web1'",
        ));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/clients/web1",
            "GET /organizations/e2e/nodes/web1/_acl",
            "PUT /organizations/e2e/nodes/web1/_acl/create",
            "PUT /organizations/e2e/nodes/web1/_acl/update"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_add_refuses_user_members_before_any_request() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["acl", "add", "user", "bob", "nodes", "web1", "read"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("only accepts a client or a group"));

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_remove_from_a_legacy_ace_writes_actors_and_groups() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"clientname": "web1"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1/_acl"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "read": {"actors": ["pivotal", "web1"]}
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/nodes/web1/_acl/read"))
        .and(body_json(json!({
            "read": {"actors": ["pivotal"], "groups": []}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["acl", "remove", "client", "web1", "nodes", "web1", "read"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "Removing 'web1' from 'read' ACE of 'web1'",
        ));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/clients/web1",
            "GET /organizations/e2e/nodes/web1/_acl",
            "PUT /organizations/e2e/nodes/web1/_acl/read"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_remove_user_puts_the_users_list() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"username": "bob"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1/_acl"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "read": {"users": ["pivotal", "bob"], "clients": ["web1"], "groups": []}
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/nodes/web1/_acl/read"))
        .and(body_json(json!({
            "read": {
                "actors": [],
                "users": ["pivotal"],
                "clients": ["web1"],
                "groups": []
            }
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["acl", "remove", "user", "bob", "nodes", "web1", "read"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "Removing 'bob' from 'read' ACE of 'web1'",
        ));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/users/bob",
            "GET /organizations/e2e/nodes/web1/_acl",
            "PUT /organizations/e2e/nodes/web1/_acl/read"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn pivotal_and_admins_cannot_lose_grant() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    for (kind, name) in [
        ("client", "pivotal"),
        ("user", "pivotal"),
        ("group", "admins"),
    ] {
        // `user` is not accepted by add, but remove accepts it.
        if kind == "client" || kind == "group" {
            mwc(&server, &home, &key)
                .args([
                    "acl", "bulk", "remove", kind, name, "nodes", "web.*", "grant",
                ])
                .assert()
                .code(1)
                .stderr(predicate::str::contains(name))
                .stderr(predicate::str::contains("cannot be modified"));
        }
        mwc(&server, &home, &key)
            .args(["acl", "remove", kind, name, "nodes", "web1", "grant"])
            .assert()
            .code(1)
            .stderr(predicate::str::contains(name))
            .stderr(predicate::str::contains("cannot be modified"));
    }

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_bulk_refuses_containers_and_groups_before_any_request() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    for object_type in ["containers", "groups"] {
        mwc(&server, &home, &key)
            .args([
                "acl",
                "bulk",
                "remove",
                "client",
                "web1",
                object_type,
                ".*",
                "read",
            ])
            .assert()
            .code(1)
            .stderr(predicate::str::contains(format!(
                "bulk modifying the ACL of {object_type} is not permitted"
            )));
    }

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_bulk_declined_confirmation_sends_no_write() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"clientname": "web1"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "web1": "http://chef/organizations/e2e/nodes/web1",
            "web2": "http://chef/organizations/e2e/nodes/web2",
            "db1": "http://chef/organizations/e2e/nodes/db1"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "acl", "bulk", "remove", "client", "web1", "nodes", "web.*", "read",
        ])
        .write_stdin("n\n")
        .assert()
        .code(1)
        .stdout(predicate::str::contains(
            "The ACL of the following nodes will be modified:",
        ))
        .stdout(predicate::str::contains("web1\n"))
        .stdout(predicate::str::contains("web2\n"))
        .stdout(predicate::str::contains("db1").not());

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/clients/web1",
            "GET /organizations/e2e/nodes"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_bulk_no_match_prints_a_message_and_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"clientname": "web1"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "web1": "http://chef/organizations/e2e/nodes/web1"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "acl", "bulk", "remove", "client", "web1", "nodes", "cache-.*", "read",
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "No nodes match the expression /cache-.*/",
        ));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/clients/web1",
            "GET /organizations/e2e/nodes"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_bulk_add_modifies_each_selected_object() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"clientname": "web1"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "web1": "http://chef/organizations/e2e/nodes/web1",
            "web2": "http://chef/organizations/e2e/nodes/web2"
        })))
        .mount(&server)
        .await;
    for name in ["web1", "web2"] {
        Mock::given(method("GET"))
            .and(path(format!("/organizations/e2e/nodes/{name}/_acl")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "create": {"users": ["pivotal"], "clients": [], "groups": []}
            })))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path(format!("/organizations/e2e/nodes/{name}/_acl/create")))
            .and(body_json(json!({
                "create": {
                    "actors": [],
                    "users": ["pivotal"],
                    "clients": ["web1"],
                    "groups": []
                }
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;
    }

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "-y", "acl", "bulk", "add", "client", "web1", "nodes", "web.*", "create",
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "Adding 'web1' to 'create' ACE of 'web1'",
        ))
        .stdout(predicate::str::contains(
            "Adding 'web1' to 'create' ACE of 'web2'",
        ));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/e2e/clients/web1",
            "GET /organizations/e2e/nodes",
            "GET /organizations/e2e/nodes/web1/_acl",
            "PUT /organizations/e2e/nodes/web1/_acl/create",
            "GET /organizations/e2e/nodes/web2/_acl",
            "PUT /organizations/e2e/nodes/web2/_acl/create"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn acl_missing_members_and_names_fail_before_any_write() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    // Unmatched requests get a 404 from wiremock, like a missing org member.
    mwc(&server, &home, &key)
        .args(["acl", "add", "client", "nobody", "nodes", "web1", "read"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "client 'nobody' does not exist in the organization",
        ));

    for name in ["..", "a/b", "a b"] {
        mwc(&server, &home, &key)
            .args(["acl", "show", "nodes", name])
            .assert()
            .code(1)
            .stderr(predicate::str::contains("object name"));
    }

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["GET /organizations/e2e/clients/nobody"]);
}
