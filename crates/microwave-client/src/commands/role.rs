//! `mwc role …`

use std::fmt::Write as _;
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use crate::commands::edit;
use crate::commands::object_file;
use crate::commands::run_list;
use crate::commands::{emit, list_map, print_value, CliError, Session};
use crate::model::role::Role;
use microwave_client_api::url::object_path;

type RunListChange = Box<dyn FnOnce(&mut Vec<Value>)>;

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Show corresponding URIs.
    #[arg(short = 'w', long = "with-uri")]
    pub with_uri: bool,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    pub name: String,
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

    /// The role description.
    #[arg(long = "description")]
    pub description: Option<String>,
}

#[derive(Debug, Args)]
pub struct FromArgs {
    #[command(subcommand)]
    pub command: FromCommand,
}

#[derive(Debug, Subcommand)]
pub enum FromCommand {
    /// Create or update roles from JSON files.
    File(FromFileArgs),
}

#[derive(Debug, Args)]
pub struct FromFileArgs {
    #[arg(required = true, num_args = 1..)]
    pub files: Vec<PathBuf>,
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
    /// Clear the run list.
    Clear(ClearArgs),
}

#[derive(Debug, Args)]
pub struct EntriesArgs {
    pub name: String,
    #[arg(required = true, num_args = 1..)]
    pub entries: Vec<String>,
}

#[derive(Debug, Args)]
pub struct ClearArgs {
    pub name: String,
}

#[derive(Debug, Subcommand)]
pub enum RoleCommand {
    /// List roles.
    List(ListArgs),
    /// Show a role.
    Show(ShowArgs),
    /// Create or update roles from JSON files.
    From(FromArgs),
    /// Create a role in the editor.
    Create(CreateArgs),
    /// Edit a role.
    Edit(EditArgs),
    /// Delete a role.
    #[command(visible_aliases = ["rm", "remove", "del"])]
    Delete(DeleteArgs),
    /// Manage the run list.
    #[command(name = "run_list")]
    RunList(RunListArgs),
}

pub async fn run(session: &Session, command: RoleCommand) -> Result<(), CliError> {
    match command {
        RoleCommand::List(args) => list_map(session, "roles", args.with_uri).await,
        RoleCommand::Show(args) => show(session, args).await,
        RoleCommand::From(args) => match args.command {
            FromCommand::File(args) => from_files(session, args).await,
        },
        RoleCommand::Create(args) => {
            let base = json!({
                "name": args.name,
                "description": args.description.unwrap_or_default(),
                "run_list": [],
                "default_attributes": {},
                "override_attributes": {}
            });
            edit::create(session, "roles", "role", &args.name, base).await
        }
        RoleCommand::Edit(args) => {
            edit::edit_existing(session, &["roles", &args.name], "role", &args.name, false).await
        }
        RoleCommand::Delete(args) => delete(session, &args.name).await,
        RoleCommand::RunList(args) => run_list_command(session, args).await,
    }
}

async fn show(session: &Session, args: ShowArgs) -> Result<(), CliError> {
    let path = object_path(&["roles", &args.name]);
    let raw = session.api().await?.get_json(&path).await?;
    let role = Role::from_value(raw.clone());

    let mut summary = format!(
        "Role Name:   {}\nDescription: {}\nRun List:\n",
        role.name(),
        role.description()
    );
    for entry in role.run_list() {
        let _ = writeln!(summary, "  {entry}");
    }
    emit(session, &raw, summary)
}

async fn from_files(session: &Session, args: FromFileArgs) -> Result<(), CliError> {
    for file in args.files {
        let value = object_file::with_name_from_path(object_file::load(&file)?, &file);
        let name = value
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| CliError::Message("the role JSON has no name".to_string()))?
            .to_string();
        let outcome = object_file::save(
            session.api().await?,
            "roles",
            &object_path(&["roles", &name]),
            &value,
        )
        .await?;
        match outcome {
            object_file::SaveOutcome::Created(_) => println!("Created role[{name}]"),
            object_file::SaveOutcome::Updated(_) => println!("Updated role[{name}]"),
        }
    }
    Ok(())
}

async fn delete(session: &Session, name: &str) -> Result<(), CliError> {
    if !session.confirm(&format!("Do you really want to delete role {name}?"), false)? {
        return Err(CliError::Exit(crate::exit::ERROR, String::new()));
    }
    let path = object_path(&["roles", name]);
    session.api().await?.delete(&path).await?;
    println!("Deleted role[{name}]");
    Ok(())
}

async fn run_list_command(session: &Session, args: RunListArgs) -> Result<(), CliError> {
    let (name, change): (String, RunListChange) = match args.command {
        RunListCommand::Add(args) => {
            let entries = run_list::parse_entries(&args.entries);
            (
                args.name,
                Box::new(move |list| run_list::add(list, &entries)),
            )
        }
        RunListCommand::Remove(args) => {
            let entries = run_list::parse_entries(&args.entries);
            (
                args.name,
                Box::new(move |list| run_list::remove(list, &entries)),
            )
        }
        RunListCommand::Set(args) => {
            let entries = run_list::parse_entries(&args.entries);
            (
                args.name,
                Box::new(move |list| run_list::set(list, &entries)),
            )
        }
        RunListCommand::Clear(args) => (args.name, Box::new(run_list::clear)),
    };

    let path = object_path(&["roles", &name]);
    let api = session.api().await?;
    let mut role = api.get_json(&path).await?;
    let list = if role.get("run_list").is_some_and(Value::is_array) {
        role["run_list"]
            .as_array_mut()
            .expect("run_list is an array")
    } else {
        role["run_list"] = Value::Array(Vec::new());
        role["run_list"]
            .as_array_mut()
            .expect("run_list is an array")
    };
    change(list);
    api.put_json(&path, &role).await?;
    println!("Saved role[{name}]");
    if session.ui.print_after {
        print_value(session, &role)?;
    }
    Ok(())
}
