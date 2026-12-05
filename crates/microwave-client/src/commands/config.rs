//! `mwc config …`

use std::fmt::Write as _;

use clap::{Args, Subcommand};
use serde_json::{Map, Value};

use crate::commands::{CliError, Session};
use crate::render;
use microwave_client_config::credentials;
use microwave_client_config::SslVerifyMode;

#[derive(Debug, Args)]
pub struct ShowArgs {
    /// Config keys or dotted paths to show.
    pub options: Vec<String>,

    /// Include options that are not set.
    #[arg(short = 'a', long = "all")]
    pub all: bool,

    /// Print each value with no formatting.
    #[arg(short = 'r', long = "raw")]
    pub raw: bool,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// Ignore the current config.rb/knife.rb.
    #[arg(short = 'i', long = "ignore-knife-rb")]
    pub ignore_knife_rb: bool,
}

#[derive(Debug, Args)]
pub struct UseArgs {
    pub profile: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Display the effective configuration.
    Show(ShowArgs),
    /// Display a configuration value (deprecated alias of show).
    Get(ShowArgs),
    /// List credentials profiles.
    List(ListArgs),
    /// Select the default credentials profile.
    Use(UseArgs),
    /// Deprecated alias of use.
    #[command(name = "use-profile")]
    UseProfile(UseArgs),
    /// Deprecated alias of list.
    #[command(name = "list-profiles")]
    ListProfiles(ListArgs),
    /// Deprecated alias of get.
    #[command(name = "get-profile")]
    GetProfile(ShowArgs),
}

#[expect(
    clippy::unused_async,
    reason = "every command handler shares the same async dispatch signature"
)]
pub async fn run(session: &Session, command: ConfigCommand) -> Result<(), CliError> {
    match command {
        ConfigCommand::Show(args) | ConfigCommand::Get(args) => show(session, &args),
        ConfigCommand::List(args) => list(&args),
        ConfigCommand::Use(args) => use_profile(args),
        ConfigCommand::UseProfile(args) => {
            eprintln!("WARN: use-profile is deprecated in favor of config use");
            use_profile(args)
        }
        ConfigCommand::ListProfiles(args) => {
            eprintln!("WARN: list-profiles is deprecated in favor of config list");
            list(&args)
        }
        ConfigCommand::GetProfile(args) => {
            eprintln!("WARN: get-profile is deprecated in favor of config get");
            show(session, &args)
        }
    }
}

fn effective_config(session: &Session) -> Value {
    let config = &session.config;
    let mut map = Map::new();
    if let Some(value) = &config.node_name {
        map.insert("node_name".into(), Value::String(value.clone()));
    }
    if let Some(value) = &config.client_key {
        map.insert(
            "client_key".into(),
            Value::String(value.to_string_lossy().into_owned()),
        );
    }
    if let Some(value) = &config.chef_server_url {
        map.insert("chef_server_url".into(), Value::String(value.clone()));
    }
    if !config.cookbook_path.is_empty() {
        map.insert(
            "cookbook_path".into(),
            Value::Array(
                config
                    .cookbook_path
                    .iter()
                    .map(|path| Value::String(path.to_string_lossy().into_owned()))
                    .collect(),
            ),
        );
    }
    map.insert(
        "ssl_verify_mode".into(),
        Value::String(
            match config.ssl_verify_mode {
                SslVerifyMode::VerifyPeer => "verify_peer",
                SslVerifyMode::VerifyNone => "verify_none",
            }
            .to_string(),
        ),
    );
    map.insert(
        "verify_api_cert".into(),
        Value::Bool(config.verify_api_cert),
    );
    if let Some(value) = &config.trusted_certs_dir {
        map.insert(
            "trusted_certs_dir".into(),
            Value::String(value.to_string_lossy().into_owned()),
        );
    }
    if let Some(value) = &config.editor {
        map.insert("editor".into(), Value::String(value.clone()));
    }
    map.insert(
        "authentication_protocol_version".into(),
        Value::String(config.authentication_protocol_version.clone()),
    );
    map.insert(
        "api_version".into(),
        Value::String(config.api_version.clone()),
    );
    if let Some(value) = &config.profile {
        map.insert("profile".into(), Value::String(value.clone()));
    }
    if let Some(value) = &config.config_file {
        map.insert(
            "config_file".into(),
            Value::String(value.to_string_lossy().into_owned()),
        );
    }
    if let Some(value) = &config.credentials_file {
        map.insert(
            "credentials_file".into(),
            Value::String(value.to_string_lossy().into_owned()),
        );
    }
    for (key, value) in &config.extra {
        map.insert(key.clone(), value.clone());
    }
    for (key, value) in &config.knife {
        map.insert(format!("knife.{key}"), value.clone());
    }
    Value::Object(map)
}

fn show(session: &Session, args: &ShowArgs) -> Result<(), CliError> {
    let config = effective_config(session);
    let selected = if args.options.is_empty() {
        config
    } else {
        let mut map = Map::new();
        for option in &args.options {
            let value = lookup(&config, option).unwrap_or(Value::Null);
            map.insert(option.clone(), value);
        }
        Value::Object(map)
    };

    if args.raw {
        match &selected {
            Value::Object(map) => {
                for value in map.values() {
                    println!("{}", plain(value));
                }
            }
            other => println!("{}", plain(other)),
        }
        return Ok(());
    }

    match session.ui.format {
        crate::cli::OutputFormat::Summary => match &selected {
            Value::Object(map) => {
                for (key, value) in map {
                    println!("{key}: {}", plain(value));
                }
            }
            other => println!("{}", plain(other)),
        },
        format => print!("{}", render::output(format, &selected)?),
    }
    Ok(())
}

fn lookup(value: &Value, path: &str) -> Option<Value> {
    let mut current = value;
    for part in path.split('.') {
        current = current.get(part)?;
    }
    Some(current.clone())
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        other => other.to_string(),
    }
}

fn list(args: &ListArgs) -> Result<(), CliError> {
    let locations = microwave_client_config::Locations::from_env();
    let path = locations
        .credentials_file
        .clone()
        .unwrap_or_else(|| locations.home.join(".chef/credentials"));
    if !path.is_file() {
        return Err(CliError::Message(format!(
            "No profiles found, {} does not exist or is empty",
            path.display()
        )));
    }
    let table = credentials::parse_file(&path)?;
    let active = credentials::active_profile(&locations, None)?;

    let mut lines = String::from("Profile Client Key Server\n");
    for (profile, entry) in &table {
        let _ = args.ignore_knife_rb;
        let client = entry
            .get("client_name")
            .or_else(|| entry.get("node_name"))
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let key = entry
            .get("client_key")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let server = entry
            .get("chef_server_url")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let marker = if profile == &active { "*" } else { " " };
        let _ = writeln!(lines, "{marker}{profile} {client} {key} {server}");
    }
    print!("{lines}");
    Ok(())
}

fn use_profile(args: UseArgs) -> Result<(), CliError> {
    let locations = microwave_client_config::Locations::from_env();
    let path = locations
        .credentials_file
        .clone()
        .unwrap_or_else(|| locations.home.join(".chef/credentials"));

    let Some(profile) = args.profile else {
        println!("{}", credentials::active_profile(&locations, None)?);
        return Ok(());
    };
    if !path.is_file() {
        return Err(CliError::Message(format!(
            "No profiles found, {} does not exist or is empty",
            path.display()
        )));
    }
    let table = credentials::parse_file(&path)?;
    if !table.contains_key(&profile) {
        return Err(CliError::Message(format!(
            "Profile {profile} doesn't exist. Please add it to {}",
            path.display()
        )));
    }
    let context = locations.home.join(".chef/context");
    if let Some(parent) = context.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            CliError::Message(format!("could not create {}: {error}", parent.display()))
        })?;
    }
    std::fs::write(&context, format!("{profile}\n")).map_err(|error| {
        CliError::Message(format!("could not write {}: {error}", context.display()))
    })?;
    println!("Set default profile to {profile}");
    Ok(())
}
