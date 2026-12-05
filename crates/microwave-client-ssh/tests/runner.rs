#![cfg(unix)]
#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]

use std::os::unix::fs::PermissionsExt;

use microwave_client_ssh::{run, Host, SshSettings};

static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn fake(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
    let path = dir.join("ssh");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn settings() -> SshSettings {
    SshSettings {
        user: None,
        identity_file: None,
        port: None,
        gateway: None,
        forward_agent: false,
        host_key_verify: true,
        timeout: 5,
        pty: false,
        concurrency: 2,
        exit_on_error: false,
    }
}

#[tokio::test]
async fn returns_the_max_status_and_counts_failures() {
    let _guard = ENV_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let ssh = fake(
        dir.path(),
        r#"target=
prev=
for a in "$@"; do target=$prev; prev=$a; done
echo "out-$target"
echo "err-$target" >&2
case "$target" in *bad*) exit 7;; *) exit 0;; esac"#,
    );
    std::env::set_var("MWC_SSH", &ssh);

    let hosts = vec![
        Host {
            target: "good".into(),
            port: None,
            prefix: "good".into(),
        },
        Host {
            target: "bad".into(),
            port: None,
            prefix: "bad".into(),
        },
    ];
    let outcome = run(&hosts, &settings(), "uptime").await;
    assert_eq!(outcome.status, 7);
    assert_eq!(outcome.failed, 1);
    std::env::remove_var("MWC_SSH");
}

#[tokio::test]
async fn a_spawn_failure_is_255() {
    let _guard = ENV_LOCK.lock().await;
    std::env::set_var("MWC_SSH", "/nonexistent/mwc-ssh");
    let hosts = vec![Host {
        target: "web1".into(),
        port: None,
        prefix: "web1".into(),
    }];
    let outcome = run(&hosts, &settings(), "uptime").await;
    assert_eq!(outcome.status, 255);
    assert_eq!(outcome.failed, 1);
    std::env::remove_var("MWC_SSH");
}

#[tokio::test]
async fn invalid_utf8_output_does_not_abort_the_host() {
    let _guard = ENV_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let ssh = fake(dir.path(), "printf '\\377\\n'");
    std::env::set_var("MWC_SSH", &ssh);
    let hosts = vec![Host {
        target: "web1".into(),
        port: None,
        prefix: "web1".into(),
    }];
    assert_eq!(run(&hosts, &settings(), "cat binary").await.status, 0);
    std::env::remove_var("MWC_SSH");
}

#[tokio::test]
async fn exit_on_error_lets_the_current_chunk_finish() {
    let _guard = ENV_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let ssh = fake(
        dir.path(),
        &format!(
            "target=\nprev=\nfor a in \"$@\"; do target=$prev; prev=$a; done\necho \"$target\" >> {:?}\ncase \"$target\" in *bad*) exit 9;; *) exit 0;; esac",
            log.display()
        ),
    );
    std::env::set_var("MWC_SSH", &ssh);
    let hosts = vec![
        Host {
            target: "bad".into(),
            port: None,
            prefix: "bad".into(),
        },
        Host {
            target: "good".into(),
            port: None,
            prefix: "good".into(),
        },
        Host {
            target: "later".into(),
            port: None,
            prefix: "later".into(),
        },
    ];
    let mut settings = settings();
    settings.concurrency = 2;
    settings.exit_on_error = true;
    assert_eq!(run(&hosts, &settings, "uptime").await.status, 9);
    let log = std::fs::read_to_string(&log).unwrap();
    assert_eq!(log.lines().count(), 2, "{log}");
    assert!(!log.contains("later"), "{log}");
    std::env::remove_var("MWC_SSH");
}

#[tokio::test]
async fn exit_on_error_stops_launching_new_hosts() {
    let _guard = ENV_LOCK.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let ssh = fake(
        dir.path(),
        &format!(
            "target=\nprev=\nfor a in \"$@\"; do target=$prev; prev=$a; done\necho \"$target\" >> {:?}\ncase \"$target\" in *bad*) exit 9;; *) exit 0;; esac",
            log.display()
        ),
    );
    std::env::set_var("MWC_SSH", &ssh);

    let hosts: Vec<Host> = (0..5)
        .map(|index| Host {
            target: if index == 0 { "bad" } else { "good" }.into(),
            port: None,
            prefix: format!("h{index}"),
        })
        .collect();
    let mut settings = settings();
    settings.concurrency = 1;
    settings.exit_on_error = true;
    let outcome = run(&hosts, &settings, "uptime").await;
    assert_eq!(outcome.status, 9);
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1);
    std::env::remove_var("MWC_SSH");
}
