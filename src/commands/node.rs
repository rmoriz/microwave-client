//! `mwk node …`

use clap::{Args, Subcommand};
use serde_json::Value;

use crate::api::url::object_path;
use crate::commands::{emit, list_map, CliError, Session};
use crate::model::node::Node;

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Show corresponding URIs.
    #[arg(short = 'w', long = "with-uri")]
    pub with_uri: bool,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    pub name: String,

    /// Show only the run list.
    #[arg(short = 'r', long = "run-list")]
    pub run_list: bool,
}

#[derive(Debug, Subcommand)]
pub enum NodeCommand {
    /// List nodes.
    List(ListArgs),
    /// Show a node.
    Show(ShowArgs),
}

pub async fn run(session: &Session, command: NodeCommand) -> Result<(), CliError> {
    match command {
        NodeCommand::List(args) => list_map(session, "nodes", args.with_uri).await,
        NodeCommand::Show(args) => show(session, args).await,
    }
}

async fn show(session: &Session, args: ShowArgs) -> Result<(), CliError> {
    let path = object_path(&["nodes", &args.name]);
    let raw = session.api().await?.get_json(&path).await?;
    let node = Node::from_value(raw.clone());

    let summary = if args.run_list {
        format!("Run List: {}\n", node.run_list().join(", "))
    } else if let Some(environment) = &session.ui.environment {
        format!("Environment: {environment}\n")
    } else {
        summarize(&node)
    };
    emit(session, &raw, summary)
}

fn summarize(node: &Node) -> String {
    let fqdn = node
        .attribute_string(&["automatic", "fqdn"])
        .or_else(|| node.attribute_string(&["fqdn"]))
        .unwrap_or("");
    let ip = node
        .attribute_string(&["automatic", "ipaddress"])
        .or_else(|| node.attribute_string(&["ipaddress"]))
        .unwrap_or("");
    let roles = string_list(node.attribute(&["automatic", "roles"]));
    let recipes = string_list(node.attribute(&["automatic", "recipes"]));
    let platform = node
        .attribute_string(&["automatic", "platform"])
        .unwrap_or("");
    let platform_version = node
        .attribute_string(&["automatic", "platform_version"])
        .unwrap_or("");

    format!(
        "Node Name:   {}\nEnvironment: {}\nFQDN:        {fqdn}\nIP:          {ip}\nRun List:    {}\nRoles:       {}\nRecipes:     {}\nPlatform:    {platform} {platform_version}\nTags:        {}\n",
        node.name(),
        node.environment(),
        node.run_list().join(", "),
        roles.join(", "),
        recipes.join(", "),
        node.tags().join(", ")
    )
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}
