//! Command dispatch and shared command state.

pub mod raw;

use tokio::sync::OnceCell;

use crate::api::{ApiClient, ApiError};
use crate::cli::OutputFormat;
use crate::config::{Config, ConfigError};
use crate::render::RenderError;

pub struct Ui {
    pub format: OutputFormat,
    pub verbosity: u8,
    pub color: bool,
    pub yes: bool,
    pub print_after: bool,
    pub editor: Option<String>,
    pub disable_editing: bool,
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
    #[error("could not encode JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Message(String),
    #[error("exit {0}")]
    Exit(i32),
}
