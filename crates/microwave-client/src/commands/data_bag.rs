//! `mwk data bag …`

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use serde_json::{json, Value};

use crate::commands::edit;
use crate::commands::object_file;
use crate::commands::{emit, list_map, CliError, Session};
use crate::model::data_bag::DataBagItem;
use microwave_client_api::url::object_path;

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
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    pub bag: String,
}

#[derive(Debug, Args)]
pub struct EditArgs {
    pub bag: String,
    pub item: String,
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
            DataBagCommand::Create(args) => create(session, &args.bag).await,
            DataBagCommand::Edit(args) => edit::edit_data_bag(session, &args.bag, &args.item).await,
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
    let raw = session.api().await?.get_json(&path).await?;
    let item = DataBagItem::from_value(raw.clone());
    let summary = format!("{}\n", serde_json::to_string_pretty(&item.raw)?);
    emit(session, &raw, summary)
}

async fn create(session: &Session, bag: &str) -> Result<(), CliError> {
    session
        .api()
        .await?
        .post_json("data", &json!({ "name": bag }))
        .await?;
    println!("Created data_bag[{bag}]");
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
    for file in files {
        let mut value = object_file::load(&file)?;
        let id = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| {
                CliError::Message(format!(
                    "invalid data bag item file name: {}",
                    file.display()
                ))
            })?
            .to_string();
        if let Some(object) = value.as_object_mut() {
            if object.get("id").and_then(Value::as_str).is_none() {
                object.insert("id".to_string(), Value::String(id.clone()));
            }
        }
        let collection = object_path(&["data", &args.bag]);
        let object = object_path(&["data", &args.bag, &id]);
        let outcome = object_file::save(session.api().await?, &collection, &object, &value).await?;
        match outcome {
            object_file::SaveOutcome::Created(_) => {
                println!("Created data_bag_item[{id}]")
            }
            object_file::SaveOutcome::Updated(_) => {
                println!("Updated data_bag_item[{id}]")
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
