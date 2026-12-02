//! `mwc recipe …`

use clap::{Args, Subcommand};
use serde_json::Value;

use crate::commands::{emit, CliError, Session};

#[derive(Debug, Args)]
pub struct ListArgs {}

#[derive(Debug, Subcommand)]
pub enum RecipeCommand {
    /// List recipes known to the server.
    List(ListArgs),
}

pub async fn run(session: &Session, command: RecipeCommand) -> Result<(), CliError> {
    match command {
        RecipeCommand::List(_) => {
            let raw = session.api().await?.get_json("cookbooks/_recipes").await?;
            let mut names: Vec<String> = raw
                .as_array()
                .map(|recipes| {
                    recipes
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            let text = if names.is_empty() {
                String::new()
            } else {
                format!("{}\n", names.join("\n"))
            };
            let value = Value::Array(names.into_iter().map(Value::String).collect());
            emit(session, &value, text)
        }
    }
}
