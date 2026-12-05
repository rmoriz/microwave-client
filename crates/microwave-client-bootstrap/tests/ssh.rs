#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use microwave_client_bootstrap::{run_with, ssh_argv, HostKeyPolicy, SshSettings};

fn settings() -> SshSettings {
    SshSettings {
        target: "alice@web1".into(),
        port: Some(2222),
        identity_file: Some("/keys/id".into()),
        forward_agent: true,
        gateway: Some("bastion".into()),
        host_key: HostKeyPolicy::Always,
        sudo: true,
    }
}

#[test]
fn builds_the_openssh_argv_in_a_stable_order() {
    assert_eq!(
        ssh_argv(&settings()),
        vec![
            "-T",
            "-A",
            "-i",
            "/keys/id",
            "-p",
            "2222",
            "-J",
            "bastion",
            "-o",
            "StrictHostKeyChecking=yes",
            "alice@web1",
            "sudo -n sh -s",
        ]
    );
}

#[test]
fn no_sudo_disables_the_wrapper_and_never_accepts_keys_silently() {
    let mut ssh = settings();
    ssh.sudo = false;
    ssh.host_key = HostKeyPolicy::Never;
    let argv = ssh_argv(&ssh);
    assert!(argv.contains(&"sh -s".to_string()));
    assert!(argv.contains(&"StrictHostKeyChecking=no".to_string()));
    assert!(argv.contains(&"UserKnownHostsFile=/dev/null".to_string()));
}

/// Linux can refuse to execute a script that was written moments ago with
/// `ETXTBSY` while a sibling thread's `fork` still holds a duplicate of the
/// write handle. Retry briefly instead of failing the build.
#[cfg(unix)]
fn spawn_fresh_script(binary: &str, argv: &[String], script: &[u8]) -> i32 {
    for _ in 0..50 {
        match run_with(binary, argv, script) {
            Err(error) if error.to_string().contains("Text file busy") => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other => return other.unwrap(),
        }
    }
    panic!("the freshly written script never became executable");
}

#[cfg(unix)]
#[test]
fn sends_the_script_on_stdin_and_returns_the_remote_status() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("ssh");
    let stdin = dir.path().join("stdin");
    std::fs::write(&script, "#!/bin/sh\ncat > \"$1\"\nexit 7\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let code = spawn_fresh_script(
        script.to_str().unwrap(),
        &[stdin.to_str().unwrap().to_string()],
        b"hello",
    );
    assert_eq!(code, 7);
    assert_eq!(std::fs::read(&stdin).unwrap(), b"hello");
}

#[cfg(unix)]
#[test]
fn a_child_that_exits_without_reading_stdin_still_wins() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("ssh");
    std::fs::write(&script, "#!/bin/sh\nexit 7\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let code = spawn_fresh_script(
        script.to_str().unwrap(),
        &["-T".to_string()],
        &vec![b'x'; 128 * 1024],
    );
    assert_eq!(code, 7);
}
