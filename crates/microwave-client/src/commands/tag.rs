//! `mwc tag …` — node tags.

use clap::{Args, Subcommand};
use serde_json::Value;

use crate::commands::{CliError, Session};
use microwave_client_api::url::object_path;

#[derive(Debug, Args)]
pub struct ListArgs {
    pub node: String,
}

#[derive(Debug, Args)]
pub struct TagArgs {
    pub node: String,
    #[arg(required = true, num_args = 1..)]
    pub tags: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub enum TagCommand {
    /// List a node's tags.
    List(ListArgs),
    /// Add tags to a node.
    Create(TagArgs),
    /// Remove tags from a node.
    #[command(visible_aliases = ["rm", "remove", "del"])]
    Delete(TagArgs),
}

pub async fn run(session: &Session, command: TagCommand) -> Result<(), CliError> {
    match command {
        TagCommand::List(args) => list(session, &args.node).await,
        TagCommand::Create(args) => mutate(session, &args.node, &args.tags, true).await,
        TagCommand::Delete(args) => mutate(session, &args.node, &args.tags, false).await,
    }
}

async fn list(session: &Session, node: &str) -> Result<(), CliError> {
    let raw = session
        .api()
        .await?
        .get_json(&object_path(&["nodes", node]))
        .await?;
    let tags = tags(&raw);
    let text = if tags.is_empty() {
        String::new()
    } else {
        format!("{}\n", tags.join("\n"))
    };
    let value = Value::Array(tags.into_iter().map(Value::String).collect());
    crate::commands::emit(session, &value, text)
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "add selects add versus remove; a two-variant enum would only rename the flag"
)]
async fn mutate(
    session: &Session,
    node: &str,
    requested: &[String],
    add: bool,
) -> Result<(), CliError> {
    let path = object_path(&["nodes", node]);
    let api = session.api().await?;
    let mut raw = api.get_json(&path).await?;
    let mut current = tags(&raw);
    if add {
        for tag in requested {
            if !current.contains(tag) {
                current.push(tag.clone());
            }
        }
    } else {
        current.retain(|tag| !requested.contains(tag));
    }
    if !raw.get("normal").is_some_and(Value::is_object) {
        raw["normal"] = Value::Object(serde_json::Map::new());
    }
    raw["normal"]["tags"] = Value::Array(current.into_iter().map(Value::String).collect());
    api.put_json(&path, &raw).await?;
    println!("Saved node[{node}]");
    Ok(())
}

fn tags(node: &Value) -> Vec<String> {
    let read = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .map(|tags| {
                tags.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let normal = node
        .get("normal")
        .and_then(|normal| normal.get("tags"))
        .map(read)
        .unwrap_or_default();
    if normal.is_empty() {
        node.get("tags").map(read).unwrap_or_default()
    } else {
        normal
    }
}
