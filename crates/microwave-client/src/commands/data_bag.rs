//! `mwc data bag …`

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use crate::commands::object_file;
use crate::commands::{emit, list_map, print_value, CliError, Session};
use crate::editor::{self, EditOptions};
use microwave_client_api::url::object_path;
use microwave_client_api::ApiError;
use microwave_client_config::Config;
use microwave_client_data_bag::{
    decrypt_item, encrypt_item, item_state, EncryptVersion, ItemState, Secret,
};

#[derive(Clone, Default, Args)]
pub struct SecretArgs {
    /// The secret key used to encrypt or decrypt data bag values.
    #[arg(long = "secret")]
    pub secret: Option<String>,

    /// A file containing the secret key.
    #[arg(long = "secret-file")]
    pub secret_file: Option<PathBuf>,

    /// Encrypt data bag items using the configured secret.
    #[arg(long = "encrypt")]
    pub encrypt: bool,
}

pub(crate) enum SecretSource {
    None,
    CliLiteral(String),
    CliFile(PathBuf),
    ConfigLiteral(String),
    ConfigFile(PathBuf),
}

impl std::fmt::Debug for SecretArgs {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SecretArgs")
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .field("secret_file", &self.secret_file)
            .field("encrypt", &self.encrypt)
            .finish()
    }
}

impl std::fmt::Debug for SecretSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => formatter.write_str("SecretSource::None"),
            Self::CliLiteral(_) => formatter.write_str("SecretSource::CliLiteral(<redacted>)"),
            Self::CliFile(path) => formatter
                .debug_tuple("SecretSource::CliFile")
                .field(path)
                .finish(),
            Self::ConfigLiteral(_) => {
                formatter.write_str("SecretSource::ConfigLiteral(<redacted>)")
            }
            Self::ConfigFile(path) => formatter
                .debug_tuple("SecretSource::ConfigFile")
                .field(path)
                .finish(),
        }
    }
}

impl SecretSource {
    pub(crate) fn is_cli(&self) -> bool {
        matches!(self, Self::CliLiteral(_) | Self::CliFile(_))
    }

    pub(crate) fn is_some(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub(crate) fn load(&self) -> Result<Option<Secret>, CliError> {
        match self {
            Self::None => Ok(None),
            Self::CliLiteral(secret) | Self::ConfigLiteral(secret) => {
                Ok(Some(Secret::from_literal(secret)?))
            }
            Self::CliFile(path) | Self::ConfigFile(path) => Ok(Some(Secret::from_file(path)?)),
        }
    }
}

pub(crate) fn resolve_source(config: &Config, args: &SecretArgs) -> Result<SecretSource, CliError> {
    if args.secret.is_some() && args.secret_file.is_some() {
        return Err(CliError::Message(
            "Please specify only one of --secret, --secret-file".to_string(),
        ));
    }
    if let Some(secret) = &args.secret {
        return Ok(SecretSource::CliLiteral(secret.clone()));
    }
    if let Some(path) = &args.secret_file {
        return Ok(SecretSource::CliFile(path.clone()));
    }

    let knife_secret = config.knife.get("secret").and_then(Value::as_str);
    let knife_file = config.knife.get("secret_file").and_then(Value::as_str);
    if knife_secret.is_some() && knife_file.is_some() {
        return Err(CliError::Message(
            "Please specify only one of 'secret' or 'secret_file' in your config file".to_string(),
        ));
    }
    if let Some(secret) = knife_secret {
        return Ok(SecretSource::ConfigLiteral(secret.to_string()));
    }
    if let Some(path) = knife_file {
        return Ok(SecretSource::ConfigFile(PathBuf::from(path)));
    }

    let extra_secret = config.extra.get("secret").and_then(Value::as_str);
    let extra_file = config.extra.get("secret_file").and_then(Value::as_str);
    if extra_secret.is_some() && extra_file.is_some() {
        return Err(CliError::Message(
            "Please specify only one of 'secret' or 'secret_file' in your config file".to_string(),
        ));
    }
    if let Some(secret) = extra_secret {
        return Ok(SecretSource::ConfigLiteral(secret.to_string()));
    }
    if let Some(path) = extra_file {
        return Ok(SecretSource::ConfigFile(PathBuf::from(path)));
    }

    Ok(SecretSource::None)
}

pub(crate) fn encrypt_version(config: &Config) -> Result<EncryptVersion, CliError> {
    let Some(value) = config
        .extra
        .get("data_bag_encrypt_version")
        .or_else(|| config.knife.get("data_bag_encrypt_version"))
    else {
        return Ok(EncryptVersion::V3);
    };
    let version = match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
    .and_then(|number| EncryptVersion::try_from(number).ok())
    .ok_or_else(|| {
        CliError::Message(format!(
            "invalid data_bag_encrypt_version {value}; expected 1, 2 or 3"
        ))
    })?;
    Ok(version)
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Show corresponding URIs.
    #[arg(short = 'w', long = "with-uri")]
    pub with_uri: bool,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    pub bag: String,
    pub item: Option<String>,

    #[command(flatten)]
    pub secret: SecretArgs,
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    pub bag: String,
    pub item: Option<String>,

    #[command(flatten)]
    pub secret: SecretArgs,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    pub bag: String,
    pub item: String,

    #[command(flatten)]
    pub secret: SecretArgs,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    pub bag: String,
    pub item: Option<String>,
}

#[derive(Debug, Args)]
pub struct FromArgs {
    #[command(subcommand)]
    pub command: FromCommand,
}

#[derive(Debug, Subcommand)]
pub enum FromCommand {
    /// Create a data bag item from a JSON file or a folder of JSON files.
    File(FromFileArgs),
}

#[derive(Debug, Args)]
pub struct FromFileArgs {
    pub bag: String,
    pub path: PathBuf,

    #[command(flatten)]
    pub secret: SecretArgs,
}

#[derive(Debug, Subcommand)]
pub enum DataBagCommand {
    /// List data bags.
    List(ListArgs),
    /// Show a data bag item.
    Show(ShowArgs),
    /// Create a data bag.
    Create(CreateArgs),
    /// Edit a data bag item.
    Edit(EditArgs),
    /// Delete a data bag or a data bag item.
    #[command(visible_aliases = ["rm", "remove", "del"])]
    Delete(DeleteArgs),
    /// Create data bag items from JSON files.
    From(FromArgs),
}

#[derive(Debug, Args)]
pub struct BagArgs {
    #[command(subcommand)]
    pub command: DataBagCommand,
}

#[derive(Debug, Args)]
pub struct DataArgs {
    #[command(subcommand)]
    pub command: DataCommand,
}

#[derive(Debug, Subcommand)]
pub enum DataCommand {
    /// Work with data bags.
    Bag(BagArgs),
}

pub async fn run(session: &Session, command: DataCommand) -> Result<(), CliError> {
    match command {
        DataCommand::Bag(args) => match args.command {
            DataBagCommand::List(args) => list_map(session, "data", args.with_uri).await,
            DataBagCommand::Show(args) => show(session, args).await,
            DataBagCommand::Create(args) => create(session, &args).await,
            DataBagCommand::Edit(args) => edit_item(session, &args).await,
            DataBagCommand::Delete(args) => delete(session, &args.bag, args.item.as_deref()).await,
            DataBagCommand::From(args) => match args.command {
                FromCommand::File(args) => from_file(session, args).await,
            },
        },
    }
}

async fn show(session: &Session, args: ShowArgs) -> Result<(), CliError> {
    let Some(item) = &args.item else {
        let path = object_path(&["data", &args.bag]);
        return list_map(session, &path, false).await;
    };
    let path = object_path(&["data", &args.bag, item]);
    let source = resolve_source(&session.config, &args.secret)?;
    let raw = session.api().await?.get_json(&path).await?;
    let display = match raw.as_object().map(item_state) {
        Some(ItemState::Encrypted) => {
            if let Some(secret) = source.load()? {
                eprintln!("Encrypted data bag detected, decrypting with provided secret.");
                let object = raw.as_object().ok_or_else(|| {
                    CliError::Message("encrypted data bag item is not a JSON object".to_string())
                })?;
                Value::Object(decrypt_item(object, &secret)?)
            } else {
                eprintln!(
                    "Encrypted data bag detected, but no secret provided for decoding. Displaying encrypted data."
                );
                raw
            }
        }
        Some(ItemState::Mixed) => {
            eprintln!("Data bag item mixes encrypted and plaintext values; displaying raw data.");
            raw
        }
        _ => {
            if source.is_some() {
                eprintln!("Unencrypted data bag detected, ignoring any provided secret options.");
            }
            raw
        }
    };
    let summary = format!("{}\n", serde_json::to_string_pretty(&display)?);
    emit(session, &display, summary)
}

async fn ensure_bag(session: &Session, bag: &str) -> Result<(), CliError> {
    let bag_path = object_path(&["data", bag]);
    let api = session.api().await?;
    match api.get_json(&bag_path).await {
        Ok(_) => println!("Data bag {bag} already exists"),
        Err(ApiError::Server { status: 404, .. }) => {
            api.post_json("data", &json!({ "name": bag })).await?;
            println!("Created data_bag[{bag}]");
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

async fn create(session: &Session, args: &CreateArgs) -> Result<(), CliError> {
    let bag = &args.bag;
    let bag_path = object_path(&["data", bag]);
    let Some(item) = &args.item else {
        ensure_bag(session, bag).await?;
        return Ok(());
    };

    // Validate the secret/version before creating the bag or opening the
    // editor, so a bad flag or missing secret cannot leave a half-done run.
    let source = resolve_source(&session.config, &args.secret)?;
    let version = encrypt_version(&session.config)?;
    let encryption_requested = args.secret.encrypt || source.is_cli();
    let secret = if encryption_requested {
        Some(source.load()?.ok_or_else(|| {
            CliError::Message(
                "No secret or secret_file specified in config, unable to encrypt item.".to_string(),
            )
        })?)
    } else {
        None
    };

    ensure_bag(session, bag).await?;
    let api = session.api().await?;
    let outcome = editor::edit(
        &json!({ "id": item }),
        &EditOptions {
            editor: session.ui.editor.clone(),
            disable_editing: session.ui.disable_editing,
            abort_on_disable: false,
        },
    )?;
    let encrypted = secret.is_some();
    let value = match secret {
        Some(secret) => {
            let values = outcome.value.as_object().ok_or_else(|| {
                CliError::Message("data bag item must be a JSON object".to_string())
            })?;
            Value::Object(encrypt_item(values, &secret, version)?)
        }
        None => outcome.value,
    };
    if encrypted {
        eprintln!("Encrypting data bag using provided secret.");
    }

    api.post_json(&bag_path, &value).await?;
    println!("Created data_bag_item[{item}]");
    if session.ui.print_after {
        print_value(session, &value)?;
    }
    Ok(())
}

async fn edit_item(session: &Session, args: &EditArgs) -> Result<(), CliError> {
    let path = object_path(&["data", &args.bag, &args.item]);
    let source = resolve_source(&session.config, &args.secret)?;
    let version = encrypt_version(&session.config)?;
    let api = session.api().await?;
    let current = api.get_json(&path).await?;
    let raw = current
        .as_object()
        .ok_or_else(|| CliError::Message("data bag item must be a JSON object".to_string()))?;
    let state = item_state(raw);
    if state == ItemState::Mixed {
        return Err(CliError::Message(
            "the data bag item mixes encrypted and plaintext values".to_string(),
        ));
    }
    let encrypted = state == ItemState::Encrypted;
    let encryption_requested = args.secret.encrypt || source.is_cli();
    let secret = if encrypted || encryption_requested {
        let loaded = source.load()?;
        Some(loaded.ok_or_else(|| {
            CliError::Message(if encrypted {
                "You cannot edit an encrypted data bag without providing the secret.".to_string()
            } else {
                "No secret or secret_file specified in config, unable to encrypt item.".to_string()
            })
        })?)
    } else {
        None
    };

    let editable = if encrypted {
        let secret = secret
            .as_ref()
            .ok_or_else(|| CliError::Message("the data bag secret is unavailable".to_string()))?;
        Value::Object(decrypt_item(raw, secret)?)
    } else {
        current.clone()
    };
    let outcome = editor::edit(
        &editable,
        &EditOptions {
            editor: session.ui.editor.clone(),
            disable_editing: session.ui.disable_editing,
            abort_on_disable: false,
        },
    )?;
    let saved = match &secret {
        Some(secret) => {
            let values = outcome.value.as_object().ok_or_else(|| {
                CliError::Message("data bag item must be a JSON object".to_string())
            })?;
            Value::Object(encrypt_item(values, secret, version)?)
        }
        None => outcome.value.clone(),
    };

    if secret.is_some() {
        eprintln!("Encrypting data bag using provided secret.");
    } else {
        eprintln!("Saving data bag unencrypted. To encrypt it, provide an appropriate secret.");
    }
    api.put_json(&path, &saved).await?;
    println!("Saved data_bag_item[{}]", args.item);
    if session.ui.print_after {
        print_value(session, &outcome.value)?;
    }
    Ok(())
}

async fn delete(session: &Session, bag: &str, item: Option<&str>) -> Result<(), CliError> {
    let target = match item {
        Some(item) => format!("data bag item {bag}/{item}"),
        None => format!("data bag {bag}"),
    };
    if !session.confirm(&format!("Do you really want to delete {target}?"), false)? {
        return Err(CliError::Exit(crate::exit::ERROR, String::new()));
    }
    let segments: Vec<&str> = match item {
        Some(item) => vec!["data", bag, item],
        None => vec!["data", bag],
    };
    session.api().await?.delete(&object_path(&segments)).await?;
    println!("Deleted {target}");
    Ok(())
}

async fn from_file(session: &Session, args: FromFileArgs) -> Result<(), CliError> {
    let files = collect_files(&args.path)?;
    let source = resolve_source(&session.config, &args.secret)?;
    let encryption_requested = args.secret.encrypt || source.is_cli();
    let version = encrypt_version(&session.config)?;
    let api = session.api().await?;
    let mut loaded_secret: Option<Secret> = None;

    for file in files {
        let mut value = object_file::load(&file)?;
        let fallback_id = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| {
                CliError::Message(format!(
                    "invalid data bag item file name: {}",
                    file.display()
                ))
            })?
            .to_string();
        {
            let Some(object) = value.as_object_mut() else {
                return Err(CliError::Message(format!(
                    "data bag item {} must be a JSON object",
                    file.display()
                )));
            };
            if object.get("id").and_then(Value::as_str).is_none() {
                object.insert("id".to_string(), Value::String(fallback_id.clone()));
            }
        }
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(&fallback_id)
            .to_string();
        let object = value.as_object().expect("validated as an object above");
        let file_state = item_state(object);
        if file_state == ItemState::Mixed {
            return Err(CliError::Message(format!(
                "data bag item {} mixes encrypted and plaintext values",
                file.display()
            )));
        }

        let collection = object_path(&["data", &args.bag]);
        let item_path = object_path(&["data", &args.bag, &id]);
        let existing = object_file::get_existing(api, &item_path).await?;
        let existing_state = existing
            .as_ref()
            .and_then(Value::as_object)
            .map_or(ItemState::Plain, item_state);
        if existing_state == ItemState::Mixed {
            return Err(CliError::Message(format!(
                "the existing data bag item {id} mixes encrypted and plaintext values"
            )));
        }
        let existing_encrypted = existing_state == ItemState::Encrypted;
        let needs_encryption = (existing_encrypted && file_state != ItemState::Encrypted)
            || (file_state == ItemState::Plain && encryption_requested);
        let saved = if needs_encryption {
            if loaded_secret.is_none() {
                loaded_secret = Some(source.load()?.ok_or_else(|| {
                    CliError::Message(
                        "No secret or secret_file specified in config, unable to encrypt item."
                            .to_string(),
                    )
                })?);
            }
            let secret = loaded_secret.as_ref().ok_or_else(|| {
                CliError::Message("the data bag secret is unavailable".to_string())
            })?;
            let encrypted = Value::Object(encrypt_item(object, secret, version)?);
            eprintln!("Encrypting data bag item {id} using provided secret.");
            encrypted
        } else {
            value.clone()
        };

        let outcome =
            object_file::save_existing(api, &collection, &item_path, &saved, existing.is_some())
                .await?;
        match outcome {
            object_file::SaveOutcome::Created(_) => {
                println!("Created data_bag_item[{id}]");
            }
            object_file::SaveOutcome::Updated(_) => {
                println!("Updated data_bag_item[{id}]");
            }
        }
    }
    Ok(())
}

fn collect_files(path: &Path) -> Result<Vec<PathBuf>, CliError> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(path)
        .map_err(|error| CliError::Message(format!("could not read {}: {error}", path.display())))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension == "json" || extension == "js")
        })
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(CliError::Message(format!(
            "no JSON files found in {}",
            path.display()
        )));
    }
    Ok(files)
}
#[cfg(test)]
mod tests {
    use super::*;
    use microwave_client_data_bag::EncryptVersion;

    fn config() -> Config {
        Config::default()
    }

    #[test]
    fn cli_secret_and_secret_file_conflict() {
        let args = SecretArgs {
            secret: Some("x".into()),
            secret_file: Some("y".into()),
            encrypt: false,
        };
        assert!(resolve_source(&config(), &args)
            .unwrap_err()
            .to_string()
            .contains("only one"));
    }

    #[test]
    fn config_secret_and_secret_file_conflict() {
        let mut config = config();
        config.knife.insert("secret".into(), serde_json::json!("x"));
        config
            .knife
            .insert("secret_file".into(), serde_json::json!("y"));
        let args = SecretArgs::default();
        assert!(resolve_source(&config, &args)
            .unwrap_err()
            .to_string()
            .contains("only one"));
    }

    #[test]
    fn cli_wins_over_config() {
        let mut config = config();
        config
            .knife
            .insert("secret".into(), serde_json::json!("config"));
        let args = SecretArgs {
            secret: Some("cli".into()),
            secret_file: None,
            encrypt: false,
        };
        assert!(resolve_source(&config, &args).unwrap().is_cli());
    }

    #[test]
    fn debug_output_redacts_secrets() {
        let args = SecretArgs {
            secret: Some("topsecret".into()),
            secret_file: None,
            encrypt: false,
        };
        assert!(!format!("{args:?}").contains("topsecret"), "{args:?}");
        let source = resolve_source(&config(), &args).unwrap();
        assert!(!format!("{source:?}").contains("topsecret"), "{source:?}");
    }

    #[test]
    fn explicit_empty_literal_and_empty_file_fail() {
        assert!(Secret::from_literal("").is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty");
        std::fs::write(&path, b" \n\x00").unwrap();
        assert!(Secret::from_file(&path).is_err());
    }

    #[test]
    fn encrypt_version_defaults_to_three_and_rejects_other_values() {
        assert_eq!(encrypt_version(&config()).unwrap(), EncryptVersion::V3);
        let mut config = config();
        config
            .knife
            .insert("data_bag_encrypt_version".into(), serde_json::json!(2));
        assert_eq!(encrypt_version(&config).unwrap(), EncryptVersion::V2);
        config
            .knife
            .insert("data_bag_encrypt_version".into(), serde_json::json!(4));
        assert!(encrypt_version(&config).is_err());
    }
}
