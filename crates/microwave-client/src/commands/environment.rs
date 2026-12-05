//! `mwc environment …`

use std::fmt::Write as _;
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use crate::commands::edit;
use crate::commands::object_file;
use crate::commands::{emit, list_map, CliError, Session};
use crate::model::environment::Environment;
use microwave_client_api::url::object_path;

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
}

#[derive(Debug, Args)]
pub struct FromArgs {
    #[command(subcommand)]
    pub command: FromCommand,
}

#[derive(Debug, Subcommand)]
pub enum FromCommand {
    /// Create or update environments from JSON files.
    File(FromFileArgs),
}

#[derive(Debug, Args)]
pub struct FromFileArgs {
    #[arg(required = true, num_args = 1..)]
    pub files: Vec<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum EnvironmentCommand {
    /// List environments.
    List(ListArgs),
    /// Show an environment.
    Show(ShowArgs),
    /// Create or update environments from JSON files.
    From(FromArgs),
    /// Create an environment in the editor.
    Create(CreateArgs),
    /// Edit an environment.
    Edit(EditArgs),
    /// Delete an environment.
    #[command(visible_aliases = ["rm", "remove", "del"])]
    Delete(DeleteArgs),
}

pub async fn run(session: &Session, command: EnvironmentCommand) -> Result<(), CliError> {
    match command {
        EnvironmentCommand::List(args) => list_map(session, "environments", args.with_uri).await,
        EnvironmentCommand::Show(args) => show(session, args).await,
        EnvironmentCommand::From(args) => match args.command {
            FromCommand::File(args) => from_files(session, args).await,
        },
        EnvironmentCommand::Create(args) => {
            let base = json!({
                "name": args.name,
                "description": "",
                "default_attributes": {},
                "override_attributes": {},
                "cookbook_versions": {}
            });
            edit::create(session, "environments", "environment", &args.name, base).await
        }
        EnvironmentCommand::Edit(args) => {
            edit::edit_existing(
                session,
                &["environments", &args.name],
                "environment",
                &args.name,
                false,
            )
            .await
        }
        EnvironmentCommand::Delete(args) => delete(session, &args.name).await,
    }
}

async fn show(session: &Session, args: ShowArgs) -> Result<(), CliError> {
    let path = object_path(&["environments", &args.name]);
    let raw = session.api().await?.get_json(&path).await?;
    let environment = Environment::from_value(raw.clone());

    let mut summary = format!(
        "Environment Name: {}\nDescription:      {}\nCookbook Versions:\n",
        environment.name(),
        environment.description()
    );
    for (name, constraint) in environment.cookbook_versions() {
        let _ = writeln!(summary, "  {name}: {constraint}");
    }
    emit(session, &raw, summary)
}

async fn from_files(session: &Session, args: FromFileArgs) -> Result<(), CliError> {
    for file in args.files {
        let value = object_file::with_name_from_path(object_file::load(&file)?, &file);
        let name = value
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| CliError::Message("the environment JSON has no name".to_string()))?
            .to_string();
        let outcome = object_file::save(
            session.api().await?,
            "environments",
            &object_path(&["environments", &name]),
            &value,
        )
        .await?;
        match outcome {
            object_file::SaveOutcome::Created(_) => println!("Created environment[{name}]"),
            object_file::SaveOutcome::Updated(_) => println!("Updated environment[{name}]"),
        }
    }
    Ok(())
}

async fn delete(session: &Session, name: &str) -> Result<(), CliError> {
    if !session.confirm(
        &format!("Do you really want to delete environment {name}?"),
        false,
    )? {
        return Err(CliError::Exit(crate::exit::ERROR, String::new()));
    }
    let path = object_path(&["environments", name]);
    session.api().await?.delete(&path).await?;
    println!("Deleted environment[{name}]");
    Ok(())
}
