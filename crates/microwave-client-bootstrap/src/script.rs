//! Renders the POSIX shell script that configures a Cinc node.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Map, Value};

use super::BootstrapError;

/// How the node's `client.rb` should verify TLS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeSslVerifyMode {
    Peer,
    None,
}

/// A certificate that is copied into `/etc/cinc/trusted_certs`.
#[derive(Debug, Clone)]
pub struct TrustedCert {
    pub name: String,
    pub contents: Vec<u8>,
}

/// The Cinc install step.
#[derive(Debug, Clone)]
pub struct InstallSettings {
    pub url: String,
    pub version: String,
    pub channel: String,
    pub install_command: Option<String>,
    pub preinstall_command: Option<String>,
}

/// Everything the remote script needs.
#[derive(Debug, Clone)]
pub struct BootstrapOptions {
    pub node_name: String,
    pub chef_server_url: String,
    pub environment: Option<String>,
    pub run_list: Vec<String>,
    pub tags: Vec<String>,
    pub attributes: Map<String, Value>,
    pub client_pem: String,
    pub secret: Option<Vec<u8>>,
    pub trusted_certs: Vec<TrustedCert>,
    pub ssl_verify_mode: Option<NodeSslVerifyMode>,
    pub verify_api_cert: Option<bool>,
    pub log_level: Option<String>,
    pub install: InstallSettings,
    pub guard_identity: bool,
}

/// Render the full remote bootstrap script.
pub fn render_script(opts: &BootstrapOptions) -> Result<String, BootstrapError> {
    validate(opts)?;

    let mut script = String::new();
    script.push_str("#!/bin/sh\n");
    script.push_str("set -eu\n");
    script.push_str("umask 077\n");
    script.push_str("tmp_dir=$(mktemp -d 2>/dev/null || true)\n");
    script.push_str("if [ -z \"${tmp_dir:-}\" ]; then\n");
    script.push_str("  tmp_dir=\"/tmp/mwc-install.$$\"\n");
    script.push_str("  (umask 077 && mkdir \"$tmp_dir\") || exit 1\n");
    script.push_str("fi\n");
    script.push_str("trap 'rm -rf \"$tmp_dir\"' EXIT INT TERM\n\n");
    script.push_str(
        "write_file() {\n  file=$1\n  mode=$2\n  payload=$3\n  mkdir -p \"$(dirname \"$file\")\"\n  printf '%s' \"$payload\" | base64 -d > \"$file\"\n  chmod \"$mode\" \"$file\"\n}\n\n",
    );

    script.push_str("mkdir -p /etc/cinc\n");
    script.push_str(&file_block("/etc/cinc/client.pem", 600, opts.client_pem.as_bytes()));
    script.push_str(&file_block(
        "/etc/cinc/client.rb",
        600,
        client_rb(opts).as_bytes(),
    ));
    script.push_str(&file_block(
        "/etc/cinc/first-boot.json",
        600,
        &serde_json::to_vec(&first_boot(opts)).expect("first-boot JSON is serializable"),
    ));

    script.push('\n');
    script.push_str("if command -v cinc-client >/dev/null 2>&1; then\n");
    script.push_str("  cinc-client -j /etc/cinc/first-boot.json");
    if let Some(environment) = &opts.environment {
        script.push_str(" -E ");
        script.push_str(&shell_quote(environment));
    }
    script.push('\n');
    script.push_str("else\n");
    script.push_str("  echo 'ERROR: cinc-client was not installed' >&2\n");
    script.push_str("  exit 1\n");
    script.push_str("fi\n");

    Ok(script)
}

fn validate(opts: &BootstrapOptions) -> Result<(), BootstrapError> {
    if opts.node_name.trim().is_empty() {
        return Err(BootstrapError::Invalid("node name is empty".into()));
    }
    if opts.chef_server_url.trim().is_empty() {
        return Err(BootstrapError::Invalid("chef_server_url is empty".into()));
    }
    if opts.client_pem.trim().is_empty() {
        return Err(BootstrapError::Invalid("client private key is empty".into()));
    }
    Ok(())
}

fn client_rb(opts: &BootstrapOptions) -> String {
    let mut content = String::new();
    content.push_str(&format!(
        "chef_server_url \"{}\"\n",
        ruby_string(&opts.chef_server_url)
    ));
    content.push_str(&format!(
        "node_name \"{}\"\n",
        ruby_string(&opts.node_name)
    ));
    content.push_str("log_location STDOUT\n");
    content
}

fn first_boot(opts: &BootstrapOptions) -> Value {
    let mut attributes = opts.attributes.clone();
    attributes.insert("run_list".into(), json!(opts.run_list));
    if !opts.tags.is_empty() {
        attributes.insert("tags".into(), json!(opts.tags));
    }
    Value::Object(attributes)
}

fn file_block(path: &str, mode: u32, contents: &[u8]) -> String {
    format!(
        "write_file '{}' {} '{}'\n",
        path,
        mode,
        STANDARD.encode(contents)
    )
}

fn ruby_string(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
