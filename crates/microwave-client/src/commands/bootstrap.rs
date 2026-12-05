//! `mwc bootstrap` — Cinc bootstrap over SSH.

use std::path::PathBuf;

use clap::{Args, ValueEnum};
use microwave_client_api::url::object_path;
use microwave_client_api::ApiError;
use microwave_client_bootstrap::{
    render_script, run_ssh, BootstrapOptions, HostKeyPolicy, InstallSettings, NodeSslVerifyMode,
    SshSettings, TrustedCert,
};

use crate::commands::{CliError, Session};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HostKeyArg {
    Always,
    AcceptNew,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ChannelArg {
    Stable,
    Current,
    Unstable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SslModeArg {
    Peer,
    None,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per bootstrap flag; clap needs a field per flag"
)]
#[derive(Debug, Args)]
pub struct BootstrapArgs {
    /// The target: [USER@]HOST, optionally prefixed with ssh://.
    pub target: String,

    /// The node and client name.
    #[arg(short = 'N', long = "node-name")]
    pub node_name: Option<String>,

    /// SSH login user.
    #[arg(
        short = 'x',
        long = "ssh-user",
        visible_alias = "connection-user",
        short_alias = 'U'
    )]
    pub ssh_user: Option<String>,

    /// SSH port.
    #[arg(short = 'p', long = "ssh-port", visible_alias = "connection-port")]
    pub ssh_port: Option<u16>,

    /// The SSH identity file.
    #[arg(short = 'i', long = "ssh-identity-file")]
    pub ssh_identity_file: Option<PathBuf>,

    /// Forward the ssh-agent.
    #[arg(short = 'A', long = "ssh-forward-agent")]
    pub ssh_forward_agent: bool,

    /// The SSH jump host.
    #[arg(short = 'G', long = "ssh-gateway")]
    pub ssh_gateway: Option<String>,

    /// Host key verification.
    #[arg(long = "ssh-verify-host-key", value_enum)]
    pub ssh_verify_host_key: Option<HostKeyArg>,

    /// Run the remote script through sudo -n.
    #[arg(long = "sudo", action = clap::ArgAction::SetTrue, overrides_with = "no_sudo")]
    pub sudo: bool,

    /// Run the remote script without sudo.
    #[arg(long = "no-sudo", action = clap::ArgAction::SetTrue, overrides_with = "sudo")]
    pub no_sudo: bool,

    /// Comma or space separated run list.
    #[arg(short = 'r', long = "run-list")]
    pub run_list: Option<String>,

    /// First-boot and node attributes as JSON.
    #[arg(
        short = 'j',
        long = "json-attributes",
        conflicts_with = "json_attribute_file"
    )]
    pub json_attributes: Option<String>,

    /// Read the first-boot attributes from a JSON file.
    #[arg(long = "json-attribute-file")]
    pub json_attribute_file: Option<PathBuf>,

    /// Comma or space separated node tags.
    #[arg(long = "tags")]
    pub tags: Option<String>,

    /// The Cinc version to install.
    #[arg(long = "bootstrap-version")]
    pub bootstrap_version: Option<String>,

    /// The Cinc install script URL.
    #[arg(long = "bootstrap-url")]
    pub bootstrap_url: Option<String>,

    /// The Cinc release channel.
    #[arg(long = "channel", value_enum)]
    pub channel: Option<ChannelArg>,

    /// Replace the install step.
    #[arg(long = "bootstrap-install-command")]
    pub bootstrap_install_command: Option<String>,

    /// Run before the install step.
    #[arg(long = "bootstrap-preinstall-command")]
    pub bootstrap_preinstall_command: Option<String>,

    /// The data bag secret file to copy.
    #[arg(long = "secret-file")]
    pub secret_file: Option<PathBuf>,

    /// SSL verify mode written to the node's client.rb.
    #[arg(long = "node-ssl-verify-mode", value_enum)]
    pub node_ssl_verify_mode: Option<SslModeArg>,

    /// Verify the API certificate in the node's client.rb.
    #[arg(
        long = "node-verify-api-cert",
        action = clap::ArgAction::SetTrue,
        overrides_with = "no_node_verify_api_cert"
    )]
    pub node_verify_api_cert: bool,

    /// Do not verify the API certificate in the node's client.rb.
    #[arg(
        long = "no-node-verify-api-cert",
        action = clap::ArgAction::SetTrue,
        overrides_with = "node_verify_api_cert"
    )]
    pub no_node_verify_api_cert: bool,

    /// Custom ERB bootstrap templates are not supported.
    #[arg(short = 't', long = "bootstrap-template")]
    pub bootstrap_template: Option<String>,

    /// Policyfiles are not supported.
    #[arg(long = "policy-name")]
    pub policy_name: Option<String>,

    /// Policyfiles are not supported.
    #[arg(long = "policy-group")]
    pub policy_group: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedBootstrap {
    pub options: BootstrapOptions,
    pub ssh: SshSettings,
}

const DEFAULT_INSTALL_URL: &str = "https://omnitruck.cinc.sh/install.sh";
const DEFAULT_VERSION: &str = "latest";

pub(crate) fn resolve(
    session: &Session,
    args: &BootstrapArgs,
) -> Result<ResolvedBootstrap, CliError> {
    if args.bootstrap_template.is_some() {
        return Err(CliError::Message(
            "custom bootstrap templates are not supported".to_string(),
        ));
    }
    if args.policy_name.is_some() || args.policy_group.is_some() {
        return Err(CliError::Message(
            "policyfiles are not supported by bootstrap".to_string(),
        ));
    }

    let node_name = args.node_name.clone().ok_or_else(|| {
        CliError::Message("You must pass a node name with -N when bootstrapping".to_string())
    })?;
    let chef_server_url = session
        .config
        .chef_server_url
        .clone()
        .ok_or_else(|| CliError::Message("chef_server_url is not configured".to_string()))?;
    let target = resolve_target(&args.target, args.ssh_user.as_deref(), &session.config)?;

    let ssh = SshSettings {
        target,
        port: args
            .ssh_port
            .or_else(|| knife_u16(&session.config, &["ssh_port", "connection_port"])),
        identity_file: args
            .ssh_identity_file
            .clone()
            .or_else(|| knife_string(&session.config, &["ssh_identity_file"]).map(PathBuf::from)),
        forward_agent: args.ssh_forward_agent
            || knife_bool(&session.config, &["ssh_forward_agent", "forward_agent"])
                .unwrap_or(false),
        gateway: args
            .ssh_gateway
            .clone()
            .or_else(|| knife_string(&session.config, &["ssh_gateway"])),
        host_key: resolve_host_key(args, &session.config)?,
        sudo: resolve_sudo(args, &session.config),
    };

    let install = InstallSettings {
        url: args
            .bootstrap_url
            .clone()
            .or_else(|| knife_string(&session.config, &["bootstrap_url"]))
            .unwrap_or_else(|| DEFAULT_INSTALL_URL.to_string()),
        version: args
            .bootstrap_version
            .clone()
            .or_else(|| knife_string(&session.config, &["bootstrap_version"]))
            .unwrap_or_else(|| DEFAULT_VERSION.to_string()),
        channel: match args.channel {
            Some(ChannelArg::Stable) => "stable".to_string(),
            Some(ChannelArg::Current) => "current".to_string(),
            Some(ChannelArg::Unstable) => "unstable".to_string(),
            None => {
                knife_string(&session.config, &["channel"]).unwrap_or_else(|| "stable".to_string())
            }
        },
        install_command: args
            .bootstrap_install_command
            .clone()
            .or_else(|| knife_string(&session.config, &["bootstrap_install_command"])),
        preinstall_command: args
            .bootstrap_preinstall_command
            .clone()
            .or_else(|| knife_string(&session.config, &["bootstrap_preinstall_command"])),
    };

    let options = BootstrapOptions {
        node_name,
        chef_server_url,
        environment: session.ui.environment.clone(),
        run_list: split_list(args.run_list.as_deref()),
        tags: split_list(args.tags.as_deref()),
        attributes: resolve_attributes(args)?,
        client_pem: String::new(),
        secret: resolve_secret(args, &session.config)?,
        trusted_certs: read_trusted_certs(&session.config)?,
        ssl_verify_mode: resolve_ssl_mode(args, &session.config),
        verify_api_cert: resolve_verify_api_cert(args, &session.config),
        log_level: knife_string(&session.config, &["log_level"]),
        install,
        guard_identity: !session.ui.yes,
    };
    microwave_client_bootstrap::validate_plan(&options)?;

    Ok(ResolvedBootstrap { options, ssh })
}

fn resolve_target(
    raw: &str,
    flag_user: Option<&str>,
    config: &microwave_client_config::Config,
) -> Result<String, CliError> {
    let raw = raw.strip_prefix("ssh://").unwrap_or(raw);
    let (target_user, host) = match raw.rsplit_once('@') {
        Some((user, host)) => (Some(user.to_string()), host.to_string()),
        None => (None, raw.to_string()),
    };
    if host.trim().is_empty() {
        return Err(CliError::Message(format!(
            "invalid bootstrap target {raw:?}: host is empty"
        )));
    }
    let user = flag_user
        .map(str::to_string)
        .or(target_user)
        .or_else(|| knife_string(config, &["ssh_user", "connection_user"]))
        .filter(|user| !user.is_empty());
    Ok(match user {
        Some(user) => format!("{user}@{host}"),
        None => host,
    })
}

fn resolve_host_key(
    args: &BootstrapArgs,
    config: &microwave_client_config::Config,
) -> Result<HostKeyPolicy, CliError> {
    if let Some(host_key) = args.ssh_verify_host_key {
        return Ok(match host_key {
            HostKeyArg::Always => HostKeyPolicy::Always,
            HostKeyArg::AcceptNew => HostKeyPolicy::AcceptNew,
            HostKeyArg::Never => HostKeyPolicy::Never,
        });
    }
    match knife_string(config, &["ssh_verify_host_key"]).as_deref() {
        None | Some("always") => Ok(HostKeyPolicy::Always),
        Some("accept-new" | "accept_new") => Ok(HostKeyPolicy::AcceptNew),
        Some("never") => Ok(HostKeyPolicy::Never),
        Some(other) => Err(CliError::Message(format!(
            "invalid knife[:ssh_verify_host_key] {other:?}; expected always, accept-new or never"
        ))),
    }
}

fn resolve_sudo(args: &BootstrapArgs, config: &microwave_client_config::Config) -> bool {
    if args.no_sudo {
        return false;
    }
    if args.sudo {
        return true;
    }
    knife_bool(config, &["use_sudo"]).unwrap_or(true)
}

fn resolve_ssl_mode(
    args: &BootstrapArgs,
    config: &microwave_client_config::Config,
) -> Option<NodeSslVerifyMode> {
    if let Some(mode) = args.node_ssl_verify_mode {
        return Some(match mode {
            SslModeArg::Peer => NodeSslVerifyMode::Peer,
            SslModeArg::None => NodeSslVerifyMode::None,
        });
    }
    if let Some(mode) = knife_string(config, &["node_ssl_verify_mode"]) {
        return match mode.as_str() {
            "peer" => Some(NodeSslVerifyMode::Peer),
            "none" => Some(NodeSslVerifyMode::None),
            _ => None,
        };
    }
    if config.ssl_verify_mode == microwave_client_config::SslVerifyMode::VerifyNone {
        Some(NodeSslVerifyMode::None)
    } else {
        None
    }
}

fn resolve_verify_api_cert(
    args: &BootstrapArgs,
    config: &microwave_client_config::Config,
) -> Option<bool> {
    if args.node_verify_api_cert {
        return Some(true);
    }
    if args.no_node_verify_api_cert {
        return Some(false);
    }
    if let Some(verify) = knife_bool(config, &["node_verify_api_cert"]) {
        return Some(verify);
    }
    config.verify_api_cert.then_some(true)
}

fn resolve_secret(
    args: &BootstrapArgs,
    config: &microwave_client_config::Config,
) -> Result<Option<Vec<u8>>, CliError> {
    let Some(path) = args
        .secret_file
        .clone()
        .or_else(|| knife_string(config, &["secret_file"]).map(PathBuf::from))
    else {
        return Ok(None);
    };
    let contents = std::fs::read(&path).map_err(|error| {
        CliError::Message(format!(
            "could not read data bag secret {}: {error}",
            path.display()
        ))
    })?;
    if contents.is_empty() {
        return Err(CliError::Message(format!(
            "data bag secret {} is empty",
            path.display()
        )));
    }
    Ok(Some(contents))
}

fn read_trusted_certs(
    config: &microwave_client_config::Config,
) -> Result<Vec<TrustedCert>, CliError> {
    let Some(directory) = &config.trusted_certs_dir else {
        return Ok(Vec::new());
    };
    let entries = std::fs::read_dir(directory).map_err(|error| {
        CliError::Message(format!(
            "could not read trusted_certs_dir {}: {error}",
            directory.display()
        ))
    })?;
    let mut certs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            CliError::Message(format!(
                "could not read trusted_certs_dir {}: {error}",
                directory.display()
            ))
        })?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let extension = path.extension().and_then(|value| value.to_str());
        if !matches!(extension, Some("crt" | "pem")) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let contents = std::fs::read(&path).map_err(|error| {
            CliError::Message(format!(
                "could not read trusted certificate {}: {error}",
                path.display()
            ))
        })?;
        certs.push(TrustedCert {
            name: name.to_string(),
            contents,
        });
    }
    certs.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(certs)
}

fn resolve_attributes(
    args: &BootstrapArgs,
) -> Result<serde_json::Map<String, serde_json::Value>, CliError> {
    let text = if let Some(json) = &args.json_attributes {
        json.clone()
    } else if let Some(path) = &args.json_attribute_file {
        std::fs::read_to_string(path).map_err(|error| {
            CliError::Message(format!(
                "could not read JSON attributes {}: {error}",
                path.display()
            ))
        })?
    } else {
        return Ok(serde_json::Map::new());
    };
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| CliError::Message(format!("invalid JSON attributes: {error}")))?;
    value
        .as_object()
        .cloned()
        .ok_or_else(|| CliError::Message("JSON attributes must be an object".to_string()))
}

fn split_list(input: Option<&str>) -> Vec<String> {
    input
        .map(|text| {
            text.split(|character: char| character == ',' || character.is_whitespace())
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn knife_string(config: &microwave_client_config::Config, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        config.knife.get(*key).and_then(|value| match value {
            serde_json::Value::String(value) => Some(value.clone()),
            serde_json::Value::Number(value) => Some(value.to_string()),
            serde_json::Value::Bool(value) => Some(value.to_string()),
            _ => None,
        })
    })
}

fn knife_bool(config: &microwave_client_config::Config, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|key| {
        config.knife.get(*key).and_then(|value| match value {
            serde_json::Value::Bool(value) => Some(*value),
            serde_json::Value::String(value) if value == "true" => Some(true),
            serde_json::Value::String(value) if value == "false" => Some(false),
            _ => None,
        })
    })
}

fn knife_u16(config: &microwave_client_config::Config, keys: &[&str]) -> Option<u16> {
    keys.iter().find_map(|key| {
        config.knife.get(*key).and_then(|value| match value {
            serde_json::Value::Number(value) => {
                value.as_u64().and_then(|port| u16::try_from(port).ok())
            }
            serde_json::Value::String(value) => value.parse().ok(),
            _ => None,
        })
    })
}

pub async fn run(session: &Session, args: BootstrapArgs) -> Result<(), CliError> {
    let mut resolved = resolve(session, &args)?;
    let name = resolved.options.node_name.clone();
    let node_path = object_path(&["nodes", name.as_str()]);
    let client_path = object_path(&["clients", name.as_str()]);

    let node_exists = resource_exists(session, &node_path).await?;
    let client_exists = resource_exists(session, &client_path).await?;

    let mut delete_node = false;
    let mut delete_client = false;
    if node_exists {
        if !session.confirm(&format!("Node {name} exists, overwrite it"), false)? {
            return Err(CliError::Exit(crate::exit::ERROR, String::new()));
        }
        delete_node = true;
    }
    if client_exists {
        if !session.confirm(&format!("Client {name} exists, overwrite it"), false)? {
            return Err(CliError::Exit(crate::exit::ERROR, String::new()));
        }
        delete_client = true;
    }
    if delete_node {
        session.api().await?.delete(&node_path).await?;
    }
    if delete_client {
        session.api().await?.delete(&client_path).await?;
    }

    println!("Creating new client for {name}");
    let created = session
        .api()
        .await?
        .post_json(
            "clients",
            &serde_json::json!({"name": &name, "create_key": true}),
        )
        .await?;
    let private_key = crate::commands::key::private_key(&created)
        .ok_or_else(|| {
            CliError::Message(format!(
                "the server did not return a private key for client {name}"
            ))
        })?
        .to_string();

    println!("Creating new node for {name}");
    let node_api = session.api_with_credentials(&name, &private_key).await?;
    let mut normal = resolved.options.attributes.clone();
    let attribute_run_list = normal.remove("run_list");
    let run_list = if resolved.options.run_list.is_empty() {
        attribute_run_list.unwrap_or_else(|| serde_json::json!([]))
    } else {
        serde_json::json!(&resolved.options.run_list)
    };
    if !resolved.options.tags.is_empty() {
        normal.insert(
            "tags".to_string(),
            serde_json::json!(&resolved.options.tags),
        );
    }
    let mut body = serde_json::json!({
        "name": &name,
        "run_list": run_list,
        "normal": normal,
    });
    if let Some(environment) = &resolved.options.environment {
        body["environment"] = serde_json::json!(environment);
    }
    if let Err(error) = node_api.post_json("nodes", &body).await {
        let _ = session.api().await?.delete(&client_path).await;
        return Err(error.into());
    }

    resolved.options.client_pem = private_key;
    let script = render_script(&resolved.options)?;
    let ssh = resolved.ssh;

    println!("Connecting to {} using ssh", ssh.target);
    let code = tokio::task::spawn_blocking(move || run_ssh(&ssh, script.as_bytes()))
        .await
        .map_err(|error| CliError::Message(format!("bootstrap task failed: {error}")))??;

    if code == 0 {
        println!("Bootstrapped {name}");
        Ok(())
    } else {
        Err(CliError::Exit(
            code,
            format!("bootstrap of {name} failed with exit status {code}; see the output above"),
        ))
    }
}

async fn resource_exists(session: &Session, path: &str) -> Result<bool, CliError> {
    match session.api().await?.get_json(path).await {
        Ok(_) => Ok(true),
        Err(ApiError::Server { status: 404, .. }) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::OutputFormat;
    use crate::commands::Ui;
    use microwave_client_config::{Config, SslVerifyMode};

    fn session() -> Session {
        let config = Config {
            node_name: Some("admin".into()),
            chef_server_url: Some("https://chef.example/organizations/acme".into()),
            ssl_verify_mode: SslVerifyMode::VerifyPeer,
            ..Config::default()
        };
        Session::new(
            config,
            Ui {
                format: OutputFormat::Summary,
                verbosity: 0,
                color: false,
                yes: false,
                defaults: false,
                print_after: false,
                editor: None,
                disable_editing: true,
                environment: None,
            },
        )
    }

    fn args(target: &str) -> BootstrapArgs {
        BootstrapArgs {
            target: target.into(),
            node_name: Some("web1".into()),
            ssh_user: None,
            ssh_port: None,
            ssh_identity_file: None,
            ssh_forward_agent: false,
            ssh_gateway: None,
            ssh_verify_host_key: None,
            sudo: false,
            no_sudo: false,
            run_list: None,
            json_attributes: None,
            json_attribute_file: None,
            tags: None,
            bootstrap_version: None,
            bootstrap_url: None,
            channel: None,
            bootstrap_install_command: None,
            bootstrap_preinstall_command: None,
            secret_file: None,
            node_ssl_verify_mode: None,
            node_verify_api_cert: false,
            no_node_verify_api_cert: false,
            bootstrap_template: None,
            policy_name: None,
            policy_group: None,
        }
    }

    #[test]
    fn keeps_an_explicit_user_and_passes_a_bare_host_through() {
        let session = session();
        let resolved = resolve(&session, &args("alice@web1")).unwrap();
        assert_eq!(resolved.ssh.target, "alice@web1");

        let resolved = resolve(&session, &args("web1")).unwrap();
        assert_eq!(resolved.ssh.target, "web1");
    }

    #[test]
    fn an_ssh_user_flag_overrides_the_target_user() {
        let session = session();
        let mut args = args("alice@web1");
        args.ssh_user = Some("deploy".into());
        let resolved = resolve(&session, &args).unwrap();
        assert_eq!(resolved.ssh.target, "deploy@web1");
    }

    #[test]
    fn reads_the_existing_knife_config_as_fallback() {
        let mut session = session();
        session
            .config
            .knife
            .insert("ssh_user".into(), serde_json::json!("rmoriz"));
        session
            .config
            .knife
            .insert("ssh_gateway".into(), serde_json::json!("chef.moriz.net"));
        session
            .config
            .knife
            .insert("bootstrap_version".into(), serde_json::json!("18.8.11"));
        let resolved = resolve(&session, &args("web1")).unwrap();
        assert_eq!(resolved.ssh.target, "rmoriz@web1");
        assert_eq!(resolved.ssh.gateway.as_deref(), Some("chef.moriz.net"));
        assert_eq!(resolved.options.install.version, "18.8.11");
    }

    #[test]
    fn requires_a_node_name() {
        let session = session();
        let mut args = args("web1");
        args.node_name = None;
        let error = resolve(&session, &args).unwrap_err().to_string();
        assert!(error.contains("node name"), "{error}");
    }

    #[test]
    fn splits_run_lists_and_tags() {
        let session = session();
        let mut args = args("web1");
        args.run_list = Some("role[base], recipe[nginx]".into());
        args.tags = Some("web, edge".into());
        let resolved = resolve(&session, &args).unwrap();
        assert_eq!(
            resolved.options.run_list,
            vec!["role[base]", "recipe[nginx]"]
        );
        assert_eq!(resolved.options.tags, vec!["web", "edge"]);
    }

    #[test]
    fn reads_attributes_from_a_file_and_the_environment() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("attrs.json");
        std::fs::write(&path, r#"{"tier":"web"}"#).unwrap();
        let mut session = session();
        session.ui.environment = Some("prod".into());
        let mut args = args("web1");
        args.json_attribute_file = Some(path);
        let resolved = resolve(&session, &args).unwrap();
        assert_eq!(resolved.options.attributes["tier"], "web");
        assert_eq!(resolved.options.environment.as_deref(), Some("prod"));
    }

    #[test]
    fn a_missing_secret_file_is_an_error() {
        let mut session = session();
        session.config.knife.insert(
            "secret_file".into(),
            serde_json::json!("/nonexistent/mwc-secret"),
        );
        let error = resolve(&session, &args("web1")).unwrap_err().to_string();
        assert!(error.contains("secret"), "{error}");
    }

    #[test]
    fn a_missing_server_url_fails_before_ssh() {
        let mut session = session();
        session.config.chef_server_url = None;
        let error = resolve(&session, &args("web1")).unwrap_err().to_string();
        assert!(error.contains("chef_server_url"), "{error}");
    }

    #[test]
    fn rejects_an_unknown_channel_before_the_api() {
        let mut session = session();
        session
            .config
            .knife
            .insert("channel".into(), serde_json::json!("beta"));
        let error = resolve(&session, &args("web1")).unwrap_err().to_string();
        assert!(error.contains("channel"), "{error}");
    }

    #[test]
    fn rejects_templates_and_policyfiles() {
        let session = session();
        let mut arguments = args("web1");
        arguments.bootstrap_template = Some("chef-full".into());
        assert!(resolve(&session, &arguments)
            .unwrap_err()
            .to_string()
            .contains("template"));
        let mut arguments = args("web1");
        arguments.policy_name = Some("base".into());
        assert!(resolve(&session, &arguments)
            .unwrap_err()
            .to_string()
            .contains("policy"));
    }
}
