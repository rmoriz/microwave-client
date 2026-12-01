//! `mwk data bag …`

use clap::{Args, Subcommand};

use crate::api::url::object_path;
use crate::commands::{emit, list_map, CliError, Session};
use crate::model::data_bag::DataBagItem;

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Show corresponding URIs.
    #[arg(short = 'w', long = "with-uri")]
    pub with_uri: bool,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    pub bag: String,
    pub item: String,
}

#[derive(Debug, Subcommand)]
pub enum DataBagCommand {
    /// List data bags.
    List(ListArgs),
    /// Show a data bag item.
    Show(ShowArgs),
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
        },
    }
}

async fn show(session: &Session, args: ShowArgs) -> Result<(), CliError> {
    let path = object_path(&["data", &args.bag, &args.item]);
    let raw = session.api().await?.get_json(&path).await?;
    let item = DataBagItem::from_value(raw.clone());
    let summary = format!("{}\n", serde_json::to_string_pretty(&item.raw)?);
    emit(session, &raw, summary)
}
