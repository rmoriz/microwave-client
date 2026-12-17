//! `mwc node …`

use std::fmt::Write as _;
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use crate::commands::edit;
use crate::commands::node_stream::{self, StreamArgs};
use crate::commands::object_file;
use crate::commands::run_list;
use crate::commands::{emit, list_map, print_value, CliError, Session};
use crate::model::node::Node;
use microwave_client_api::url::object_path;
use serde_json::Map;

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
    #[arg(short = 'r', long = "run-list", alias = "run_list")]
    pub run_list: bool,

    /// Show one or more attributes (repeatable).
    #[arg(short = 'a', long = "attribute")]
    pub attributes: Vec<String>,

    /// Character separator for nested attribute names.
    #[arg(short = 'S', long = "field-separator", default_value = ".")]
    pub field_separator: String,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    pub name: String,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    pub name: String,
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    pub name: String,
}

#[derive(Debug, Args)]
pub struct FromArgs {
    #[command(subcommand)]
    pub command: FromCommand,
}

#[derive(Debug, Subcommand)]
pub enum FromCommand {
    /// Create or update a node from a JSON file.
    File(FromFileArgs),
}

#[derive(Debug, Args)]
pub struct FromFileArgs {
    pub file: PathBuf,
}

#[derive(Debug, Args)]
pub struct RunListArgs {
    #[command(subcommand)]
    pub command: RunListCommand,
}

#[derive(Debug, Subcommand)]
pub enum RunListCommand {
    /// Add entries to the run list.
    Add(EntriesArgs),
    /// Remove entries from the run list.
    Remove(EntriesArgs),
    /// Replace the run list.
    Set(EntriesArgs),
}

#[derive(Debug, Args)]
pub struct EntriesArgs {
    pub name: String,
    #[arg(required = true, num_args = 1..)]
    pub entries: Vec<String>,
}

#[derive(Debug, Args)]
pub struct EnvironmentArgs {
    #[command(subcommand)]
    pub command: EnvironmentCommand,
}

#[derive(Debug, Subcommand)]
pub enum EnvironmentCommand {
    /// Set the node's environment.
    Set(SetEnvironmentArgs),
}

#[derive(Debug, Args)]
pub struct SetEnvironmentArgs {
    pub name: String,
    pub environment: String,
}

#[derive(Debug, Subcommand)]
pub enum NodeCommand {
    /// List nodes.
    List(ListArgs),
    /// Show a node.
    Show(ShowArgs),
    /// Create or update a node from a JSON file.
    From(FromArgs),
    /// Create a node in the editor.
    Create(CreateArgs),
    /// Edit a node.
    Edit(EditArgs),
    /// Delete a node.
    #[command(visible_aliases = ["rm", "remove", "del"])]
    Delete(DeleteArgs),
    /// Manage the run list.
    #[command(name = "run_list")]
    RunList(RunListArgs),
    /// Manage the node's environment.
    Environment(EnvironmentArgs),
    /// Stream live converge logs from nodes.
    Stream(StreamArgs),
}

pub async fn run(session: &Session, command: NodeCommand) -> Result<(), CliError> {
    match command {
        NodeCommand::List(args) => match &session.ui.environment {
            Some(environment) => {
                let path = format!("environments/{environment}/nodes");
                list_map(session, &path, args.with_uri).await
            }
            None => list_map(session, "nodes", args.with_uri).await,
        },
        NodeCommand::Show(args) => show(session, args).await,
        NodeCommand::From(args) => match args.command {
            FromCommand::File(args) => from_file(session, args).await,
        },
        NodeCommand::Create(args) => {
            edit::create(
                session,
                "nodes",
                "node",
                &args.name,
                json!({ "name": args.name }),
            )
            .await
        }
        NodeCommand::Edit(args) => {
            edit::edit_existing(session, &["nodes", &args.name], "node", &args.name, true).await
        }
        NodeCommand::Delete(args) => delete(session, &args.name).await,
        NodeCommand::RunList(args) => run_list_command(session, args).await,
        NodeCommand::Environment(args) => match args.command {
            EnvironmentCommand::Set(args) => set_environment(session, args).await,
        },
        NodeCommand::Stream(args) => node_stream::run(session, args).await,
    }
}

async fn show(session: &Session, args: ShowArgs) -> Result<(), CliError> {
    let path = object_path(&["nodes", &args.name]);
    let raw = session.api().await?.get_json(&path).await?;
    let node = Node::from_value(raw.clone());

    if !args.attributes.is_empty() {
        let mut selected = Map::new();
        for attribute in &args.attributes {
            let path: Vec<&str> = attribute.split(&args.field_separator).collect();
            let value = crate::model::dig(&raw, &path)
                .cloned()
                .unwrap_or(Value::Null);
            selected.insert(attribute.clone(), value);
        }
        let selected = Value::Object(selected);
        let mut summary = String::new();
        if let Some(object) = selected.as_object() {
            for (attribute, value) in object {
                let _ = writeln!(summary, "{attribute}: {value}");
            }
        }
        return emit(session, &selected, summary);
    }

    let summary = if args.run_list {
        format!("Run List: {}\n", node.run_list().join(", "))
    } else if session.ui.environment.is_some() {
        format!("Environment: {}\n", node.environment())
    } else {
        summarize(&node)
    };
    emit(session, &raw, summary)
}

async fn from_file(session: &Session, args: FromFileArgs) -> Result<(), CliError> {
    let value = object_file::with_name_from_path(object_file::load(&args.file)?, &args.file);
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| CliError::Message("the node JSON has no name".to_string()))?
        .to_string();
    let outcome = object_file::save(
        session.api().await?,
        "nodes",
        &object_path(&["nodes", &name]),
        &value,
    )
    .await?;
    match outcome {
        object_file::SaveOutcome::Created(_) => println!("Created node[{name}]"),
        object_file::SaveOutcome::Updated(_) => println!("Updated node[{name}]"),
    }
    Ok(())
}

async fn delete(session: &Session, name: &str) -> Result<(), CliError> {
    if !session.confirm(&format!("Do you really want to delete node {name}?"), false)? {
        return Err(CliError::Exit(crate::exit::ERROR, String::new()));
    }
    let path = object_path(&["nodes", name]);
    session.api().await?.delete(&path).await?;
    println!("Deleted node[{name}]");
    Ok(())
}

async fn run_list_command(session: &Session, args: RunListArgs) -> Result<(), CliError> {
    match args.command {
        RunListCommand::Add(args) => {
            let entries = run_list::parse_entries(&args.entries);
            mutate(
                session,
                &args.name,
                |node| {
                    run_list::add(run_list_mut(node), &entries);
                    Ok(())
                },
                &format!("Saved node[{}]", args.name),
            )
            .await
        }
        RunListCommand::Remove(args) => {
            let entries = run_list::parse_entries(&args.entries);
            mutate(
                session,
                &args.name,
                |node| {
                    run_list::remove(run_list_mut(node), &entries);
                    Ok(())
                },
                &format!("Saved node[{}]", args.name),
            )
            .await
        }
        RunListCommand::Set(args) => {
            let entries = run_list::parse_entries(&args.entries);
            mutate(
                session,
                &args.name,
                |node| {
                    run_list::set(run_list_mut(node), &entries);
                    Ok(())
                },
                &format!("Saved node[{}]", args.name),
            )
            .await
        }
    }
}

async fn set_environment(session: &Session, args: SetEnvironmentArgs) -> Result<(), CliError> {
    let environment = args.environment.clone();
    mutate(
        session,
        &args.name,
        move |node| {
            node["chef_environment"] = Value::String(environment);
            Ok(())
        },
        &format!("Saved node[{}]", args.name),
    )
    .await
}

async fn mutate(
    session: &Session,
    name: &str,
    change: impl FnOnce(&mut Value) -> Result<(), CliError>,
    message: &str,
) -> Result<(), CliError> {
    let path = object_path(&["nodes", name]);
    let api = session.api().await?;
    let mut node = api.get_json(&path).await?;
    change(&mut node)?;
    api.put_json(&path, &node).await?;
    println!("{message}");
    if session.ui.print_after {
        print_value(session, &node)?;
    }
    Ok(())
}

fn run_list_mut(node: &mut Value) -> &mut Vec<Value> {
    if !node.get("run_list").is_some_and(Value::is_array) {
        node["run_list"] = Value::Array(Vec::new());
    }
    node["run_list"]
        .as_array_mut()
        .expect("run_list is an array")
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
