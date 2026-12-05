#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use serde_json::json;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY_PEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/key.pem"
));

struct Env {
    home: PathBuf,
    config: PathBuf,
    log: PathBuf,
    stdin: PathBuf,
}

fn setup(dir: &Path, server_url: &str) -> Env {
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let secret = dir.join("secret");
    std::fs::write(&secret, b"DATA-BAG-SECRET").unwrap();
    let config = dir.join("knife.rb");
    std::fs::write(
        &config,
        format!(
            "node_name \"admin\"\nclient_key \"{}\"\nchef_server_url {server_url:?}\nknife[:secret_file] = \"{}\"\n",
            dir.join("admin.pem").display(),
            secret.display(),
        ),
    )
    .unwrap();
    std::fs::write(dir.join("admin.pem"), KEY_PEM).unwrap();

    let log = dir.join("ssh.log");
    let stdin = dir.join("ssh.stdin");
    let script = home.join("ssh");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$MWC_TEST_SSH_LOG\"\ncat > \"$MWC_TEST_SSH_STDIN\"\nexit \"${MWC_TEST_SSH_EXIT:-0}\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    Env {
        home,
        config,
        log,
        stdin,
    }
}

fn mwc(env: &Env) -> Command {
    let mut command = Command::cargo_bin("mwc").unwrap();
    command
        .env("HOME", &env.home)
        .current_dir(&env.home)
        .env("MWC_SSH", env.home.join("ssh"))
        .env("MWC_TEST_SSH_LOG", &env.log)
        .env("MWC_TEST_SSH_STDIN", &env.stdin)
        .env_remove("CHEF_PROFILE")
        .env_remove("CHEF_CREDENTIALS_FILE")
        .env_remove("KNIFE_HOME")
        .env_remove("MWC_TEST_SSH_EXIT");
    command
}

async fn mount_absent(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(server)
        .await;
}

async fn mount_create(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/clients"))
        .and(body_json(json!({"name": "web1", "create_key": true})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"private_key": KEY_PEM})))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/nodes"))
        .and(header("X-Ops-UserId", "web1"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(server)
        .await;
}

async fn mount_success(server: &MockServer) {
    mount_absent(server).await;
    mount_create(server).await;
}

#[tokio::test]
async fn creates_the_client_and_node_then_bootstraps_over_ssh() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let env = setup(dir.path(), &format!("{}/organizations/e2e", server.uri()));
    mount_absent(&server).await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/clients"))
        .and(body_json(json!({"name": "web1", "create_key": true})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"private_key": KEY_PEM})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/nodes"))
        .and(header("X-Ops-UserId", "web1"))
        .and(body_json(json!({
            "name": "web1",
            "run_list": ["role[base]"],
            "normal": {"tier": "web", "tags": ["web"]}
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;

    let output = mwc(&env)
        .args([
            "-c",
            env.config.to_str().unwrap(),
            "bootstrap",
            "alice@web1",
            "-N",
            "web1",
            "-r",
            "role[base]",
            "--tags",
            "web",
            "-j",
            r#"{"tier":"web"}"#,
            "-G",
            "bastion",
            "-p",
            "2222",
            "-i",
            "/keys/id",
            "-A",
        ])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "status={:?}\nstdout={stdout}\nstderr={stderr}",
        output.status
    );
    assert!(stdout.contains("Bootstrapped web1"), "{stdout}");
    assert!(!stdout.contains("DATA-BAG-SECRET"), "{stdout}");
    assert!(!stderr.contains("DATA-BAG-SECRET"), "{stderr}");
    assert!(!stdout.contains("BEGIN RSA PRIVATE KEY"), "{stdout}");
    assert!(!stderr.contains("BEGIN RSA PRIVATE KEY"), "{stderr}");

    let argv = std::fs::read_to_string(&env.log).unwrap();
    assert!(argv.contains("alice@web1"), "{argv}");
    assert!(argv.contains("sudo -n sh -s"), "{argv}");
    assert!(argv.contains("-J bastion"), "{argv}");
    assert!(argv.contains("-p 2222"), "{argv}");
    assert!(argv.contains("-i /keys/id"), "{argv}");
    assert!(argv.contains("-A"), "{argv}");

    let raw_stdin = std::fs::read_to_string(&env.stdin).unwrap();
    assert!(
        raw_stdin.contains("cinc-client -j /etc/cinc/first-boot.json"),
        "{raw_stdin}"
    );
    assert!(
        raw_stdin.contains("write_file '/etc/cinc/encrypted_data_bag_secret' 600"),
        "{raw_stdin}"
    );
    assert!(!raw_stdin.contains("chef-client"), "{raw_stdin}");
    assert!(
        !raw_stdin.contains("DATA-BAG-SECRET"),
        "secret leaked: {raw_stdin}"
    );
}

#[tokio::test]
async fn a_remote_exit_status_is_propagated() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let env = setup(dir.path(), &format!("{}/organizations/e2e", server.uri()));
    mount_success(&server).await;

    mwc(&env)
        .env("MWC_TEST_SSH_EXIT", "9")
        .args([
            "-c",
            env.config.to_str().unwrap(),
            "bootstrap",
            "web1",
            "-N",
            "web1",
        ])
        .assert()
        .code(9);
}

#[tokio::test]
async fn declining_the_client_keeps_both_objects() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let env = setup(dir.path(), &format!("{}/organizations/e2e", server.uri()));

    let node = Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"name": "web1"})))
        .expect(1)
        .mount_as_scoped(&server)
        .await;
    let client = Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"name": "web1"})))
        .expect(1)
        .mount_as_scoped(&server)
        .await;
    Mock::given(method("DELETE"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;

    mwc(&env)
        .args([
            "-c",
            env.config.to_str().unwrap(),
            "bootstrap",
            "web1",
            "-N",
            "web1",
        ])
        .write_stdin("y\nn\n")
        .assert()
        .code(1);

    drop(node);
    drop(client);
    server.verify().await;
    assert!(!env.log.exists());
}

#[tokio::test]
async fn json_attributes_run_list_is_used_when_no_flag_is_given() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let env = setup(dir.path(), &format!("{}/organizations/e2e", server.uri()));
    mount_absent(&server).await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/clients"))
        .and(body_json(json!({"name": "web1", "create_key": true})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"private_key": KEY_PEM})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/nodes"))
        .and(header("X-Ops-UserId", "web1"))
        .and(body_json(json!({
            "name": "web1",
            "run_list": ["role[from-json]"],
            "normal": {}
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;

    mwc(&env)
        .args([
            "-c",
            env.config.to_str().unwrap(),
            "bootstrap",
            "web1",
            "-N",
            "web1",
            "-j",
            r#"{"run_list":["role[from-json]"]}"#,
        ])
        .assert()
        .code(0);
}

#[tokio::test]
async fn a_failed_node_creation_deletes_the_new_client() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let env = setup(dir.path(), &format!("{}/organizations/e2e", server.uri()));
    mount_absent(&server).await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/clients"))
        .and(body_json(json!({"name": "web1", "create_key": true})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"private_key": KEY_PEM})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/organizations/e2e/nodes"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    mwc(&env)
        .args([
            "-c",
            env.config.to_str().unwrap(),
            "bootstrap",
            "web1",
            "-N",
            "web1",
        ])
        .assert()
        .code(1);

    server.verify().await;
}

#[tokio::test]
async fn yes_deletes_existing_objects_before_creating_them() {
    let dir = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let env = setup(dir.path(), &format!("{}/organizations/e2e", server.uri()));

    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"name": "web1"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"name": "web1"})))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/nodes/web1"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/organizations/e2e/clients/web1"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    mount_create(&server).await;

    mwc(&env)
        .args([
            "-c",
            env.config.to_str().unwrap(),
            "-y",
            "bootstrap",
            "web1",
            "-N",
            "web1",
        ])
        .assert()
        .code(0);
    server.verify().await;
}
