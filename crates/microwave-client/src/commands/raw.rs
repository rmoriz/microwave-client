//! `mwk raw` — send an arbitrary signed API request.

use std::path::PathBuf;

use clap::Args;
use reqwest::Method;
use serde_json::Value;

use crate::cli::OutputFormat;
use crate::commands::{CliError, Session};
use crate::render;

#[derive(Debug, Args)]
pub struct RawArgs {
    /// The request path, for example /nodes/web1.
    pub path: String,

    /// The HTTP method.
    #[arg(short = 'm', long = "method", default_value = "GET")]
    pub method: String,

    /// Pretty-print the JSON response.
    #[arg(short = 'p', long = "pretty")]
    pub pretty: bool,

    /// Read the request body from a file.
    #[arg(short = 'i', long = "input")]
    pub input: Option<PathBuf>,
}

pub async fn run(session: &Session, args: RawArgs) -> Result<(), CliError> {
    let method = Method::from_bytes(args.method.to_ascii_uppercase().as_bytes())
        .map_err(|_| CliError::Message(format!("invalid HTTP method {:?}", args.method)))?;

    let body = match &args.input {
        Some(path) => Some(tokio::fs::read(path).await.map_err(|error| {
            CliError::Message(format!("could not read {}: {error}", path.display()))
        })?),
        None => None,
    };

    let bytes = session
        .api()
        .await?
        .request(method, &args.path, body.as_deref())
        .await?;
    if bytes.is_empty() {
        return Ok(());
    }

    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|error| CliError::Message(format!("response is not JSON: {error}")))?;

    let output = match (args.pretty, session.ui.format) {
        (true, _) | (false, OutputFormat::Json) => {
            format!("{}\n", serde_json::to_string_pretty(&value)?)
        }
        (false, OutputFormat::Yaml) => render::output(OutputFormat::Yaml, &value)?,
        (false, OutputFormat::Pp) => render::output(OutputFormat::Pp, &value)?,
        _ => format!("{}\n", serde_json::to_string(&value)?),
    };
    print!("{output}");
    Ok(())
}
