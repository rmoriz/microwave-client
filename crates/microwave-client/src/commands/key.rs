//! `mwc client key …` and `mwc user key …`
//!
//! Client keys live in the organization (`/organizations/ORG/clients/NAME/keys`)
//! and use [`Session::api`]; user keys live on the server root
//! (`/users/NAME/keys`) and use [`Session::root_api`]. Both share the protocol,
//! so the command set is generic over [`Actor`].

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use crate::commands::{print_value, valid_knife_name, CliError, Session};
use crate::editor::{self, EditOptions};
use crate::exit;
use microwave_client_admin::Actor;
use microwave_client_api::{redact_secrets, ApiClient};

#[derive(Debug, Args)]
pub struct ListArgs {
    /// The client or user name.
    pub name: String,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    /// The client or user name.
    pub name: String,
    #[arg(id = "key_name", value_name = "KEY")]
    pub key: String,
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// The client or user name.
    pub name: String,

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
    /// The client or user name.
    pub name: String,
    #[arg(id = "key_name", value_name = "KEY")]
    pub key: String,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    /// The client or user name.
    pub name: String,
    #[arg(id = "key_name", value_name = "KEY")]
    pub key: String,
}

#[derive(Debug, Subcommand)]
pub enum KeyCommand {
    /// List keys.
    List(ListArgs),
    /// Show a key.
    Show(ShowArgs),
    /// Create a key.
    Create(CreateArgs),
    /// Delete a key.
    #[command(visible_aliases = ["rm", "remove", "del"])]
    Delete(DeleteArgs),
    /// Edit a key's expiration date.
    Edit(EditArgs),
}

#[derive(Debug, Args)]
pub struct KeyArgs {
    #[command(subcommand)]
    pub command: KeyCommand,
}

pub async fn run(session: &Session, actor: Actor, args: KeyArgs) -> Result<(), CliError> {
    match args.command {
        KeyCommand::List(args) => list(session, actor, &args.name).await,
        KeyCommand::Show(args) => show(session, actor, &args.name, &args.key).await,
        KeyCommand::Create(args) => create(session, actor, args).await,
        KeyCommand::Delete(args) => delete(session, actor, &args.name, &args.key).await,
        KeyCommand::Edit(args) => edit(session, actor, &args.name, &args.key).await,
    }
}

/// The organization client for clients and the root client for users.
async fn api(session: &Session, actor: Actor) -> Result<&ApiClient, CliError> {
    match actor {
        Actor::Client => session.api().await,
        Actor::User => session.root_api().await,
    }
}

/// Reject `.`/`..` and names outside the Knife rule for global users.
///
/// Client keys keep their historical, unvalidated behaviour.
fn validate_name(actor: Actor, name: &str) -> Result<&str, CliError> {
    match actor {
        Actor::Client => Ok(name),
        Actor::User => valid_knife_name(actor.as_str(), name),
    }
}

async fn list(session: &Session, actor: Actor, name: &str) -> Result<(), CliError> {
    let name = validate_name(actor, name)?;
    let raw = api(session, actor)
        .await?
        .get_json(&actor.keys_path(name))
        .await?;
    let mut lines = String::new();
    if let Some(keys) = raw.as_array() {
        for key in keys {
            let name = key.get("name").and_then(Value::as_str).unwrap_or("");
            let uri = key.get("uri").and_then(Value::as_str).unwrap_or("");
            let _ = writeln!(lines, "{name}: {uri}");
        }
    }
    match session.ui.format {
        crate::cli::OutputFormat::Summary => print!("{lines}"),
        format => print!("{}", crate::render::output(format, &raw)?),
    }
    Ok(())
}

async fn show(session: &Session, actor: Actor, name: &str, key: &str) -> Result<(), CliError> {
    let name = validate_name(actor, name)?;
    let raw = api(session, actor)
        .await?
        .get_json(&actor.key_path(name, key))
        .await?;
    let summary = format!("{}\n", serde_json::to_string_pretty(&raw)?);
    crate::commands::emit(session, &raw, summary)
}

async fn create(session: &Session, actor: Actor, args: CreateArgs) -> Result<(), CliError> {
    let name = validate_name(actor, &args.name)?;
    let public_key = match &args.public_key {
        Some(path) => Some(std::fs::read_to_string(path).map_err(|error| {
            CliError::Message(format!("could not read {}: {error}", path.display()))
        })?),
        None => None,
    };

    let key_name = match (&args.key_name, &public_key) {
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
        "name": key_name,
        "expiration_date": args.expiration_date,
    });
    match public_key {
        Some(public_key) => body["public_key"] = Value::String(public_key),
        None => body["create_key"] = Value::Bool(true),
    }

    if let Some(path) = &args.file {
        check_writable(path)?;
    }

    let created = api(session, actor)
        .await?
        .post_json(&actor.keys_path(name), &body)
        .await?;
    println!("Created key: {key_name}");
    if let Some(private_key) = private_key(&created) {
        match &args.file {
            Some(path) => write_private_key(path, private_key)?,
            None => println!("{private_key}"),
        }
    }
    Ok(())
}

async fn delete(session: &Session, actor: Actor, name: &str, key: &str) -> Result<(), CliError> {
    let name = validate_name(actor, name)?;
    if !session.confirm(
        &format!(
            "Do you really want to delete key {key} for {} {name}?",
            actor.as_str()
        ),
        false,
    )? {
        return Err(CliError::Exit(exit::ERROR, String::new()));
    }
    api(session, actor)
        .await?
        .delete(&actor.key_path(name, key))
        .await?;
    println!("Deleted key: {key}");
    Ok(())
}

async fn edit(session: &Session, actor: Actor, name: &str, key: &str) -> Result<(), CliError> {
    let name = validate_name(actor, name)?;
    let path = actor.key_path(name, key);
    let api = api(session, actor).await?;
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
        let mut shown = outcome.value.clone();
        redact_secrets(&mut shown);
        print_value(session, &shown)?;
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
