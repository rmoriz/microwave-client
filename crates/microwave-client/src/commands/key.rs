//! `mwc client key …`

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use crate::commands::{print_value, CliError, Session};
use crate::editor::{self, EditOptions};
use crate::exit;
use microwave_client_api::url::object_path;

#[derive(Debug, Args)]
pub struct ListArgs {
    pub client: String,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    pub client: String,
    #[arg(id = "key_name", value_name = "KEY")]
    pub key: String,
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    pub client: String,

    /// The key name. Required unless --public-key is given.
    #[arg(long = "key-name")]
    pub key_name: Option<String>,

    /// Public key file to use.
    #[arg(short = 'p', long = "public-key")]
    pub public_key: Option<PathBuf>,

    /// Write a generated private key to this file.
    #[arg(short = 'f', long = "file")]
    pub file: Option<PathBuf>,

    /// Expiration date, ISO-8601 or "infinity".
    #[arg(long = "expiration-date", default_value = "infinity")]
    pub expiration_date: String,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    pub client: String,
    #[arg(id = "key_name", value_name = "KEY")]
    pub key: String,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    pub client: String,
    #[arg(id = "key_name", value_name = "KEY")]
    pub key: String,
}

#[derive(Debug, Subcommand)]
pub enum KeyCommand {
    /// List a client's keys.
    List(ListArgs),
    /// Show a client key.
    Show(ShowArgs),
    /// Create a client key.
    Create(CreateArgs),
    /// Delete a client key.
    Delete(DeleteArgs),
    /// Edit a client key's expiration date.
    Edit(EditArgs),
}

#[derive(Debug, Args)]
pub struct KeyArgs {
    #[command(subcommand)]
    pub command: KeyCommand,
}

pub async fn run(session: &Session, args: KeyArgs) -> Result<(), CliError> {
    match args.command {
        KeyCommand::List(args) => list(session, &args.client).await,
        KeyCommand::Show(args) => show(session, &args.client, &args.key).await,
        KeyCommand::Create(args) => create(session, args).await,
        KeyCommand::Delete(args) => delete(session, &args.client, &args.key).await,
        KeyCommand::Edit(args) => edit(session, &args.client, &args.key).await,
    }
}

fn keys_path(client: &str) -> String {
    object_path(&["clients", client, "keys"])
}

fn key_path(client: &str, key: &str) -> String {
    object_path(&["clients", client, "keys", key])
}

async fn list(session: &Session, client: &str) -> Result<(), CliError> {
    let raw = session.api().await?.get_json(&keys_path(client)).await?;
    let mut lines = String::new();
    if let Some(keys) = raw.as_array() {
        for key in keys {
            let name = key.get("name").and_then(Value::as_str).unwrap_or("");
            let uri = key.get("uri").and_then(Value::as_str).unwrap_or("");
            lines.push_str(&format!("{name}: {uri}\n"));
        }
    }
    match session.ui.format {
        crate::cli::OutputFormat::Summary => print!("{lines}"),
        format => print!("{}", crate::render::output(format, &raw)?),
    }
    Ok(())
}

async fn show(session: &Session, client: &str, key: &str) -> Result<(), CliError> {
    let raw = session
        .api()
        .await?
        .get_json(&key_path(client, key))
        .await?;
    let summary = format!("{}\n", serde_json::to_string_pretty(&raw)?);
    crate::commands::emit(session, &raw, summary)
}

async fn create(session: &Session, args: CreateArgs) -> Result<(), CliError> {
    let public_key = match &args.public_key {
        Some(path) => Some(std::fs::read_to_string(path).map_err(|error| {
            CliError::Message(format!("could not read {}: {error}", path.display()))
        })?),
        None => None,
    };

    let name = match (&args.key_name, &public_key) {
        (Some(name), _) => name.clone(),
        (None, Some(public_key)) => microwave_client_auth::fingerprint_public_pem(public_key)
            .map_err(|error| CliError::Message(error.to_string()))?,
        (None, None) => {
            return Err(CliError::Message(
                "Either --key-name or --public-key is required".to_string(),
            ))
        }
    };

    let mut body = json!({
        "name": name,
        "expiration_date": args.expiration_date,
    });
    match public_key {
        Some(public_key) => body["public_key"] = Value::String(public_key),
        None => body["create_key"] = Value::Bool(true),
    }

    if let Some(path) = &args.file {
        check_writable(path)?;
    }

    let created = session
        .api()
        .await?
        .post_json(&keys_path(&args.client), &body)
        .await?;
    println!("Created key: {name}");
    if let Some(private_key) = private_key(&created) {
        match &args.file {
            Some(path) => write_private_key(path, private_key)?,
            None => println!("{private_key}"),
        }
    }
    Ok(())
}

async fn delete(session: &Session, client: &str, key: &str) -> Result<(), CliError> {
    if !session.confirm(
        &format!("Do you really want to delete key {key} for client {client}?"),
        false,
    )? {
        return Err(CliError::Exit(exit::ERROR, String::new()));
    }
    session.api().await?.delete(&key_path(client, key)).await?;
    println!("Deleted key: {key}");
    Ok(())
}

async fn edit(session: &Session, client: &str, key: &str) -> Result<(), CliError> {
    let path = key_path(client, key);
    let api = session.api().await?;
    let current = api.get_json(&path).await?;
    let editable = json!({
        "name": current.get("name").cloned().unwrap_or(Value::Null),
        "expiration_date": current.get("expiration_date").cloned().unwrap_or(Value::Null),
        "public_key": current.get("public_key").cloned().unwrap_or(Value::Null),
    });
    let outcome = editor::edit(
        &editable,
        &EditOptions {
            editor: session.ui.editor.clone(),
            disable_editing: session.ui.disable_editing,
            abort_on_disable: false,
        },
    )?;
    api.put_json(&path, &outcome.value).await?;
    println!("Updated key: {key}");
    if session.ui.print_after {
        print_value(session, &outcome.value)?;
    }
    Ok(())
}

pub(crate) fn private_key(value: &Value) -> Option<&str> {
    value
        .get("private_key")
        .and_then(Value::as_str)
        .or_else(|| {
            value
                .get("chef_key")
                .and_then(|key| key.get("private_key"))
                .and_then(Value::as_str)
        })
}

pub(crate) fn check_writable(path: &Path) -> Result<(), CliError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    if let Some(parent) = parent {
        if !parent.is_dir() {
            return Err(CliError::Message(format!(
                "cannot write {}: {} is not a directory",
                path.display(),
                parent.display()
            )));
        }
        let probe = parent.join(format!(".mwc-probe-{}", std::process::id()));
        std::fs::write(&probe, b"").map_err(|error| {
            CliError::Message(format!("cannot write {}: {error}", path.display()))
        })?;
        let _ = std::fs::remove_file(&probe);
    }
    Ok(())
}

pub fn write_private_key(path: &Path, contents: &str) -> Result<(), CliError> {
    std::fs::write(path, contents).map_err(|error| {
        CliError::Message(format!("could not write {}: {error}", path.display()))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(
            |error| CliError::Message(format!("could not chmod {}: {error}", path.display())),
        )?;
    }
    Ok(())
}
