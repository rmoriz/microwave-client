use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use microwave_client_bootstrap::{render_script, BootstrapOptions, InstallSettings};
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
