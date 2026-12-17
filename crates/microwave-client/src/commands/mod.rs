//! Command dispatch and shared command state.

pub mod acl;
pub mod bastion;
pub mod bootstrap;
pub mod client;
pub mod completions;
pub mod config;
pub mod configure;
pub mod cookbook;
pub mod data_bag;
pub mod edit;
pub mod environment;
pub mod group;
pub mod key;
pub mod node;
pub mod node_stream;
pub mod object_file;
pub mod org;
pub mod raw;
pub mod recipe;
pub mod role;
pub mod run_list;
pub mod search;
pub mod ssh;
pub mod ssl;
pub mod status;
pub mod tag;
pub mod user;

use std::fmt::Write as _;
use std::io::Write;

use serde_json::Value;
use tokio::sync::OnceCell;

use crate::cli::OutputFormat;
use crate::render::{self, RenderError};
use microwave_client_api::{ApiClient, ApiError};
use microwave_client_config::{Config, ConfigError};

#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per global CLI flag; clap needs a field per flag"
)]
#[derive(Debug)]
pub struct Ui {
    pub format: OutputFormat,
    pub verbosity: u8,
    pub color: bool,
    pub yes: bool,
    pub defaults: bool,
    pub print_after: bool,
    pub editor: Option<String>,
    pub disable_editing: bool,
    pub environment: Option<String>,
}

#[derive(Debug)]
pub struct Session {
    pub config: Config,
    pub ui: Ui,
    api: OnceCell<ApiClient>,
    root_api: OnceCell<ApiClient>,
}

impl Session {
    pub fn new(config: Config, ui: Ui) -> Self {
        Self {
            config,
            ui,
            api: OnceCell::new(),
            root_api: OnceCell::new(),
        }
    }

    pub async fn api(&self) -> Result<&ApiClient, CliError> {
        self.api
            .get_or_try_init(|| self.build_api(&self.config))
            .await
    }

    /// An API client for the Chef Infra Server root, without an organization.
    ///
    /// Uses the same credentials, proxy, bastion tunnel and TLS settings as
    /// [`Session::api`] and is cached the same way.
    pub async fn root_api(&self) -> Result<&ApiClient, CliError> {
        self.root_api
            .get_or_try_init(|| async {
                let mut config = self.config.clone();
                config.chef_server_url = Some(self.root_url()?);
                self.build_api(&config).await
            })
            .await
    }

    /// An API client for the root with a fixed API version header.
    ///
    /// `x-ops-server-api-version` is part of the signature, so a versioned
    /// request needs its own client.
    pub async fn root_api_versioned(&self, version: &str) -> Result<ApiClient, CliError> {
        let mut config = self.config.clone();
        config.chef_server_url = Some(self.root_url()?);
        config.api_version = version.to_string();
        self.build_api(&config).await
    }

    /// An API client scoped to the organization `org`.
    pub async fn org_api(&self, org: &str) -> Result<ApiClient, CliError> {
        let mut config = self.config.clone();
        config.chef_server_url = Some(format!("{}/organizations/{org}", self.root_url()?));
        self.build_api(&config).await
    }

    fn root_url(&self) -> Result<String, CliError> {
        let root = self.config.chef_server_root()?;
        // An explicit `chef_server_root` is not trimmed by the config crate.
        Ok(root.trim_end_matches('/').to_string())
    }

    async fn build_api(&self, config: &Config) -> Result<ApiClient, CliError> {
        let settings = microwave_client_bastion::Settings::from_config(config)
            .map_err(|error| CliError::Message(error.to_string()))?;
        let proxy = match settings {
            None => None,
            Some(settings) => {
                let active = microwave_client_bastion::active_port(&settings);
                let mut port = active.unwrap_or_else(|| settings.preferred_or_default());
                if microwave_client_bastion::auto_start_enabled(config) {
                    let timeout = microwave_client_bastion::configured_timeout(config);
                    if active.is_none() {
                        eprintln!(
                            "Starting bastion tunnel to {} (timeout {timeout}s)",
                            settings.target()
                        );
                    }
                    let state = microwave_client_bastion::ensure_tunnel(&settings, timeout)
                        .await
                        .map_err(|error| CliError::Message(error.to_string()))?;
                    if active.is_none() {
                        if let Some(preferred) = settings.preferred_port {
                            if preferred != state.port {
                                eprintln!(
                                    "Port {preferred} is in use; using port {} instead",
                                    state.port
                                );
                            }
                        }
                    }
                    port = state.port;
                }
                Some(format!("socks5h://127.0.0.1:{port}"))
            }
        };
        ApiClient::new(config, self.ui.verbosity, proxy).map_err(CliError::from)
    }

    /// Build an API client with a different client name and private key.
    pub async fn api_with_credentials(
        &self,
        node_name: &str,
        private_key: &str,
    ) -> Result<ApiClient, CliError> {
        let mut config = self.config.clone();
        config.node_name = Some(node_name.to_string());
        config.client_key = None;
        config.client_key_contents = Some(private_key.to_string());
        self.build_api(&config).await
    }

    /// Ask for confirmation unless `-y/--yes` was given. The default is "no".
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "default is the answer taken for an empty line; it is the prompt's default"
    )]
    pub fn confirm(&self, prompt: &str, default: bool) -> Result<bool, CliError> {
        if self.ui.yes {
            return Ok(true);
        }
        print!("{prompt} {} ", if default { "(Y/n)" } else { "(Y/N)" });
        std::io::stdout().flush().ok();
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|error| CliError::Message(format!("could not read the answer: {error}")))?;
        let answer = answer.trim().to_ascii_lowercase();
        Ok(match answer.as_str() {
            "" => default,
            "y" | "yes" => true,
            _ => false,
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CliError {
    #[error("{0}")]
    Config(#[from] ConfigError),
    #[error("{0}")]
    Api(#[from] ApiError),
    #[error("{0}")]
    Render(#[from] RenderError),
    #[error("{0}")]
    Cookbook(#[from] microwave_client_cookbook::CookbookError),
    #[error("{0}")]
    Bootstrap(#[from] microwave_client_bootstrap::BootstrapError),
    #[error("{0}")]
    Bastion(#[from] microwave_client_bastion::BastionError),
    #[error("{0}")]
    DataBag(#[from] microwave_client_data_bag::DataBagError),
    #[error("{0}")]
    Admin(#[from] microwave_client_admin::AdminError),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Editor(#[from] crate::editor::EditorError),
    #[error("{0}")]
    Message(String),
    #[error("{1}")]
    Exit(i32, String),
}

/// Print a value: a command-specific summary in `summary` format, otherwise
/// the requested interchange format.
#[expect(
    clippy::needless_pass_by_value,
    reason = "every caller builds the summary as an owned String; taking &str would add a borrow at each call site"
)]
pub fn emit(session: &Session, value: &Value, summary: String) -> Result<(), CliError> {
    match session.ui.format {
        OutputFormat::Summary => print!("{summary}"),
        format => print!("{}", render::output(format, value)?),
    }
    Ok(())
}

/// Print a value in the configured output format.
pub fn print_value(session: &Session, value: &Value) -> Result<(), CliError> {
    print!("{}", render::output(session.ui.format, value)?);
    Ok(())
}

/// Render a `{"name": "uri"}` map as a list, like knife's `format_list_for_display`.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "with_uri selects the knife display shape; a two-variant enum would only rename it"
)]
pub async fn list_map(session: &Session, path: &str, with_uri: bool) -> Result<(), CliError> {
    let raw = session.api().await?.get_json(path).await?;
    let map = raw.as_object().cloned().unwrap_or_default();
    let mut names: Vec<String> = map.keys().cloned().collect();
    names.sort();

    if with_uri {
        let mut text = String::new();
        for name in &names {
            let _ = writeln!(text, "{name}: {}", map[name].as_str().unwrap_or(""));
        }
        emit(session, &Value::Object(map), text)
    } else {
        let text = if names.is_empty() {
            String::new()
        } else {
            format!("{}\n", names.join("\n"))
        };
        let value = Value::Array(names.into_iter().map(Value::String).collect());
        emit(session, &value, text)
    }
}

/// Validate a Knife name and reject the `.`/`..` path segments.
///
/// This is the shared validation for the admin commands: the name rule keeps
/// out `/` and whitespace, and the two dot names would climb out of the URL
/// segment even though the rule accepts them.
pub(crate) fn valid_knife_name<'a>(kind: &str, name: &'a str) -> Result<&'a str, CliError> {
    if name == "." || name == ".." || !microwave_client_admin::valid_name(name) {
        return Err(CliError::Message(format!(
            "invalid {kind} name {name:?}: use letters, digits, '-', '_' and '.'"
        )));
    }
    Ok(name)
}
