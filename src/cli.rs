//! Command-line surface and dispatch.

use std::path::PathBuf;

use clap::{ArgAction, Args, CommandFactory, Parser, Subcommand, ValueEnum};

use crate::exit;

/// The upstream knife release whose behaviour mwk follows.
pub const KNIFE_COMPAT_VERSION: &str = "19.0.153";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum OutputFormat {
    #[default]
    Summary,
    Text,
    Json,
    Yaml,
    Pp,
}

#[derive(Debug, Parser)]
#[command(
    name = "mwk",
    about = "mwk — a Rust knife client for the Chef Infra Server API",
    disable_version_flag = true
)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalOpts,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Default, Args)]
pub struct GlobalOpts {
    /// The configuration file to use.
    #[arg(short = 'c', long = "config")]
    pub config: Option<PathBuf>,

    /// Override a single configuration option (KEY=VALUE).
    #[arg(long = "config-option", value_name = "OPTION=VALUE")]
    pub config_options: Vec<String>,

    /// More verbose output. Use twice or three times for more.
    #[arg(short = 'V', long = "verbose", action = ArgAction::Count)]
    pub verbosity: u8,

    /// Use colored output (default).
    #[arg(long = "color", action = ArgAction::SetTrue)]
    pub color: bool,

    /// Disable colored output.
    #[arg(long = "no-color", action = ArgAction::SetTrue)]
    pub no_color: bool,

    /// Set the Chef environment.
    #[arg(short = 'E', long = "environment")]
    pub environment: Option<String>,

    /// Set the editor to use for interactive commands.
    #[arg(short = 'e', long = "editor")]
    pub editor: Option<String>,

    /// Do not open EDITOR, just accept the data as is.
    #[arg(short = 'd', long = "disable-editing")]
    pub disable_editing: bool,

    /// Chef Infra Server API client username.
    #[arg(short = 'u', long = "user")]
    pub user: Option<String>,

    /// Chef Infra Server API client key.
    #[arg(short = 'k', long = "key")]
    pub key: Option<PathBuf>,

    /// Chef Infra Server URL.
    #[arg(short = 's', long = "server-url")]
    pub server_url: Option<String>,

    /// Say yes to all prompts for confirmation.
    #[arg(short = 'y', long = "yes")]
    pub yes: bool,

    /// Accept default values for all questions.
    #[arg(long = "defaults")]
    pub defaults: bool,

    /// Show the data after a destructive operation.
    #[arg(long = "print-after")]
    pub print_after: bool,

    /// Which format to use for output.
    #[arg(short = 'F', long = "format", value_enum, default_value_t = OutputFormat::Summary)]
    pub format: OutputFormat,

    /// The credentials profile to select.
    #[arg(long = "profile")]
    pub profile: Option<String>,

    /// Show version information.
    #[arg(short = 'v', long = "version")]
    pub version: bool,

    /// Point knife commands at a local repository instead of a server.
    #[arg(short = 'z', long = "local-mode")]
    pub local_mode: bool,
}

impl GlobalOpts {
    pub fn color_enabled(&self) -> bool {
        !self.no_color
    }
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Show version information.
    Version,
}

pub fn run() -> i32 {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            use clap::error::ErrorKind;
            return match error.kind() {
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                    print!("{error}");
                    exit::OK
                }
                _ => {
                    eprintln!("ERROR: {error}");
                    exit::ERROR
                }
            };
        }
    };

    if cli.global.version || matches!(&cli.command, Some(Commands::Version)) {
        println!("{}", version_line());
        return exit::OK;
    }

    match cli.command {
        Some(Commands::Version) => {
            println!("{}", version_line());
            exit::OK
        }
        None => {
            eprintln!(
                "You need to pass a sub-command (e.g., mwk SUB-COMMAND)\n\n{}",
                Cli::command().render_usage()
            );
            exit::ERROR
        }
    }
}

fn version_line() -> String {
    format!(
        "mwk {} (knife-compatible {})",
        env!("CARGO_PKG_VERSION"),
        KNIFE_COMPAT_VERSION
    )
}
