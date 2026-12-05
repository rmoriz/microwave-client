#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::json;
use wiremock::matchers::{body_json, body_partial_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY_PEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/key.pem"
));

/// `GET /organizations/moriz/users` captured from a Chef server.
const ORG_USERS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/admin/org-users.json"
));

/// `GET /users` captured from a Chef server.
const ROOT_USERS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/admin/root-users.json"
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

fn editor_script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

#[tokio::test(flavor = "multi_thread")]
async fn user_list_is_org_scoped_and_names_only_by_default() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/users"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "bob": "http://chef/users/bob",
            "alice": "http://chef/users/alice"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "list"])
        .assert()
        .code(0)
        .stdout("alice\nbob\n");

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url.path(), "/organizations/e2e/users");
    assert_eq!(requests[0].url.query(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn user_list_reads_the_array_shape_from_the_organization_endpoint() {
    let server = MockServer::start().await;
    let fixture: serde_json::Value = serde_json::from_str(ORG_USERS).unwrap();
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/users"))
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "list"])
        .assert()
        .code(0)
        .stdout("admin\n");

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url.path(), "/organizations/e2e/users");
}

#[tokio::test(flavor = "multi_thread")]
async fn user_list_with_uri_synthesizes_uris_for_the_array_shape() {
    let server = MockServer::start().await;
    let fixture: serde_json::Value = serde_json::from_str(ORG_USERS).unwrap();
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/users"))
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let expected = format!("admin: {}/organizations/e2e/users/admin\n", server.uri());

    mwc(&server, &home, &key)
        .args(["user", "list", "-w"])
        .assert()
        .code(0)
        .stdout(expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn user_list_reads_the_root_map_shape() {
    let server = MockServer::start().await;
    let fixture: serde_json::Value = serde_json::from_str(ROOT_USERS).unwrap();
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/users"))
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "list", "-w"])
        .assert()
        .code(0)
        .stdout("admin: https://chef.moriz.net/users/admin\npivotal: https://chef.moriz.net/users/pivotal\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn user_list_all_users_requests_verbose_hashes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/users"))
        .and(query_param("verbose", "true"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "bob": {
                "username": "bob",
                "display_name": "Bob",
                "email": "bob@example.com"
            }
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "list", "--all-users"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("bob@example.com"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].url.query(), Some("verbose=true"));
}

#[tokio::test(flavor = "multi_thread")]
async fn user_show_uses_the_root_base_and_can_add_organizations() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "bob",
            "display_name": "Bob",
            "email": "bob@example.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/bob/organizations"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"organization": {"name": "e2e"}},
            {"organization": {"name": "other"}}
        ])))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "show", "bob"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("\"username\": \"bob\"")
                .and(predicate::str::contains("bob@example.com")),
        );

    mwc(&server, &home, &key)
        .args(["user", "show", "bob", "--with-orgs"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("\"organizations\"")
                .and(predicate::str::contains("\"e2e\""))
                .and(predicate::str::contains("\"other\"")),
        );

    let requests = server.received_requests().await.unwrap();
    // Nothing was sent to the organization base.
    assert!(requests
        .iter()
        .all(|request| !request.url.path().starts_with("/organizations/")));
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.url.path() == "/users/bob/organizations")
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_create_posts_to_the_root_and_retries_with_api_version_0() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/users"))
        .and(header("x-ops-server-api-version", "1"))
        .and(body_partial_json(json!({
            "username": "bob",
            "display_name": "bob",
            "email": "bob@example.com",
            "password": "s3cret",
            "create_key": true
        })))
        .respond_with(
            ResponseTemplate::new(406).set_body_json(json!({"error": "unsupported API version"})),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/users"))
        .and(header("x-ops-server-api-version", "0"))
        .and(body_partial_json(json!({
            "username": "bob",
            "email": "bob@example.com",
            "create_key": true
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": "http://chef/users/bob",
            "chef_key": {
                "name": "default",
                "private_key": "-----BEGIN RSA PRIVATE KEY-----\nnew\n-----END RSA PRIVATE KEY-----\n"
            }
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let out = dir.path().join("bob.pem");

    mwc(&server, &home, &key)
        .args([
            "user",
            "create",
            "bob",
            "--email",
            "bob@example.com",
            "--password",
            "s3cret",
            "-f",
            out.to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created bob"));

    let written = std::fs::read_to_string(&out).unwrap();
    assert!(written.contains("BEGIN RSA PRIVATE KEY"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&out).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    let requests = server.received_requests().await.unwrap();
    let posts: Vec<_> = requests
        .iter()
        .filter(|request| request.method.as_str() == "POST")
        .collect();
    assert_eq!(posts.len(), 2, "{requests:?}");
    assert_eq!(posts[0].url.path(), "/users");
    assert_eq!(posts[1].url.path(), "/users");
    assert_eq!(
        posts[0]
            .headers
            .get("x-ops-server-api-version")
            .unwrap()
            .to_str()
            .unwrap(),
        "1"
    );
    assert_eq!(
        posts[1]
            .headers
            .get("x-ops-server-api-version")
            .unwrap()
            .to_str()
            .unwrap(),
        "0"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_create_reads_the_password_from_stdin_when_prompted() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/users"))
        .and(body_partial_json(json!({
            "username": "bob",
            "email": "bob@example.com",
            "password": "piped"
        })))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(json!({"uri": "http://chef/users/bob"})),
        )
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "user",
            "create",
            "bob",
            "--email",
            "bob@example.com",
            "--prompt-for-password",
        ])
        .write_stdin("piped\n")
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created bob"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["POST /users"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn user_create_print_after_redacts_the_generated_private_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/users"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": "http://chef/users/bob",
            "chef_key": {
                "name": "default",
                "private_key": "-----BEGIN RSA PRIVATE KEY-----\nsecret\n-----END RSA PRIVATE KEY-----\n"
            }
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let out = dir.path().join("bob.pem");

    mwc(&server, &home, &key)
        .args([
            "user",
            "create",
            "bob",
            "--email",
            "bob@example.com",
            "--password",
            "s3cret",
            "-f",
            out.to_str().unwrap(),
            "--print-after",
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created bob"))
        .stdout(predicate::str::contains("BEGIN RSA PRIVATE KEY").not())
        .stdout(predicate::str::contains("private_key").not())
        .stdout(predicate::str::contains("chef_key").not());

    // The key still reached the explicitly requested file.
    assert!(std::fs::read_to_string(&out)
        .unwrap()
        .contains("BEGIN RSA PRIVATE KEY"));
}

#[tokio::test(flavor = "multi_thread")]
async fn user_create_verbose_logging_redacts_the_password() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/users"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"uri": "x"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "-VVV",
            "user",
            "create",
            "bob",
            "--email",
            "bob@example.com",
            "--password",
            "s3cret",
        ])
        .assert()
        .code(0)
        .stderr(predicate::str::contains("body:"))
        .stderr(predicate::str::contains("s3cret").not())
        .stderr(predicate::str::contains("password").not());
}

#[tokio::test(flavor = "multi_thread")]
async fn user_edit_puts_the_edited_object_including_unknown_fields() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "bob",
            "display_name": "Bob",
            "email": "bob@example.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/users/bob"))
        .and(body_json(json!({
            "username": "bob",
            "display_name": "Robert",
            "email": "bob@example.com",
            "external_authentication_uid": "uid-1"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"uri": "x"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = editor_script(
        dir.path(),
        "edit.sh",
        "printf '{\"username\":\"bob\",\"display_name\":\"Robert\",\"email\":\"bob@example.com\",\"external_authentication_uid\":\"uid-1\"}' > \"$1\"",
    );

    mwc(&server, &home, &key)
        .env("EDITOR", &editor)
        .args(["user", "edit", "bob"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Saved bob."));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method.as_str() == "PUT")
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_edit_unchanged_sends_no_put() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "bob",
            "display_name": "Bob",
            "email": "bob@example.com"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let editor = editor_script(dir.path(), "unchanged.sh", "exit 0");

    mwc(&server, &home, &key)
        .env("EDITOR", &editor)
        .args(["user", "edit", "bob"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("User unchanged, not saving."));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method.as_str() == "PUT")
            .count(),
        0
    );
}

fn wire(requests: &[wiremock::Request]) -> Vec<String> {
    requests
        .iter()
        .map(|request| format!("{} {}", request.method.as_str(), request.url.path()))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn user_delete_refuses_an_admin_group_member_without_remove_from_admin_groups() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob/organizations"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([{"organization": {"name": "acme"}}])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/acme/groups/admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "admins",
            "orgname": "acme",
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
        .args(["-y", "user", "delete", "bob"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("- acme"))
        .stderr(predicate::str::contains("--remove-from-admin-groups"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /users/bob/organizations",
            "GET /organizations/acme/groups/admins"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_delete_fails_closed_on_a_malformed_organization_list() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob/organizations"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"organizations": []})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["-y", "user", "delete", "bob"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("neither a list nor null"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["GET /users/bob/organizations"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn user_delete_remove_from_admin_groups_precedes_disassociation_and_deletion() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob/organizations"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([{"organization": {"name": "acme"}}])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/acme/groups/admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "admins",
            "orgname": "acme",
            "actors": ["pivotal", "bob"],
            "users": ["pivotal", "bob"],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/acme/groups/admins"))
        .and(body_json(json!({
            "groupname": "admins",
            "orgname": "acme",
            "actors": {"users": ["pivotal"], "clients": [], "groups": []}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/acme/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["-y", "user", "delete", "bob", "-R"])
        .assert()
        .code(0)
        .stderr(predicate::str::contains(
            "Removing bob from admins group of 'acme'",
        ));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /users/bob/organizations",
            "GET /organizations/acme/groups/admins",
            "PUT /organizations/acme/groups/admins",
            "DELETE /organizations/acme/users/bob",
            "DELETE /users/bob"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_delete_refuses_to_empty_the_admins_group() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob/organizations"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([{"organization": {"name": "acme"}}])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/acme/groups/admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "admins",
            "orgname": "acme",
            "actors": ["bob"],
            "users": ["bob"],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["-y", "user", "delete", "bob", "-R"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("only member"))
        .stderr(predicate::str::contains("- acme"));

    let requests = server.received_requests().await.unwrap();
    assert!(requests
        .iter()
        .all(|request| request.method.as_str() == "GET"));
}

#[tokio::test(flavor = "multi_thread")]
async fn user_delete_declined_confirmation_sends_nothing() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "delete", "bob"])
        .write_stdin("n\n")
        .assert()
        .code(1);

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn user_delete_without_disassociation_only_deletes_the_root_user() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["-y", "user", "delete", "bob", "--no-disassociate-user"])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["DELETE /users/bob"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn user_password_puts_the_merged_user_object_with_the_password_and_recovery_flag() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "bob",
            "display_name": "Bob",
            "first_name": "",
            "last_name": "",
            "email": "bob@example.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/users/bob"))
        .and(body_json(json!({
            "username": "bob",
            "display_name": "Bob",
            "first_name": "",
            "last_name": "",
            "email": "bob@example.com",
            "password": "s3cret",
            "recovery_authentication_enabled": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/users/bob"))
        .and(body_json(json!({
            "username": "bob",
            "display_name": "Bob",
            "first_name": "",
            "last_name": "",
            "email": "bob@example.com",
            "recovery_authentication_enabled": false
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "password", "bob", "s3cret"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "Authentication info updated for bob.",
        ));

    mwc(&server, &home, &key)
        .args(["user", "password", "bob", "--enable-external-auth"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "Authentication info updated for bob.",
        ));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /users/bob",
            "PUT /users/bob",
            "GET /users/bob",
            "PUT /users/bob"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_password_reads_the_password_from_stdin_when_prompted() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "bob",
            "display_name": "Bob",
            "email": "bob@example.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/users/bob"))
        .and(body_json(json!({
            "username": "bob",
            "display_name": "Bob",
            "email": "bob@example.com",
            "password": "piped",
            "recovery_authentication_enabled": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "password", "bob", "--prompt-for-password"])
        .write_stdin("piped\n")
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "Authentication info updated for bob.",
        ));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["GET /users/bob", "PUT /users/bob"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn user_password_rejects_missing_or_conflicting_arguments() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "password", "bob"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("You must pass two arguments"));

    mwc(&server, &home, &key)
        .args([
            "user",
            "password",
            "bob",
            "s3cret",
            "--enable-external-auth",
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "--enable-external-auth cannot be passed with a password",
        ));

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn user_reregister_writes_a_version_zero_key_to_the_file_only() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "bob",
            "display_name": "Bob",
            "email": "bob@example.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/users/bob"))
        .and(header("x-ops-server-api-version", "0"))
        .and(body_json(json!({
            "username": "bob",
            "display_name": "Bob",
            "email": "bob@example.com",
            "private_key": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "private_key": "-----BEGIN RSA PRIVATE KEY-----\nnew\n-----END RSA PRIVATE KEY-----\n"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let out = dir.path().join("bob.pem");

    mwc(&server, &home, &key)
        .args(["user", "reregister", "bob", "-f", out.to_str().unwrap()])
        .assert()
        .code(0)
        .stdout("");

    let written = std::fs::read_to_string(&out).unwrap();
    assert!(written.contains("BEGIN RSA PRIVATE KEY"), "{written}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&out).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["GET /users/bob", "PUT /users/bob"]);
    assert_eq!(
        requests[1]
            .headers
            .get("x-ops-server-api-version")
            .unwrap()
            .to_str()
            .unwrap(),
        "0"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_reregister_prints_the_key_to_stdout_without_a_file() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "username": "bob",
            "display_name": "Bob",
            "email": "bob@example.com"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "private_key": "-----BEGIN RSA PRIVATE KEY-----\nnew\n-----END RSA PRIVATE KEY-----\n"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["user", "reregister", "bob"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("BEGIN RSA PRIVATE KEY"));
}

#[tokio::test(flavor = "multi_thread")]
async fn user_create_with_orgname_associates_and_accepts_the_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/users"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": "http://chef/users/bob",
            "chef_key": {
                "name": "default",
                "private_key": "-----BEGIN RSA PRIVATE KEY-----\nnew\n-----END RSA PRIVATE KEY-----\n"
            }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/acme/association_requests"))
        .and(body_json(json!({"user": "bob"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": "http://chef/organizations/acme/association_requests/abc123"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/users/bob/association_requests/abc123"))
        .and(body_json(json!({"response": "accept"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let out = dir.path().join("bob.pem");

    mwc(&server, &home, &key)
        .args([
            "user",
            "create",
            "bob",
            "--email",
            "bob@example.com",
            "--password",
            "s3cret",
            "--orgname",
            "acme",
            "-f",
            out.to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created bob"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "POST /users",
            "POST /organizations/acme/association_requests",
            "PUT /users/bob/association_requests/abc123"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_create_with_orgname_keeps_the_key_when_association_fails() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/users"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": "http://chef/users/bob",
            "chef_key": {
                "name": "default",
                "private_key": "-----BEGIN RSA PRIVATE KEY-----\nnew\n-----END RSA PRIVATE KEY-----\n"
            }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/typo/association_requests"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({"error": "organization not found"})),
        )
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let out = dir.path().join("bob.pem");

    mwc(&server, &home, &key)
        .args([
            "user",
            "create",
            "bob",
            "--email",
            "bob@example.com",
            "--password",
            "s3cret",
            "--orgname",
            "typo",
            "-f",
            out.to_str().unwrap(),
        ])
        .assert()
        .code(1)
        .stdout(predicate::str::contains("Created bob"));

    // The account exists, so the generated key must have been saved even
    // though the association request failed.
    assert!(std::fs::read_to_string(&out)
        .unwrap()
        .contains("BEGIN RSA PRIVATE KEY"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "POST /users",
            "POST /organizations/typo/association_requests"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn user_dissociate_deletes_the_org_membership() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["-y", "user", "dissociate", "bob"])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(wire(&requests), ["DELETE /organizations/e2e/users/bob"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn org_user_add_admin_associates_and_adds_both_admin_groups() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/organizations/acme/association_requests"))
        .and(body_json(json!({"user": "bob"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uri": "http://chef/organizations/acme/association_requests/abc123"
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/users/bob/association_requests/abc123"))
        .and(body_json(json!({"response": "accept"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/acme/groups/admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "admins",
            "orgname": "acme",
            "actors": ["pivotal"],
            "users": ["pivotal"],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/acme/groups/admins"))
        .and(body_json(json!({
            "groupname": "admins",
            "orgname": "acme",
            "actors": {"users": ["pivotal", "bob"], "clients": [], "groups": []}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/acme/groups/billing-admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "billing-admins",
            "orgname": "acme",
            "actors": [],
            "users": [],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/acme/groups/billing-admins"))
        .and(body_json(json!({
            "groupname": "billing-admins",
            "orgname": "acme",
            "actors": {"users": ["bob"], "clients": [], "groups": []}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["org", "user", "add", "acme", "bob", "--admin"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "User bob is added to admins and billing-admins group",
        ));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "POST /organizations/acme/association_requests",
            "PUT /users/bob/association_requests/abc123",
            "GET /organizations/acme/groups/admins",
            "PUT /organizations/acme/groups/admins",
            "GET /organizations/acme/groups/billing-admins",
            "PUT /organizations/acme/groups/billing-admins"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn org_user_remove_force_removes_admin_groups_then_dissociates() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/acme/groups/admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "admins",
            "orgname": "acme",
            "actors": ["bob", "pivotal"],
            "users": ["bob", "pivotal"],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/acme/groups/admins"))
        .and(body_json(json!({
            "groupname": "admins",
            "orgname": "acme",
            "actors": {"users": ["pivotal"], "clients": [], "groups": []}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/acme/groups/billing-admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "billing-admins",
            "orgname": "acme",
            "actors": ["bob"],
            "users": ["bob"],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/acme/groups/billing-admins"))
        .and(body_json(json!({
            "groupname": "billing-admins",
            "orgname": "acme",
            "actors": {"users": [], "clients": [], "groups": []}
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/acme/users/bob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["-y", "org", "user", "remove", "acme", "bob", "--force"])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        wire(&requests),
        [
            "GET /organizations/acme/groups/admins",
            "PUT /organizations/acme/groups/admins",
            "GET /organizations/acme/groups/billing-admins",
            "PUT /organizations/acme/groups/billing-admins",
            "DELETE /organizations/acme/users/bob"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn org_user_remove_force_refuses_to_empty_the_admins_group() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/acme/groups/admins"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "groupname": "admins",
            "orgname": "acme",
            "actors": ["bob"],
            "users": ["bob"],
            "clients": [],
            "groups": []
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["-y", "org", "user", "remove", "acme", "bob", "--force"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("leave it empty"));

    let requests = server.received_requests().await.unwrap();
    assert!(requests
        .iter()
        .all(|request| request.method.as_str() == "GET"));
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_user_names_fail_before_any_request() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    for name in ["..", "a/b", "a b"] {
        mwc(&server, &home, &key)
            .args(["user", "show", name])
            .assert()
            .code(1)
            .stderr(predicate::str::contains("user name"));
    }

    assert!(server.received_requests().await.unwrap().is_empty());
}
