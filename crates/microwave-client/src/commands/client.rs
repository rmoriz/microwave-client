//! `mwc client …`

use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use crate::commands::key::{self, KeyArgs};
use crate::commands::{emit, list_map, CliError, Session};
use crate::editor::{self, EditOptions};
use crate::model::client::Client;
use microwave_client_admin::Actor;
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

    /// Write the generated private key to this file.
    #[arg(short = 'f', long = "file")]
    pub file: Option<PathBuf>,

    /// Set the client's initial public key from a file.
    #[arg(short = 'p', long = "public-key")]
    pub public_key: Option<PathBuf>,

    /// Do not let the server generate a key pair.
    #[arg(long = "prevent-keygen")]
    pub prevent_keygen: bool,

    /// Create the client as a validator.
    #[arg(long = "validator")]
    pub validator: bool,
}

#[derive(Debug, Subcommand)]
pub enum ClientCommand {
    /// List clients.
    List(ListArgs),
    /// Show a client.
    Show(ShowArgs),
    /// Create a client.
    Create(CreateArgs),
    /// Edit a client.
    Edit(EditArgs),
    /// Delete a client.
    #[command(visible_aliases = ["rm", "remove", "del"])]
    Delete(DeleteArgs),
    /// Manage client keys.
    Key(KeyArgs),
}

pub async fn run(session: &Session, command: ClientCommand) -> Result<(), CliError> {
    match command {
        ClientCommand::List(args) => list_map(session, "clients", args.with_uri).await,
        ClientCommand::Show(args) => show(session, args).await,
        ClientCommand::Create(args) => create(session, args).await,
        ClientCommand::Edit(args) => {
            crate::commands::edit::edit_existing(
                session,
                &["clients", &args.name],
                "client",
                &args.name,
                false,
            )
            .await
        }
        ClientCommand::Delete(args) => delete(session, &args.name).await,
        ClientCommand::Key(args) => key::run(session, Actor::Client, args).await,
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

async fn create(session: &Session, args: CreateArgs) -> Result<(), CliError> {
    if args.public_key.is_some() && args.prevent_keygen {
        return Err(CliError::Message(
            "You cannot pass --public-key and --prevent-keygen".to_string(),
        ));
    }
    if let Some(path) = &args.file {
        key::check_writable(path)?;
    }

    let mut base = json!({ "name": args.name });
    if args.validator {
        base["validator"] = Value::Bool(true);
    }
    match (&args.public_key, args.prevent_keygen) {
        (Some(path), _) => {
            let contents = std::fs::read_to_string(path).map_err(|error| {
                CliError::Message(format!("could not read {}: {error}", path.display()))
            })?;
            base["public_key"] = Value::String(contents);
        }
        (None, false) => base["create_key"] = Value::Bool(true),
        (None, true) => {}
    }

    let outcome = editor::edit(
        &base,
        &EditOptions {
            editor: session.ui.editor.clone(),
            disable_editing: session.ui.disable_editing,
            abort_on_disable: false,
        },
    )?;
    let created = session
        .api()
        .await?
        .post_json("clients", &outcome.value)
        .await?;
    println!("Created client[{}]", args.name);

    if let Some(private_key) = key::private_key(&created) {
        match &args.file {
            Some(path) => key::write_private_key(path, private_key)?,
            None => println!("{private_key}"),
        }
    }
    Ok(())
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
