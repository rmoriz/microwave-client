//! Renders the POSIX shell script that configures a Cinc node.

use std::fmt::Write as _;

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
#[derive(Clone)]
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

impl std::fmt::Debug for BootstrapOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BootstrapOptions")
            .field("node_name", &self.node_name)
            .field("chef_server_url", &self.chef_server_url)
            .field("environment", &self.environment)
            .field("run_list", &self.run_list)
            .field("tags", &self.tags)
            .field("attributes", &self.attributes)
            .field("client_pem", &"<redacted>")
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .field("trusted_certs", &self.trusted_certs)
            .field("ssl_verify_mode", &self.ssl_verify_mode)
            .field("verify_api_cert", &self.verify_api_cert)
            .field("log_level", &self.log_level)
            .field("install", &self.install)
            .field("guard_identity", &self.guard_identity)
            .finish()
    }
}

/// Validate everything that is known before the API client and node exist.
pub fn validate_plan(opts: &BootstrapOptions) -> Result<(), BootstrapError> {
    if opts.node_name.trim().is_empty() {
        return Err(BootstrapError::Invalid("node name is empty".into()));
    }
    if opts.chef_server_url.trim().is_empty() {
        return Err(BootstrapError::Invalid("chef_server_url is empty".into()));
    }
    if !matches!(
        opts.install.channel.as_str(),
        "stable" | "current" | "unstable"
    ) {
        return Err(BootstrapError::Invalid(format!(
            "unknown channel {:?}; expected stable, current or unstable",
            opts.install.channel
        )));
    }
    let version_valid = !opts.install.version.is_empty()
        && opts
            .install
            .version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !version_valid {
        return Err(BootstrapError::Invalid(format!(
            "invalid Cinc version {:?}",
            opts.install.version
        )));
    }
    for cert in &opts.trusted_certs {
        let valid = !cert.name.is_empty()
            && cert
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        if !valid {
            return Err(BootstrapError::Invalid(format!(
                "invalid trusted certificate name {:?}",
                cert.name
            )));
        }
    }
    Ok(())
}

/// Render the full remote bootstrap script.
pub fn render_script(opts: &BootstrapOptions) -> Result<String, BootstrapError> {
    validate_plan(opts)?;
    if opts.client_pem.trim().is_empty() {
        return Err(BootstrapError::Invalid(
            "client private key is empty".into(),
        ));
    }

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
        "if ! command -v base64 >/dev/null 2>&1; then\n  echo 'ERROR: base64 is required' >&2\n  exit 1\nfi\n\n",
    );
    if opts.guard_identity {
        script.push_str(&identity_guard(&opts.node_name));
    }
    if let Some(preinstall) = &opts.install.preinstall_command {
        script.push_str("(\n");
        script.push_str(preinstall);
        script.push_str("\n) || echo 'WARN: bootstrap preinstall command failed' >&2\n");
    }
    script.push_str(&install_block(&opts.install));
    script.push_str(
        "write_file() {\n  file=$1\n  mode=$2\n  payload=$3\n  mkdir -p \"$(dirname \"$file\")\"\n  printf '%s' \"$payload\" | base64 -d > \"$file\"\n  chmod \"$mode\" \"$file\"\n}\n\n",
    );

    script.push_str("mkdir -p /etc/cinc\n");
    script.push_str("chmod 755 /etc/cinc\n");
    script.push_str(&file_block(
        "/etc/cinc/client.pem",
        600,
        opts.client_pem.as_bytes(),
    ));
    if let Some(secret) = &opts.secret {
        script.push_str(&file_block(
            "/etc/cinc/encrypted_data_bag_secret",
            600,
            secret,
        ));
    }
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
    for cert in &opts.trusted_certs {
        script.push_str(&file_block(
            &format!("/etc/cinc/trusted_certs/{}", cert.name),
            644,
            &cert.contents,
        ));
    }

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

fn identity_guard(node: &str) -> String {
    identity_guard_at("/etc/cinc/client.rb", node)
}

fn identity_guard_at(path: &str, node: &str) -> String {
    let path = shell_quote(path);
    format!(
        r#"if [ -f {path} ]; then
  existing=$(sed -n "s/^[[:space:]]*node_name[[:space:]]*[\"']\([^\"']*\)[\"'].*/\1/p" {path} | head -n 1)
  if [ -z "$existing" ]; then
    echo 'ERROR: the existing client.rb has no node_name; rerun with -y to overwrite it' >&2
    exit 1
  fi
  if [ "$existing" != {} ]; then
    echo "ERROR: this host is already bootstrapped as $existing; rerun with -y to replace it with {}" >&2
    exit 1
  fi
fi

"#,
        shell_quote(node),
        shell_quote(node)
    )
}

fn install_block(install: &InstallSettings) -> String {
    let mut block = String::new();
    if let Some(command) = &install.install_command {
        block.push_str(command);
        block.push('\n');
        return block;
    }
    block.push_str("if ! command -v cinc-client >/dev/null 2>&1; then\n");
    block.push_str("  if command -v curl >/dev/null 2>&1; then\n");
    let _ = writeln!(
        block,
        "    curl -fsSL {} -o \"$tmp_dir/install.sh\" || fallback=1",
        shell_quote(&install.url)
    );
    block.push_str("  fi\n");
    block.push_str("  if [ \"${fallback:-0}\" = 1 ] || ! command -v curl >/dev/null 2>&1; then\n");
    block.push_str("    if command -v wget >/dev/null 2>&1; then\n");
    let _ = writeln!(
        block,
        "      wget -qO \"$tmp_dir/install.sh\" {} || exit 1",
        shell_quote(&install.url)
    );
    block.push_str("    else\n");
    block.push_str("      echo 'ERROR: neither curl nor wget is available' >&2\n");
    block.push_str("      exit 1\n");
    block.push_str("    fi\n");
    block.push_str("  fi\n");
    let _ = writeln!(
        block,
        "  sh \"$tmp_dir/install.sh\" -P cinc -c {} -v {}",
        install.channel, install.version
    );
    block.push_str("fi\n\n");
    block
}

fn client_rb(opts: &BootstrapOptions) -> String {
    let mut content = String::new();
    let _ = writeln!(
        content,
        "chef_server_url \"{}\"",
        ruby_string(&opts.chef_server_url)
    );
    let _ = writeln!(content, "node_name \"{}\"", ruby_string(&opts.node_name));
    if let Some(mode) = opts.ssl_verify_mode {
        let mode = match mode {
            NodeSslVerifyMode::Peer => "verify_peer",
            NodeSslVerifyMode::None => "verify_none",
        };
        let _ = writeln!(content, "ssl_verify_mode :{mode}");
    }
    if let Some(verify) = opts.verify_api_cert {
        let _ = writeln!(content, "verify_api_cert {verify}");
    }
    if let Some(level) = &opts.log_level {
        let _ = writeln!(content, "log_level :{}", ruby_string(level));
    }
    content.push_str("log_location STDOUT\n");
    if opts.secret.is_some() {
        content.push_str("encrypted_data_bag_secret \"/etc/cinc/encrypted_data_bag_secret\"\n");
    }
    if !opts.trusted_certs.is_empty() {
        content.push_str("trusted_certs_dir \"/etc/cinc/trusted_certs\"\n");
    }
    content
}

fn first_boot(opts: &BootstrapOptions) -> Value {
    let mut attributes = opts.attributes.clone();
    if !opts.run_list.is_empty() {
        attributes.insert("run_list".into(), json!(opts.run_list));
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn run_guard(contents: Option<&str>, node: &str) -> (i32, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client.rb");
        if let Some(contents) = contents {
            std::fs::write(&path, contents).unwrap();
        }
        let guard = identity_guard_at(path.to_str().unwrap(), node);
        let output = Command::new("sh").arg("-c").arg(&guard).output().unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    #[test]
    fn guard_accepts_the_same_identity_with_double_quotes() {
        assert_eq!(run_guard(Some("node_name \"web1\"\n"), "web1").0, 0);
    }

    #[test]
    fn guard_accepts_the_same_identity_with_single_quotes() {
        assert_eq!(run_guard(Some("node_name 'web1'\n"), "web1").0, 0);
    }

    #[test]
    fn guard_rejects_a_different_identity() {
        let (code, stderr) = run_guard(Some("node_name \"other\"\n"), "web1");
        assert_eq!(code, 1);
        assert!(stderr.contains("other"), "{stderr}");
    }

    #[test]
    fn guard_rejects_a_file_without_a_node_name() {
        let (code, stderr) = run_guard(Some("log_level :info\n"), "web1");
        assert_eq!(code, 1);
        assert!(stderr.contains("no node_name"), "{stderr}");
    }

    #[test]
    fn guard_accepts_a_missing_file() {
        assert_eq!(run_guard(None, "web1").0, 0);
    }
}
