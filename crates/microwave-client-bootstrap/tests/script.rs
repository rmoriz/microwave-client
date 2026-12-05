#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use microwave_client_bootstrap::{
    render_script, BootstrapOptions, InstallSettings, NodeSslVerifyMode, TrustedCert,
};
use serde_json::{json, Value};

fn options() -> BootstrapOptions {
    let mut attributes = serde_json::Map::new();
    attributes.insert("tier".into(), json!("web"));
    BootstrapOptions {
        node_name: "web1".into(),
        chef_server_url: "https://chef.example/organizations/acme".into(),
        environment: None,
        run_list: vec!["role[base]".into()],
        tags: vec!["web".into()],
        attributes,
        client_pem: "PEM".into(),
        secret: None,
        trusted_certs: vec![],
        ssl_verify_mode: None,
        verify_api_cert: None,
        log_level: None,
        install: InstallSettings {
            url: "https://omnitruck.cinc.sh/install.sh".into(),
            version: "18.8.11".into(),
            channel: "stable".into(),
            install_command: None,
            preinstall_command: None,
        },
        guard_identity: true,
    }
}

fn payload(script: &str, path: &str) -> Vec<u8> {
    let marker = format!("write_file '{path}' ");
    let line = script
        .lines()
        .find(|line| line.starts_with(&marker))
        .unwrap_or_else(|| panic!("no write_file for {path} in:\n{script}"));
    let quoted = line.rsplit(' ').next().unwrap();
    STANDARD.decode(quoted.trim_matches('\'')).unwrap()
}

#[test]
fn writes_the_core_cinc_files_and_runs_cinc_client() {
    let script = render_script(&options()).unwrap();

    assert!(script.contains("cinc-client -j /etc/cinc/first-boot.json"));
    assert!(!script.contains("chef-client"));
    assert!(!script.contains("chef_license"));
    assert!(script.contains("mkdir -p /etc/cinc"));

    assert_eq!(payload(&script, "/etc/cinc/client.pem"), b"PEM");
    let client_rb = String::from_utf8(payload(&script, "/etc/cinc/client.rb")).unwrap();
    assert!(client_rb.contains("chef_server_url \"https://chef.example/organizations/acme\""));
    assert!(client_rb.contains("node_name \"web1\""));
    assert!(!client_rb.contains("validation_client_name"));

    let first_boot: Value =
        serde_json::from_slice(&payload(&script, "/etc/cinc/first-boot.json")).unwrap();
    assert_eq!(first_boot["run_list"], json!(["role[base]"]));
    assert_eq!(first_boot["tags"], json!(["web"]));
    assert_eq!(first_boot["tier"], json!("web"));
}

#[test]
fn copies_a_binary_data_bag_secret_and_references_it() {
    let mut opts = options();
    opts.secret = Some(b"secret\x00line\n".to_vec());

    let script = render_script(&opts).unwrap();
    assert_eq!(
        payload(&script, "/etc/cinc/encrypted_data_bag_secret"),
        b"secret\x00line\n"
    );
    assert!(script.contains("write_file '/etc/cinc/encrypted_data_bag_secret' 600 "));
    let client_rb = String::from_utf8(payload(&script, "/etc/cinc/client.rb")).unwrap();
    assert!(client_rb.contains("encrypted_data_bag_secret \"/etc/cinc/encrypted_data_bag_secret\""));
}

#[test]
fn writes_trusted_certs_and_ssl_settings() {
    let mut opts = options();
    opts.trusted_certs = vec![TrustedCert {
        name: "ca.pem".into(),
        contents: b"CA".to_vec(),
    }];
    opts.ssl_verify_mode = Some(NodeSslVerifyMode::None);
    opts.verify_api_cert = Some(false);
    opts.log_level = Some("debug".into());

    let script = render_script(&opts).unwrap();
    assert_eq!(payload(&script, "/etc/cinc/trusted_certs/ca.pem"), b"CA");
    let client_rb = String::from_utf8(payload(&script, "/etc/cinc/client.rb")).unwrap();
    assert!(client_rb.contains("trusted_certs_dir \"/etc/cinc/trusted_certs\""));
    assert!(client_rb.contains("ssl_verify_mode :verify_none"));
    assert!(client_rb.contains("verify_api_cert false"));
    assert!(client_rb.contains("log_level :debug"));
}

#[test]
fn omits_secret_certs_and_ssl_when_not_configured() {
    let script = render_script(&options()).unwrap();
    let client_rb = String::from_utf8(payload(&script, "/etc/cinc/client.rb")).unwrap();
    assert!(!client_rb.contains("encrypted_data_bag_secret"));
    assert!(!client_rb.contains("trusted_certs_dir"));
    assert!(!client_rb.contains("ssl_verify_mode"));
    assert!(!client_rb.contains("verify_api_cert"));
    assert!(!script.contains("/etc/cinc/encrypted_data_bag_secret"));
}

#[test]
fn default_install_uses_cinc_only_and_skips_when_installed() {
    let script = render_script(&options()).unwrap();
    assert!(script.contains("command -v cinc-client"));
    assert!(script.contains("curl -fsSL"));
    assert!(script.contains("wget"));
    assert!(script.contains("sh \"$tmp_dir/install.sh\" -P cinc -c stable -v 18.8.11"));
    assert!(script.contains("neither curl nor wget"));
    assert!(!script.contains(" -P chef"));
}

#[test]
fn a_custom_install_command_replaces_the_download_and_always_runs() {
    let mut opts = options();
    opts.install.install_command = Some("echo custom-install".into());
    let script = render_script(&opts).unwrap();
    assert!(script.contains("echo custom-install"));
    assert!(!script.contains("curl -fsSL"));
}

#[test]
fn preinstall_runs_before_the_install_and_is_non_fatal() {
    let mut opts = options();
    opts.install.preinstall_command = Some("mkdir -p /etc/chef".into());
    let script = render_script(&opts).unwrap();
    let preinstall = script.find("mkdir -p /etc/chef").unwrap();
    let install = script.find("command -v cinc-client").unwrap();
    assert!(preinstall < install);
    assert!(script.contains("WARN: bootstrap preinstall command failed"));
}

#[test]
fn the_identity_guard_is_rendered_only_without_yes() {
    let guarded = render_script(&options()).unwrap();
    assert!(guarded.contains("/etc/cinc/client.rb"));
    assert!(guarded.contains("rerun with -y"));

    let mut opts = options();
    opts.guard_identity = false;
    let unguarded = render_script(&opts).unwrap();
    assert!(!unguarded.contains("rerun with -y"));
}

#[test]
fn keeps_a_run_list_that_came_from_the_attributes() {
    let mut opts = options();
    opts.run_list.clear();
    opts.attributes
        .insert("run_list".into(), json!(["role[from-json]"]));

    let script = render_script(&opts).unwrap();
    let first_boot: Value =
        serde_json::from_slice(&payload(&script, "/etc/cinc/first-boot.json")).unwrap();
    assert_eq!(first_boot["run_list"], json!(["role[from-json]"]));
}

#[test]
fn redacts_the_key_and_secret_in_debug_output() {
    let mut opts = options();
    opts.secret = Some(b"super-secret".to_vec());
    let rendered = format!("{opts:?}");
    assert!(!rendered.contains("PEM"), "{rendered}");
    assert!(!rendered.contains("super-secret"), "{rendered}");
    assert!(rendered.contains("<redacted>"), "{rendered}");
}

#[test]
fn makes_the_cinc_config_directory_readable() {
    let script = render_script(&options()).unwrap();
    assert!(script.contains("chmod 755 /etc/cinc"), "{script}");
}

#[cfg(unix)]
#[test]
fn missing_base64_fails_with_a_named_error() {
    use std::os::unix::fs::symlink;
    use std::process::Command;

    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for tool in ["mktemp", "mkdir", "rm"] {
        let found = Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("command -v {tool}"))
            .output()
            .unwrap();
        let path = String::from_utf8(found.stdout).unwrap().trim().to_string();
        symlink(path, bin.join(tool)).unwrap();
    }

    let mut opts = options();
    opts.guard_identity = false;
    let script = render_script(&opts)
        .unwrap()
        .replace("/etc/cinc", dir.path().join("cinc").to_str().unwrap());
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg(&script)
        .env("PATH", &bin)
        .env("HOME", dir.path())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("base64 is required"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn rendered_script_is_valid_posix_sh() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let script = render_script(&options()).unwrap();
    let mut child = Command::new("sh")
        .arg("-n")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn rejects_an_unknown_channel() {
    let mut opts = options();
    opts.install.channel = "beta".into();
    let error = render_script(&opts).unwrap_err().to_string();
    assert!(error.contains("channel"), "{error}");
}
