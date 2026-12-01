//! `mwk client …`

use clap::{Args, Subcommand};

use crate::api::url::object_path;
use crate::commands::{emit, list_map, CliError, Session};
use crate::model::client::Client;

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

#[derive(Debug, Subcommand)]
pub enum ClientCommand {
    /// List clients.
    List(ListArgs),
    /// Show a client.
    Show(ShowArgs),
    /// Delete a client.
    Delete(DeleteArgs),
}

pub async fn run(session: &Session, command: ClientCommand) -> Result<(), CliError> {
    match command {
        ClientCommand::List(args) => list_map(session, "clients", args.with_uri).await,
        ClientCommand::Show(args) => show(session, args).await,
        ClientCommand::Delete(args) => delete(session, &args.name).await,
    }
}

async fn show(session: &Session, args: ShowArgs) -> Result<(), CliError> {
    let path = object_path(&["clients", &args.name]);
    let raw = session.api().await?.get_json(&path).await?;
    let client = Client::from_value(raw.clone());
    let summary = format!(
        "Client Name: {}\nAdmin:       {}\nValidator:   {}\n",
        client.name(),
        client.admin(),
        client.validator()
    );
    emit(session, &raw, summary)
}

async fn delete(session: &Session, name: &str) -> Result<(), CliError> {
    if !session.confirm(
        &format!("Do you really want to delete client {name}?"),
        false,
    )? {
        return Err(CliError::Exit(crate::exit::ERROR, String::new()));
    }
    let path = object_path(&["clients", name]);
    session.api().await?.delete(&path).await?;
    println!("Deleted client[{name}]");
    Ok(())
}
