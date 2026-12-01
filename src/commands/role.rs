//! `mwk role …`

use clap::{Args, Subcommand};

use crate::api::url::object_path;
use crate::commands::{emit, list_map, CliError, Session};
use crate::model::role::Role;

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
pub enum RoleCommand {
    /// List roles.
    List(ListArgs),
    /// Show a role.
    Show(ShowArgs),
}

pub async fn run(session: &Session, command: RoleCommand) -> Result<(), CliError> {
    match command {
        RoleCommand::List(args) => list_map(session, "roles", args.with_uri).await,
        RoleCommand::Show(args) => show(session, args).await,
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
        summary.push_str(&format!("  {entry}\n"));
    }
    emit(session, &raw, summary)
}
