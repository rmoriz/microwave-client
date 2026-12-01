//! `mwk cookbook …`

use std::path::PathBuf;

use clap::{Args, Subcommand};

use crate::commands::{CliError, Session};
use crate::cookbook::upload::{self, UploadOptions};

#[derive(Debug, Args)]
pub struct UploadArgs {
    /// Cookbook names to upload.
    pub names: Vec<String>,

    /// A delimited path to search for cookbooks.
    #[arg(short = 'o', long = "cookbook-path")]
    pub cookbook_path: Option<String>,

    /// Upload all cookbooks.
    #[arg(short = 'a', long = "all")]
    pub all: bool,

    /// Freeze this version of the cookbook.
    #[arg(long = "freeze")]
    pub freeze: bool,

    /// Update frozen cookbooks.
    #[arg(long = "force")]
    pub force: bool,

    /// Also upload cookbook dependencies.
    #[arg(long = "include-dependencies")]
    pub include_dependencies: bool,

    /// Skip the dependency check.
    #[arg(long = "no-check-dependencies")]
    pub no_check_dependencies: bool,

    /// Verify dependencies (the default; accepted for compatibility).
    #[arg(long = "check-dependencies", hide = true)]
    pub check_dependencies: bool,

    /// How many files to upload concurrently.
    #[arg(long = "concurrency", default_value_t = 10)]
    pub concurrency: usize,
}

#[derive(Debug, Subcommand)]
pub enum CookbookCommand {
    /// Upload cookbooks.
    Upload(UploadArgs),
}

pub async fn run(session: &Session, command: CookbookCommand) -> Result<(), CliError> {
    match command {
        CookbookCommand::Upload(args) => upload(session, args).await,
    }
}

async fn upload(session: &Session, args: UploadArgs) -> Result<(), CliError> {
    if args.names.is_empty() && !args.all {
        return Err(CliError::Message(
            "You must specify a cookbook to upload or use --all".to_string(),
        ));
    }

    let cookbook_paths = match &args.cookbook_path {
        Some(path) => path
            .split(':')
            .filter(|part| !part.is_empty())
            .map(PathBuf::from)
            .collect(),
        None if !session.config.cookbook_path.is_empty() => session.config.cookbook_path.clone(),
        None => vec![PathBuf::from("cookbooks")],
    };

    let options = UploadOptions {
        cookbook_paths,
        names: args.names,
        all: args.all,
        freeze: args.freeze,
        force: args.force,
        include_dependencies: args.include_dependencies,
        check_dependencies: !args.no_check_dependencies,
        environment: session.ui.environment.clone(),
        concurrency: args.concurrency,
    };
    upload::run(session.api().await?, &options).await?;
    Ok(())
}
