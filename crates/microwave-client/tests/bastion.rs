#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
mod common;

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use common::start_socks5;
use predicates::prelude::*;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY_PEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/key.pem"
));

struct Env {
    home: PathBuf,
    config: PathBuf,
    log: PathBuf,
    marker: PathBuf,
    script: PathBuf,
}

fn setup(dir: &Path, port: u16, server_url: &str) -> Env {
    setup_config(dir, Some(port), server_url)
}

fn setup_without_port(dir: &Path, server_url: &str) -> Env {
    setup_config(dir, None, server_url)
}

fn setup_config(dir: &Path, port: Option<u16>, server_url: &str) -> Env {
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let config = dir.join("knife.rb");
    let port_line = port
        .map(|port| format!("knife[:bastion_local_port] = {port}\n"))
        .unwrap_or_default();
    std::fs::write(
        &config,
        format!(
            "chef_server_url {server_url:?}\nknife[:bastion_host] = \"bastion.example.net\"\nknife[:bastion_user] = \"alice\"\n{port_line}"
        ),
    )
    .unwrap();

    let log = dir.join("ssh.log");
    let marker = dir.join("ssh.marker");
    let script = dir.join("ssh");
    // Mimics OpenSSH: `-O check` only succeeds while the master is alive, a
    // master is never created on a control socket path that already exists
    // ("ControlSocket ... already exists, disabling multiplexing"), and
    // `ExitOnForwardFailure=yes` makes the start fail when the SOCKS port is
    // already bound (signalled with MWC_TEST_BUSY_PORT).
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$MWC_TEST_SSH_LOG\"\ncase \"$*\" in\n  *\"-O check\"*) [ -f \"$MWC_TEST_SSH_MARKER\" ] && exit 0 || exit 1 ;;\n  *\"-O exit\"*) rm -f \"$MWC_TEST_SSH_MARKER\"; exit 0 ;;\nesac\nsock=\"\"\nport=\"\"\nprevious=\"\"\nfor argument in \"$@\"; do\n  [ \"$previous\" = \"-S\" ] && sock=\"$argument\"\n  [ \"$previous\" = \"-D\" ] && port=\"${argument##*:}\"\n  previous=\"$argument\"\ndone\nif [ -n \"${MWC_TEST_BUSY_PORT:-}\" ] && [ \"$port\" = \"$MWC_TEST_BUSY_PORT\" ]; then\n  echo \"bind [127.0.0.1]:$port: Address already in use\" >&2\n  exit 255\nfi\nif [ -n \"$sock\" ] && [ -e \"$sock\" ]; then\n  echo \"ControlSocket $sock already exists, disabling multiplexing\" >&2\n  exit 0\nfi\ntouch \"$MWC_TEST_SSH_MARKER\"\nexit 0\n",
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
        marker,
        script,
    }
}

fn mwc(env: &Env) -> Command {
    let mut command = Command::cargo_bin("mwc").unwrap();
    command
        .env("HOME", &env.home)
        .current_dir(&env.home)
        .env("MWC_SSH", &env.script)
        .env("MWC_TEST_SSH_LOG", &env.log)
        .env("MWC_TEST_SSH_MARKER", &env.marker)
        .env_remove("CHEF_PROFILE")
        .env_remove("CHEF_CREDENTIALS_FILE")
        .env_remove("KNIFE_HOME")
        .env_remove("CHEF_USER")
        .env_remove("USER")
        .env_remove("LOGNAME")
        .env_remove("MWC_BASTION_AUTO_START");
    command
}

impl Drop for Env {
    fn drop(&mut self) {
        // The private /tmp socket directory is keyed by this temp HOME.
        if let Ok(path) =
            microwave_client_bastion::control_path(&self.home, "bastion.example.net", "alice")
        {
            if let Some(directory) = path.parent() {
                let _ = std::fs::remove_dir_all(directory);
            }
        }
    }
}

fn ssh_log(env: &Env) -> String {
    std::fs::read_to_string(&env.log).unwrap_or_default()
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// Where the control socket for the target lives, as the bastion crate computes it.
#[cfg(unix)]
fn control_socket(home: &Path, host: &str, user: &str) -> PathBuf {
    microwave_client_bastion::control_path(home, host, user).unwrap()
}

fn append_config(env: &Env, lines: &str) {
    let mut contents = std::fs::read_to_string(&env.config).unwrap();
    contents.push_str(lines);
    std::fs::write(&env.config, contents).unwrap();
}

fn state_files(env: &Env) -> Vec<PathBuf> {
    let directory = env.home.join(".chef");
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("bastion-") && name.ends_with(".json")
        })
        .collect()
}

fn has_state(env: &Env) -> bool {
    !state_files(env).is_empty()
}

fn state_port(env: &Env) -> u16 {
    let files = state_files(env);
    assert_eq!(files.len(), 1, "expected exactly one state file");
    let text = std::fs::read_to_string(&files[0]).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    u16::try_from(value["port"].as_u64().unwrap()).expect("the state port fits in u16")
}

#[test]
fn start_falls_back_to_an_ephemeral_port_when_the_configured_one_is_taken() {
    // Something else (another tool, a leftover ssh) already owns the port.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = listener.local_addr().unwrap().port();

    let dir = tempfile::tempdir().unwrap();
    let env = setup(dir.path(), busy, "https://chef.example/organizations/e2e");

    mwc(&env)
        .env("MWC_TEST_BUSY_PORT", busy.to_string())
        .args(["-c", env.config.to_str().unwrap(), "bastion", "start"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains(format!("Port {busy} is in use")).and(
                predicate::str::contains("OK:   Successfully started proxy on port"),
            ),
        );

    let used = state_port(&env);
    assert_ne!(used, busy);
    let log = ssh_log(&env);
    assert!(log.contains(&format!("-D 127.0.0.1:{busy}")), "{log}");
    assert!(log.contains(&format!("-D 127.0.0.1:{used}")), "{log}");

    // Reusing the tunnel must not repeat the fallback warning.
    let key = dir.path().join("pivotal.pem");
    std::fs::write(&key, KEY_PEM).unwrap();
    mwc(&env)
        .env("MWC_TEST_BUSY_PORT", busy.to_string())
        .args([
            "-c",
            env.config.to_str().unwrap(),
            "-u",
            "pivotal",
            "-k",
            key.to_str().unwrap(),
            "node",
            "list",
        ])
        .assert()
        .code(1)
        .stderr(
            predicate::str::contains("Is the bastion tunnel running?")
                .and(predicate::str::contains("is in use").not()),
        );
    drop(listener);
}

#[test]
fn start_uses_an_ephemeral_port_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let env = setup_without_port(dir.path(), "https://chef.example/organizations/e2e");

    mwc(&env)
        .args(["-c", env.config.to_str().unwrap(), "bastion", "start"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("Local port: auto").and(predicate::str::contains(
                "OK:   Successfully started proxy on port",
            )),
        );

    let used = state_port(&env);
    assert_ne!(used, 0);
    assert!(ssh_log(&env).contains(&format!("-D 127.0.0.1:{used}")));
}

#[tokio::test(flavor = "multi_thread")]
async fn node_list_reuses_a_running_tunnel() {
    let socks = start_socks5().await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "web1": "https://chef.example/nodes/web1"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let env = setup(
        dir.path(),
        socks.addr.port(),
        &format!("{}/organizations/e2e", server.uri()),
    );
    let key = dir.path().join("pivotal.pem");
    std::fs::write(&key, KEY_PEM).unwrap();

    for _ in 0..2 {
        mwc(&env)
            .args([
                "-c",
                env.config.to_str().unwrap(),
                "-u",
                "pivotal",
                "-k",
                key.to_str().unwrap(),
                "node",
                "list",
            ])
            .assert()
            .code(0)
            .stdout("web1\n");
    }

    let log = ssh_log(&env);
    assert_eq!(log.matches("-D 127.0.0.1:").count(), 1, "{log}");
    assert_eq!(state_port(&env), socks.addr.port());
}

#[test]
fn start_creates_the_tunnel_state_and_stop_closes_it() {
    let dir = tempfile::tempdir().unwrap();
    let env = setup(dir.path(), 4443, "https://chef.example/organizations/e2e");

    mwc(&env)
        .args(["-c", env.config.to_str().unwrap(), "bastion", "start"])
        .assert()
        .code(0)
        .stdout(
            predicate::str::contains("Bastion host: alice@bastion.example.net")
                .and(predicate::str::contains("Local port: 4443"))
                .and(predicate::str::contains(
                    "OK:   Successfully started proxy on port 4443",
                )),
        );

    assert!(env.marker.exists());
    assert!(has_state(&env));
    let log = ssh_log(&env);
    assert!(log.contains("-D 127.0.0.1:4443"), "{log}");
    assert!(log.contains("sleep 600"), "{log}");
    assert!(log.contains("alice@bastion.example.net"), "{log}");

    mwc(&env)
        .args(["-c", env.config.to_str().unwrap(), "bastion", "stop"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "OK:   Tunnel closed, you're safe now",
        ));

    assert!(!env.marker.exists());
    assert!(!has_state(&env));
    assert!(ssh_log(&env).contains("-O exit"), "{}", ssh_log(&env));
}

/// A master that dies without cleanup leaves its control socket behind.
/// OpenSSH then refuses to become a master on that path and `mwc` reports
/// "the bastion tunnel did not come up".
#[cfg(unix)]
#[test]
fn start_replaces_a_stale_control_socket() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let env = setup(dir.path(), port, "https://chef.example/organizations/e2e");

    let socket = control_socket(&env.home, "bastion.example.net", "alice");
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(socket.exists(), "the stale socket fixture must exist");

    mwc(&env)
        .args(["-c", env.config.to_str().unwrap(), "bastion", "start"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "OK:   Successfully started proxy on port",
        ));

    assert!(env.marker.exists(), "the tunnel must have been started");
    let _ = std::fs::remove_file(&socket);
}

#[test]
fn timeout_is_clamped_to_one_hour() {
    let dir = tempfile::tempdir().unwrap();
    let env = setup(dir.path(), 4443, "https://chef.example/organizations/e2e");

    mwc(&env)
        .args([
            "-c",
            env.config.to_str().unwrap(),
            "bastion",
            "start",
            "--timeout",
            "99999",
        ])
        .assert()
        .code(0);

    assert!(ssh_log(&env).contains("sleep 3600"), "{}", ssh_log(&env));
}

#[test]
fn status_and_stop_report_a_closed_tunnel() {
    let dir = tempfile::tempdir().unwrap();
    let env = setup(dir.path(), 4443, "https://chef.example/organizations/e2e");

    for subcommand in ["status", "stop"] {
        mwc(&env)
            .args(["-c", env.config.to_str().unwrap(), "bastion", subcommand])
            .assert()
            .code(1)
            .stderr(predicate::str::contains("Tunnel is not open on port 4443"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn status_probes_status_through_the_socks_proxy() {
    let socks = start_socks5().await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/_status"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"status": "pong"})),
        )
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let env = setup(dir.path(), socks.addr.port(), &server.uri());
    std::fs::write(&env.marker, b"").unwrap();

    mwc(&env)
        .args(["-c", env.config.to_str().unwrap(), "bastion", "status"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "OK:   The tunnel is up and running",
        ));

    assert!(
        socks.connections.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        "the status probe must go through the SOCKS proxy"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn chef_requests_are_routed_through_the_bastion() {
    let socks = start_socks5().await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "web1": "https://chef.example/nodes/web1"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let env = setup(
        dir.path(),
        socks.addr.port(),
        &format!("{}/organizations/e2e", server.uri()),
    );
    let key = dir.path().join("pivotal.pem");
    std::fs::write(&key, KEY_PEM).unwrap();

    mwc(&env)
        .args([
            "-c",
            env.config.to_str().unwrap(),
            "-u",
            "pivotal",
            "-k",
            key.to_str().unwrap(),
            "node",
            "list",
        ])
        .assert()
        .code(0)
        .stdout("web1\n");

    assert!(
        socks.connections.load(std::sync::atomic::Ordering::SeqCst) >= 1,
        "the API request must go through the SOCKS proxy"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn node_list_auto_starts_the_tunnel() {
    let socks = start_socks5().await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "web1": "https://chef.example/nodes/web1"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let env = setup(
        dir.path(),
        socks.addr.port(),
        &format!("{}/organizations/e2e", server.uri()),
    );
    append_config(&env, "knife[:bastion_timeout] = 120\n");
    let key = dir.path().join("pivotal.pem");
    std::fs::write(&key, KEY_PEM).unwrap();

    mwc(&env)
        .args([
            "-c",
            env.config.to_str().unwrap(),
            "-u",
            "pivotal",
            "-k",
            key.to_str().unwrap(),
            "node",
            "list",
        ])
        .assert()
        .code(0)
        .stdout("web1\n");

    assert!(
        env.marker.exists(),
        "the tunnel must have been auto-started"
    );
    assert!(ssh_log(&env).contains("sleep 120"), "{}", ssh_log(&env));
    assert!(has_state(&env));
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_start_can_be_disabled() {
    let server = MockServer::start().await;
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };

    let dir = tempfile::tempdir().unwrap();
    let env = setup(
        dir.path(),
        port,
        &format!("{}/organizations/e2e", server.uri()),
    );
    append_config(&env, "knife[:bastion_auto_start] = false\n");
    let key = dir.path().join("pivotal.pem");
    std::fs::write(&key, KEY_PEM).unwrap();

    mwc(&env)
        .args([
            "-c",
            env.config.to_str().unwrap(),
            "-u",
            "pivotal",
            "-k",
            key.to_str().unwrap(),
            "node",
            "list",
        ])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("Start it with"));

    assert!(!env.marker.exists());
    assert!(!ssh_log(&env).contains("-D "), "{}", ssh_log(&env));
}

#[tokio::test(flavor = "multi_thread")]
async fn client_toml_configures_bastion_and_auto_start() {
    let socks = start_socks5().await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/nodes"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "web1": "https://chef.example/nodes/web1"
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let env = setup(
        dir.path(),
        socks.addr.port(),
        &format!("{}/organizations/e2e", server.uri()),
    );
    std::fs::remove_file(&env.config).unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join(".microwave")).unwrap();
    std::fs::write(
        project.join(".microwave/client.toml"),
        format!(
            "chef_server_url = {url:?}\n\n[bastion]\nhost = \"bastion.example.net\"\nuser = \"alice\"\nlocal_port = {port}\ntimeout = 60\n",
            url = format!("{}/organizations/e2e", server.uri()),
            port = socks.addr.port()
        ),
    )
    .unwrap();
    let key = dir.path().join("pivotal.pem");
    std::fs::write(&key, KEY_PEM).unwrap();

    mwc(&env)
        .current_dir(&project)
        .args(["-u", "pivotal", "-k", key.to_str().unwrap(), "node", "list"])
        .assert()
        .code(0)
        .stdout("web1\n");

    assert!(env.marker.exists(), "the TOML bastion must auto-start");
    assert!(ssh_log(&env).contains("sleep 60"), "{}", ssh_log(&env));
}
