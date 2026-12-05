//! `mwc cookbook …`

use std::fmt::Write as _;
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::{json, Map, Value};

use crate::commands::{CliError, Session};
use crate::render;
use microwave_client_cookbook::download::{self, DownloadOptions};
use microwave_client_cookbook::upload::{self, UploadOptions};

#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per cookbook upload flag; clap needs a field per flag"
)]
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

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Show corresponding URIs.
    #[arg(short = 'w', long = "with-uri")]
    pub with_uri: bool,

    /// Show all versions.
    #[arg(short = 'a', long = "all")]
    pub all: bool,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    pub name: String,
    #[arg(id = "cookbook_version", value_name = "VERSION")]
    pub version: Option<String>,
}

#[derive(Debug, Args)]
pub struct DeleteArgs {
    pub name: String,
    #[arg(id = "cookbook_version", value_name = "VERSION")]
    pub version: Option<String>,

    /// Delete all versions.
    #[arg(short = 'a', long = "all")]
    pub all: bool,

    /// Purge shared files (accepted for compatibility).
    #[arg(short = 'p', long = "purge")]
    pub purge: bool,
}

#[derive(Debug, Args)]
pub struct DownloadArgs {
    pub name: String,
    #[arg(id = "cookbook_version", value_name = "VERSION")]
    pub version: Option<String>,

    /// Download the latest version.
    #[arg(short = 'N', long = "latest")]
    pub latest: bool,

    /// Directory to download into.
    #[arg(short = 'D', long = "download-directory", default_value = ".")]
    pub download_directory: PathBuf,

    /// Overwrite an existing directory.
    #[arg(long = "force")]
    pub force: bool,
}

#[derive(Debug, Subcommand)]
pub enum CookbookCommand {
    /// List cookbooks.
    List(ListArgs),
    /// Show a cookbook.
    Show(ShowArgs),
    /// Upload cookbooks.
    Upload(UploadArgs),
    /// Download a cookbook.
    Download(DownloadArgs),
    /// Delete a cookbook version.
    #[command(visible_aliases = ["rm", "remove", "del"])]
    Delete(DeleteArgs),
}

pub async fn run(session: &Session, command: CookbookCommand) -> Result<(), CliError> {
    match command {
        CookbookCommand::List(args) => list(session, args).await,
        CookbookCommand::Show(args) => show(session, args).await,
        CookbookCommand::Upload(args) => upload(session, args).await,
        CookbookCommand::Download(args) => download(session, args).await,
        CookbookCommand::Delete(args) => delete(session, args).await,
    }
}

async fn list(session: &Session, args: ListArgs) -> Result<(), CliError> {
    let versions = if args.all { "all" } else { "1" };
    let path = match &session.ui.environment {
        Some(environment) => {
            format!("environments/{environment}/cookbooks?num_versions={versions}")
        }
        None => format!("cookbooks?num_versions={versions}"),
    };
    let raw = session.api().await?.get_json(&path).await?;
    let (value, summary) = cookbook_listing(&raw, args.with_uri);
    match session.ui.format {
        crate::cli::OutputFormat::Summary => print!("{summary}"),
        format => print!("{}", render::output(format, &value)?),
    }
    Ok(())
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "with_uri selects the knife listing shape; a two-variant enum would only rename it"
)]
fn cookbook_listing(raw: &Value, with_uri: bool) -> (Value, String) {
    let entries = raw.as_object().cloned().unwrap_or_default();
    let mut value = Map::new();
    let mut summary = String::new();
    for (name, entry) in entries {
        let versions = entry
            .get("versions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if with_uri {
            let mut by_version = Map::new();
            for version in &versions {
                let version_name = version.get("version").and_then(Value::as_str).unwrap_or("");
                let url = version.get("url").and_then(Value::as_str).unwrap_or("");
                by_version.insert(version_name.to_string(), json!(url));
                let _ = writeln!(summary, "{name}: {version_name} {url}");
            }
            value.insert(name, Value::Object(by_version));
        } else {
            let names: Vec<Value> = versions
                .iter()
                .map(|version| version.get("version").cloned().unwrap_or(Value::Null))
                .collect();
            let text = names
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ");
            let _ = writeln!(summary, "{name}: {text}");
            value.insert(name, Value::Array(names));
        }
    }
    (Value::Object(value), summary)
}

async fn show(session: &Session, args: ShowArgs) -> Result<(), CliError> {
    match &args.version {
        None => {
            let raw = session
                .api()
                .await?
                .get_json(&format!("cookbooks/{}", args.name))
                .await?;
            let (value, summary) = cookbook_listing(&raw, false);
            match session.ui.format {
                crate::cli::OutputFormat::Summary => print!("{summary}"),
                format => print!("{}", render::output(format, &value)?),
            }
            Ok(())
        }
        Some(version) => {
            let raw = session
                .api()
                .await?
                .get_json(&format!("cookbooks/{}/{}", args.name, version))
                .await?;
            crate::commands::emit(
                session,
                &raw,
                format!("{}\n", serde_json::to_string_pretty(&raw)?),
            )
        }
    }
}

async fn download(session: &Session, args: DownloadArgs) -> Result<(), CliError> {
    if let Some(version) = &args.version {
        if version.contains('/') || version.contains('\\') || version.starts_with('.') {
            return Err(CliError::Message(format!(
                "{version:?} is not a version; -d is --disable-editing here, use -D for --download-directory"
            )));
        }
    }
    let directory = download::run(
        session.api().await?,
        &args.name,
        args.version,
        &DownloadOptions {
            download_directory: args.download_directory,
            latest: args.latest,
            force: args.force,
        },
    )
    .await?;
    println!("Cookbook downloaded to {}", directory.display());
    Ok(())
}

async fn delete(session: &Session, args: DeleteArgs) -> Result<(), CliError> {
    if args.purge {
        eprintln!("WARN: --purge is accepted for compatibility and has no effect");
    }
    let versions = if let Some(version) = &args.version {
        vec![version.clone()]
    } else {
        let raw = session
            .api()
            .await?
            .get_json(&format!("cookbooks/{}", args.name))
            .await?;
        download::versions_of(&raw, &args.name)
    };
    if versions.is_empty() {
        return Err(CliError::Message(format!(
            "no versions of cookbook {} found",
            args.name
        )));
    }
    if !args.all && args.version.is_none() && versions.len() > 1 {
        return Err(CliError::Message(format!(
            "cookbook {} has several versions ({}); pass a version or --all",
            args.name,
            versions.join(", ")
        )));
    }

    let versions = if args.all {
        versions
    } else {
        vec![versions[0].clone()]
    };
    for version in versions {
        if !session.confirm(
            &format!(
                "Do you really want to delete cookbook {} version {version}?",
                args.name
            ),
            false,
        )? {
            return Err(CliError::Exit(crate::exit::ERROR, String::new()));
        }
        session
            .api()
            .await?
            .delete(&format!("cookbooks/{}/{}", args.name, version))
            .await?;
        println!("Deleted cookbook[{}, version {version}]", args.name);
    }
    Ok(())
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
