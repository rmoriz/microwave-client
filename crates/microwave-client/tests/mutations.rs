#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::Path;

use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::json;
use wiremock::matchers::{body_partial_json, method, path};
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

fn node_body(tags: &serde_json::Value) -> serde_json::Value {
    json!({
        "name": "web1",
        "chef_environment": "_default",
        "run_list": ["recipe[a]"],
        "normal": { "tags": tags }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn from_file_rejects_ruby_objects_with_exit_30() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    let ruby = dir.path().join("web.rb");
    std::fs::write(&ruby, "name 'web'\n").unwrap();
    mwc(&server, &home, &key)
        .args(["role", "from", "file", ruby.to_str().unwrap()])
        .assert()
        .code(30)
        .stderr(predicate::str::contains("JSON"));

    Mock::given(method("POST"))
        .and(path("/organizations/e2e/roles"))
        .and(body_partial_json(json!({"name": "web"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"name": "web"})))
        .mount(&server)
        .await;
    let json_file = dir.path().join("web.json");
    std::fs::write(&json_file, r#"{"name": "web", "run_list": []}"#).unwrap();
    mwc(&server, &home, &key)
        .args(["role", "from", "file", json_file.to_str().unwrap()])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created role[web]"));
}

#[tokio::test(flavor = "multi_thread")]
async fn node_run_list_add_remove_and_set() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(node_body(&json!([]))))
        .mount(&server)
        .await;

    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/nodes/web1"))
        .and(body_partial_json(
            json!({"run_list": ["recipe[a]", "role[web]"], "chef_environment": "_default"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(node_body(&json!([]))))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args(["node", "run_list", "add", "web1", "role[web]"])
        .assert()
        .code(0);

    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/nodes/web1"))
        .and(body_partial_json(json!({"run_list": ["recipe[a]"]})))
        .respond_with(ResponseTemplate::new(200).set_body_json(node_body(&json!([]))))
        .mount(&server)
        .await;
    mwc(&server, &home, &key)
        .args(["node", "run_list", "remove", "web1", "role[web]"])
        .assert()
        .code(0);

    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/nodes/web1"))
        .and(body_partial_json(
            json!({"run_list": ["role[x]", "recipe[y]"]}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(node_body(&json!([]))))
        .mount(&server)
        .await;
    mwc(&server, &home, &key)
        .args(["node", "run_list", "set", "web1", "role[x],recipe[y]"])
        .assert()
        .code(0);
}

#[tokio::test(flavor = "multi_thread")]
async fn role_clear_and_node_environment_set() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/roles/web"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"name": "web", "run_list": ["recipe[a]"]})),
        )
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/roles/web"))
        .and(body_partial_json(json!({"run_list": []})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"name": "web"})))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(node_body(&json!([]))))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/nodes/web1"))
        .and(body_partial_json(json!({"chef_environment": "prod"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(node_body(&json!([]))))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args(["role", "run_list", "clear", "web"])
        .assert()
        .code(0);
    mwc(&server, &home, &key)
        .args(["node", "environment", "set", "web1", "prod"])
        .assert()
        .code(0);
}

#[tokio::test(flavor = "multi_thread")]
async fn delete_prompts_unless_yes() {
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args(["node", "delete", "web1"])
        .write_stdin("n\n")
        .assert()
        .code(1);
    assert_eq!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.method.as_str() == "DELETE")
            .count(),
        0
    );

    mwc(&server, &home, &key)
        .args(["-y", "node", "delete", "web1"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Deleted node[web1]"));
}

#[tokio::test(flavor = "multi_thread")]
async fn tag_create_delete_and_list() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(node_body(&json!(["a"]))))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/nodes/web1"))
        .and(body_partial_json(json!({"normal": {"tags": ["a", "b"]}})))
        .respond_with(ResponseTemplate::new(200).set_body_json(node_body(&json!(["a", "b"]))))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args(["tag", "create", "web1", "a", "b"])
        .assert()
        .code(0);

    mwc(&server, &home, &key)
        .args(["tag", "list", "web1"])
        .assert()
        .code(0)
        .stdout("a\n");

    mwc(&server, &home, &key)
        .args(["tag", "list", "web1", "-F", "json"])
        .assert()
        .code(0)
        .stdout(
            "[
  \"a\"
]
",
        );
}

#[tokio::test(flavor = "multi_thread")]
async fn data_bag_create_from_file_and_delete() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/data"))
        .and(body_partial_json(json!({"name": "secrets"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"uri": "x"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/data/secrets"))
        .and(body_partial_json(
            json!({"id": "item1", "password": "s3cret"}),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"uri": "x"})))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/data/secrets/item1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    mwc(&server, &home, &key)
        .args(["data", "bag", "create", "secrets"])
        .assert()
        .code(0);

    let item = dir.path().join("item1.json");
    std::fs::write(&item, r#"{"password": "s3cret"}"#).unwrap();
    mwc(&server, &home, &key)
        .args([
            "data",
            "bag",
            "from",
            "file",
            "secrets",
            item.to_str().unwrap(),
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Created data_bag_item[item1]"));

    mwc(&server, &home, &key)
        .args(["-y", "data", "bag", "delete", "secrets", "item1"])
        .assert()
        .code(0);
}

#[tokio::test(flavor = "multi_thread")]
async fn from_file_updates_an_existing_object() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(node_body(&json!([]))))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/organizations/e2e/nodes/web1"))
        .and(body_partial_json(json!({"name": "web1"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(node_body(&json!([]))))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let file = dir.path().join("web1.json");
    std::fs::write(&file, r#"{"name":"web1","run_list":[]}"#).unwrap();

    mwc(&server, &home, &key)
        .args(["node", "from", "file", file.to_str().unwrap()])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Updated node[web1]"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method.as_str() == "PUT")
            .count(),
        1
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.method.as_str() == "POST")
            .count(),
        0
    );
}
