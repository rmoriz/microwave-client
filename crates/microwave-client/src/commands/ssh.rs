//! `mwc ssh` — run one command on Chef nodes over OpenSSH.

use std::path::PathBuf;

use clap::{ArgAction, Args};
use microwave_client_config::Config;
use microwave_client_ssh::{
    manual_hosts, run as run_hosts, select_hosts, SshSettings, DEFAULT_TIMEOUT,
};

use crate::commands::{CliError, Session};

#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per ssh flag; clap needs a field per flag"
)]
#[derive(Debug, Args)]
pub struct SshArgs {
    /// The Chef search query (or a space-separated host list with -m).
    pub query: String,

    /// The command to run on every host.
    #[arg(
        required = true,
        num_args = 1..,
        trailing_var_arg = true,
        allow_hyphen_values = true
    )]
    pub command: Vec<String>,

    /// Node attribute used as the SSH target (dot paths allowed).
    #[arg(short = 'a', long = "attribute")]
    pub attribute: Option<String>,

    /// Node attribute used as the output prefix.
    #[arg(long = "prefix-attribute")]
    pub prefix_attribute: Option<String>,

    /// Treat the query as a space-separated host list.
    #[arg(short = 'm', long = "manual-list")]
    pub manual: bool,

    /// Maximum parallel SSH processes.
    #[arg(short = 'C', long = "concurrency")]
    pub concurrency: Option<usize>,

    /// SSH login user.
    #[arg(
        short = 'x',
        long = "ssh-user",
        visible_alias = "connection-user",
        short_alias = 'U'
    )]
    pub ssh_user: Option<String>,

    /// SSH identity file.
    #[arg(short = 'i', long = "ssh-identity-file")]
    pub ssh_identity_file: Option<PathBuf>,

    #[expect(
        clippy::doc_markdown,
        reason = "this doc comment is clap help text, not rustdoc"
    )]
    /// SSH port (omit to let ssh_config decide).
    #[arg(short = 'p', long = "ssh-port", visible_alias = "connection-port")]
    pub ssh_port: Option<u16>,

    /// SSH jump host.
    #[arg(short = 'G', long = "ssh-gateway")]
    pub ssh_gateway: Option<String>,

    /// Forward the ssh-agent.
    #[arg(short = 'A', long = "forward-agent")]
    pub forward_agent: bool,

    /// Verify host keys.
    #[arg(
        long = "host-key-verify",
        action = ArgAction::SetTrue,
        overrides_with = "no_host_key_verify"
    )]
    pub host_key_verify: bool,

    /// Do not verify host keys.
    #[arg(
        long = "no-host-key-verify",
        action = ArgAction::SetTrue,
        overrides_with = "host_key_verify"
    )]
    pub no_host_key_verify: bool,

    /// SSH connection timeout in seconds.
    #[arg(short = 't', long = "ssh-timeout")]
    pub ssh_timeout: Option<u64>,

    /// Request a PTY.
    #[arg(long = "pty", action = ArgAction::SetTrue, overrides_with = "no_pty")]
    pub pty: bool,

    /// Do not request a PTY.
    #[arg(long = "no-pty", action = ArgAction::SetTrue, overrides_with = "pty")]
    pub no_pty: bool,

    /// Stop after the first failed host (long-only: -e is --editor).
    #[arg(long = "exit-on-error")]
    pub exit_on_error: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedSsh {
    pub settings: SshSettings,
    pub attribute: Option<String>,
    pub prefix_attribute: Option<String>,
    pub manual: bool,
    pub query: String,
    pub command: String,
}

pub(crate) fn resolve(session: &Session, args: &SshArgs) -> Result<ResolvedSsh, CliError> {
    if let Some(first) = args.command.first() {
        if matches!(
            first.as_str(),
            "interactive" | "screen" | "tmux" | "macterm" | "cssh"
        ) {
            return Err(CliError::Message(format!(
                "ssh mode {first:?} is not supported"
            )));
        }
    }
    let command = args.command.join(" ");

    let config = &session.config;
    let attribute = args
        .attribute
        .clone()
        .or_else(|| knife_string(config, &["ssh_attribute"]));
    let prefix_attribute = args.prefix_attribute.clone();
    let user = args
        .ssh_user
        .clone()
        .or_else(|| knife_string(config, &["ssh_user", "connection_user"]));
    let identity_file = args
        .ssh_identity_file
        .clone()
        .or_else(|| knife_string(config, &["ssh_identity_file"]).map(PathBuf::from));
    let port = args
        .ssh_port
        .or_else(|| knife_u16(config, &["ssh_port", "connection_port"]));
    let gateway = args
        .ssh_gateway
        .clone()
        .or_else(|| knife_string(config, &["ssh_gateway"]));
    let forward_agent = args.forward_agent
        || knife_bool(config, &["forward_agent", "ssh_forward_agent"]).unwrap_or(false);
    let host_key_verify = args.host_key_verify || !args.no_host_key_verify;
    let timeout = args
        .ssh_timeout
        .or_else(|| knife_u64(config, &["ssh_timeout"]))
        .unwrap_or(DEFAULT_TIMEOUT);
    let pty = args.pty && !args.no_pty;

    Ok(ResolvedSsh {
        settings: SshSettings {
            user,
            identity_file,
            port,
            gateway,
            forward_agent,
            host_key_verify,
            timeout,
            pty,
            concurrency: args.concurrency.unwrap_or(10),
            exit_on_error: args.exit_on_error,
        },
        attribute,
        prefix_attribute,
        manual: args.manual,
        query: args.query.clone(),
        command,
    })
}

pub async fn run(session: &Session, args: SshArgs) -> Result<(), CliError> {
    let resolved = resolve(session, &args)?;
    let hosts = if resolved.manual {
        manual_hosts(&resolved.query)
    } else {
        let mut filter = serde_json::json!({
            "fqdn": ["fqdn"],
            "cloud": ["cloud"],
        });
        if let Some(attribute) = &resolved.attribute {
            filter["target"] = serde_json::json!(attribute.split('.').collect::<Vec<_>>());
        }
        if let Some(attribute) = &resolved.prefix_attribute {
            filter["prefix"] = serde_json::json!(attribute.split('.').collect::<Vec<_>>());
        }
        let (_, rows) = crate::commands::search::fetch_all(
            session.api().await?,
            "node",
            &resolved.query,
            0,
            1000,
            Some(&filter),
        )
        .await?;
        let selection = select_hosts(
            &rows,
            resolved.attribute.as_deref(),
            resolved.prefix_attribute.as_deref(),
        );
        if selection.hosts.is_empty() {
            let message = if rows.is_empty() {
                "No nodes returned from search".to_string()
            } else {
                format!(
                    "{} nodes found, but does not have the required attribute to establish the connection; use --attribute",
                    selection.skipped
                )
            };
            return Err(CliError::Exit(10, message));
        }
        selection.hosts
    };

    if hosts.is_empty() {
        return Err(CliError::Exit(10, "No hosts given".to_string()));
    }

    let outcome = run_hosts(&hosts, &resolved.settings, &resolved.command).await;
    if outcome.status == 0 {
        Ok(())
    } else {
        Err(CliError::Exit(outcome.status, String::new()))
    }
}

fn knife_string(config: &Config, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        config.knife.get(*key).and_then(|value| match value {
            serde_json::Value::String(value) => Some(value.clone()),
            _ => None,
        })
    })
}

fn knife_bool(config: &Config, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|key| {
        config.knife.get(*key).and_then(|value| match value {
            serde_json::Value::Bool(value) => Some(*value),
            serde_json::Value::String(value) if value == "true" => Some(true),
            serde_json::Value::String(value) if value == "false" => Some(false),
            _ => None,
        })
    })
}

fn knife_u16(config: &Config, keys: &[&str]) -> Option<u16> {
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

fn knife_u64(config: &Config, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|key| {
        config.knife.get(*key).and_then(|value| match value {
            serde_json::Value::Number(value) => value.as_u64(),
            serde_json::Value::String(value) => value.parse().ok(),
            _ => None,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::OutputFormat;
    use crate::commands::{Session, Ui};
    use microwave_client_config::Config;

    fn session() -> Session {
        Session::new(
            Config::default(),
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

    fn args() -> SshArgs {
        SshArgs {
            query: "role:web".into(),
            command: vec!["hostname".into()],
            attribute: None,
            prefix_attribute: None,
            manual: false,
            concurrency: None,
            ssh_user: None,
            ssh_identity_file: None,
            ssh_port: None,
            ssh_gateway: None,
            forward_agent: false,
            host_key_verify: false,
            no_host_key_verify: false,
            ssh_timeout: None,
            pty: false,
            no_pty: false,
            exit_on_error: false,
        }
    }

    #[test]
    fn joins_the_command_and_keeps_the_query() {
        let mut args = args();
        args.command = vec!["hostname;".into(), "uptime".into()];
        let resolved = resolve(&session(), &args).unwrap();
        assert_eq!(resolved.query, "role:web");
        assert_eq!(resolved.command, "hostname; uptime");
    }

    #[test]
    fn config_fallbacks_are_applied() {
        let mut session = session();
        session
            .config
            .knife
            .insert("ssh_user".into(), serde_json::json!("alice"));
        session
            .config
            .knife
            .insert("ssh_timeout".into(), serde_json::json!(30));
        session
            .config
            .knife
            .insert("ssh_attribute".into(), serde_json::json!("wt0"));
        let resolved = resolve(&session, &args()).unwrap();
        assert_eq!(resolved.settings.user.as_deref(), Some("alice"));
        assert_eq!(resolved.settings.timeout, 30);
        assert_eq!(resolved.attribute.as_deref(), Some("wt0"));
    }

    #[test]
    fn rejects_unsupported_interactive_modes() {
        let mut args = args();
        args.command = vec!["interactive".into()];
        assert!(resolve(&session(), &args)
            .unwrap_err()
            .to_string()
            .contains("not supported"));
    }
}
