//! `mwk environment …`

use clap::{Args, Subcommand};

use crate::api::url::object_path;
use crate::commands::{emit, list_map, CliError, Session};
use crate::model::environment::Environment;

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

#[derive(Debug, Subcommand)]
pub enum EnvironmentCommand {
    /// List environments.
    List(ListArgs),
    /// Show an environment.
    Show(ShowArgs),
}

pub async fn run(session: &Session, command: EnvironmentCommand) -> Result<(), CliError> {
    match command {
        EnvironmentCommand::List(args) => list_map(session, "environments", args.with_uri).await,
        EnvironmentCommand::Show(args) => show(session, args).await,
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
        summary.push_str(&format!("  {name}: {constraint}\n"));
    }
    emit(session, &raw, summary)
}
