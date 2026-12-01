//! Command dispatch and shared command state.

pub mod client;
pub mod data_bag;
pub mod environment;
pub mod node;
pub mod raw;
pub mod recipe;
pub mod role;

use serde_json::Value;
use tokio::sync::OnceCell;

use crate::api::{ApiClient, ApiError};
use crate::cli::OutputFormat;
use crate::config::{Config, ConfigError};
use crate::render::{self, RenderError};

pub struct Ui {
    pub format: OutputFormat,
    pub verbosity: u8,
    pub color: bool,
    pub yes: bool,
    pub print_after: bool,
    pub editor: Option<String>,
    pub disable_editing: bool,
    pub environment: Option<String>,
}

pub struct Session {
    pub config: Config,
    pub ui: Ui,
    api: OnceCell<ApiClient>,
}

impl Session {
    pub fn new(config: Config, ui: Ui) -> Self {
        Self {
            config,
            ui,
            api: OnceCell::new(),
        }
    }

    pub async fn api(&self) -> Result<&ApiClient, CliError> {
        self.api
            .get_or_try_init(|| async { ApiClient::new(&self.config).map_err(CliError::from) })
            .await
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
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Message(String),
    #[error("exit {0}")]
    Exit(i32),
}

/// Print a value: a command-specific summary in `summary` format, otherwise
/// the requested interchange format.
pub fn emit(session: &Session, value: &Value, summary: String) -> Result<(), CliError> {
    match session.ui.format {
        OutputFormat::Summary => print!("{summary}"),
        format => print!("{}", render::output(format, value)?),
    }
    Ok(())
}

/// Render a `{"name": "uri"}` map as a list, like knife's `format_list_for_display`.
pub async fn list_map(session: &Session, path: &str, with_uri: bool) -> Result<(), CliError> {
    let raw = session.api().await?.get_json(path).await?;
    let map = raw.as_object().cloned().unwrap_or_default();
    let mut names: Vec<String> = map.keys().cloned().collect();
    names.sort();

    if with_uri {
        let text: String = names
            .iter()
            .map(|name| format!("{name}: {}\n", map[name].as_str().unwrap_or("")))
            .collect();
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
