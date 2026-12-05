//! Command-line surface and dispatch.

use std::path::PathBuf;

use clap::{ArgAction, Args, CommandFactory, Parser, Subcommand, ValueEnum};

use crate::commands::acl::AclCommand;
use crate::commands::bastion::BastionCommand;
use crate::commands::bootstrap::BootstrapArgs;
use crate::commands::client::ClientCommand;
use crate::commands::completions::CompletionsArgs;
use crate::commands::config::ConfigCommand;
use crate::commands::configure::ConfigureArgs;
use crate::commands::cookbook::CookbookCommand;
use crate::commands::data_bag::DataArgs;
use crate::commands::environment::EnvironmentCommand;
use crate::commands::group::GroupCommand;
use crate::commands::node::NodeCommand;
use crate::commands::org::OrgCommand;
use crate::commands::raw::RawArgs;
use crate::commands::recipe::RecipeCommand;
use crate::commands::role::RoleCommand;
use crate::commands::search::SearchArgs;
use crate::commands::ssh::SshArgs;
use crate::commands::ssl::SslCommand;
use crate::commands::status::StatusArgs;
use crate::commands::tag::TagCommand;
use crate::commands::user::UserCommand;
use crate::commands::{self, CliError, Session, Ui};
use microwave_client_api::KNIFE_COMPAT_VERSION;
use microwave_client_config::{Config, Locations, Overrides};

use crate::exit;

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
    name = "mwc",
    about = "mwc — a Rust knife client for the Chef Infra Server API",
    disable_version_flag = true
)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalOpts,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per global CLI flag; clap needs a field per flag"
)]
#[derive(Debug, Default, Args)]
pub struct GlobalOpts {
    /// The configuration file to use.
    #[arg(global = true, short = 'c', long = "config")]
    pub config: Option<PathBuf>,

    /// Override a single configuration option (KEY=VALUE).
    #[arg(global = true, long = "config-option", value_name = "OPTION=VALUE")]
    pub config_options: Vec<String>,

    /// More verbose output. Use twice or three times for more.
    #[arg(global = true, short = 'V', long = "verbose", action = ArgAction::Count)]
    pub verbosity: u8,

    /// Use colored output (default).
    #[arg(global = true, long = "color", action = ArgAction::SetTrue)]
    pub color: bool,

    /// Disable colored output.
    #[arg(global = true, long = "no-color", action = ArgAction::SetTrue)]
    pub no_color: bool,

    /// Set the Chef environment.
    #[arg(global = true, short = 'E', long = "environment")]
    pub environment: Option<String>,

    /// Set the editor to use for interactive commands.
    #[arg(global = true, short = 'e', long = "editor")]
    pub editor: Option<String>,

    /// Do not open EDITOR, just accept the data as is.
    #[arg(global = true, short = 'd', long = "disable-editing")]
    pub disable_editing: bool,

    /// Chef Infra Server API client username.
    #[arg(global = true, short = 'u', long = "user")]
    pub user: Option<String>,

    /// Chef Infra Server API client key.
    #[arg(global = true, short = 'k', long = "key")]
    pub key: Option<PathBuf>,

    /// Chef Infra Server URL.
    #[arg(global = true, short = 's', long = "server-url")]
    pub server_url: Option<String>,

    /// Say yes to all prompts for confirmation.
    #[arg(global = true, short = 'y', long = "yes")]
    pub yes: bool,

    /// Accept default values for all questions.
    #[arg(global = true, long = "defaults")]
    pub defaults: bool,

    /// Show the data after a destructive operation.
    #[arg(global = true, long = "print-after")]
    pub print_after: bool,

    /// Which format to use for output.
    #[arg(global = true, short = 'F', long = "format", value_enum, default_value_t = OutputFormat::Summary)]
    pub format: OutputFormat,

    /// The credentials profile to select.
    #[arg(global = true, long = "profile")]
    pub profile: Option<String>,

    /// Show version information.
    #[arg(global = true, short = 'v', long = "version")]
    pub version: bool,

    /// Point knife commands at a local repository instead of a server.
    #[arg(global = true, short = 'z', long = "local-mode")]
    pub local_mode: bool,
}

impl GlobalOpts {
    pub fn color_enabled(&self) -> bool {
        !self.no_color
    }

    fn to_overrides(&self) -> Result<Overrides, CliError> {
        let mut config_options = Vec::new();
        for option in &self.config_options {
            let Some((key, value)) = option.split_once('=') else {
                return Err(CliError::Message(format!(
                    "--config-option expects KEY=VALUE, got {option:?}"
                )));
            };
            let value = serde_json::from_str(value)
                .unwrap_or_else(|_| serde_json::Value::String(value.to_string()));
            config_options.push((key.to_string(), value));
        }

        Ok(Overrides {
            config_file: self.config.clone(),
            profile: self.profile.clone(),
            server_url: self.server_url.clone(),
            node_name: self.user.clone(),
            client_key: self.key.clone(),
            config_options,
            environment: self.environment.clone(),
            local_mode: self.local_mode,
        })
    }
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Show version information.
    Version,
    /// Send an arbitrary signed API request.
    Raw(RawArgs),
    /// Manage nodes.
    Node {
        #[command(subcommand)]
        command: NodeCommand,
    },
    /// Manage roles.
    Role {
        #[command(subcommand)]
        command: RoleCommand,
    },
    /// Manage environments.
    Environment {
        #[command(subcommand)]
        command: EnvironmentCommand,
    },
    /// Manage clients.
    Client {
        #[command(subcommand)]
        command: ClientCommand,
    },
    /// Manage global users.
    User {
        #[command(subcommand)]
        command: UserCommand,
    },
    /// Manage organization membership.
    Org {
        #[command(subcommand)]
        command: OrgCommand,
    },
    /// Manage organization groups.
    Group {
        #[command(subcommand)]
        command: GroupCommand,
    },
    /// Manage object ACLs.
    Acl {
        #[command(subcommand)]
        command: AclCommand,
    },
    /// Manage data bags.
    Data(DataArgs),
    /// List recipes known to the server.
    Recipe {
        #[command(subcommand)]
        command: RecipeCommand,
    },
    /// Manage node tags.
    Tag {
        #[command(subcommand)]
        command: TagCommand,
    },
    /// Search the server.
    Search(SearchArgs),
    /// Show node check-in status.
    Status(StatusArgs),
    /// Manage cookbooks.
    Cookbook {
        #[command(subcommand)]
        command: CookbookCommand,
    },
    /// Bootstrap a Cinc node over SSH.
    Bootstrap(Box<BootstrapArgs>),
    /// Write a credentials profile.
    Configure(ConfigureArgs),
    /// Show and select configuration and profiles.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Emit a shell completion script.
    Completions(CompletionsArgs),
    /// Check or fetch the server certificate.
    Ssl {
        #[command(subcommand)]
        command: SslCommand,
    },
    /// Manage the SSH bastion tunnel.
    Bastion {
        #[command(subcommand)]
        command: BastionCommand,
    },
    /// Run a command on Chef nodes over SSH.
    Ssh(Box<SshArgs>),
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

    // Completions describe the command tree, not the server: dispatch them
    // before any configuration is resolved so they work on a bare machine.
    if let Some(Commands::Completions(args)) = &cli.command {
        return finish(commands::completions::run(args));
    }

    let Some(command) = cli.command else {
        eprintln!(
            "You need to pass a sub-command (e.g., mwc SUB-COMMAND)\n\n{}",
            Cli::command().render_usage()
        );
        return exit::ERROR;
    };

    let overrides = match cli.global.to_overrides() {
        Ok(overrides) => overrides,
        Err(error) => {
            eprintln!("ERROR: {error}");
            return exit::ERROR;
        }
    };
    let config = match Config::resolve(&Locations::from_env(), &overrides) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("ERROR: {error}");
            return exit::ERROR;
        }
    };

    let ui = Ui {
        format: cli.global.format,
        verbosity: cli.global.verbosity,
        color: cli.global.color_enabled(),
        yes: cli.global.yes,
        defaults: cli.global.defaults,
        print_after: cli.global.print_after,
        editor: cli.global.editor.clone().or(config.editor.clone()),
        disable_editing: cli.global.disable_editing,
        environment: cli.global.environment.clone(),
    };
    let session = Session::new(config, ui);

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("ERROR: could not start the async runtime: {error}");
            return exit::ERROR;
        }
    };

    let result = runtime.block_on(async move {
        match command {
            Commands::Version => {
                println!("{}", version_line());
                Ok(())
            }
            Commands::Raw(args) => commands::raw::run(&session, args).await,
            Commands::Node { command } => commands::node::run(&session, command).await,
            Commands::Role { command } => commands::role::run(&session, command).await,
            Commands::Environment { command } => {
                commands::environment::run(&session, command).await
            }
            Commands::Client { command } => commands::client::run(&session, command).await,
            Commands::User { command } => commands::user::run(&session, command).await,
            Commands::Org { command } => commands::org::run(&session, command).await,
            Commands::Group { command } => commands::group::run(&session, command).await,
            Commands::Acl { command } => commands::acl::run(&session, command).await,
            Commands::Data(args) => commands::data_bag::run(&session, args.command).await,
            Commands::Recipe { command } => commands::recipe::run(&session, command).await,
            Commands::Tag { command } => commands::tag::run(&session, command).await,
            Commands::Search(args) => commands::search::run(&session, args).await,
            Commands::Status(args) => commands::status::run(&session, args).await,
            Commands::Cookbook { command } => commands::cookbook::run(&session, command).await,
            Commands::Bootstrap(args) => commands::bootstrap::run(&session, *args).await,
            Commands::Configure(args) => commands::configure::run(&session, args).await,
            Commands::Config { command } => commands::config::run(&session, command).await,
            // Handled before the configuration is resolved.
            Commands::Completions(_) => Ok(()),
            Commands::Ssl { command } => commands::ssl::run(&session, command).await,
            Commands::Bastion { command } => commands::bastion::run(&session, command).await,
            Commands::Ssh(args) => commands::ssh::run(&session, *args).await,
        }
    });

    finish(result)
}

fn finish(result: Result<(), CliError>) -> i32 {
    match result {
        Ok(()) => exit::OK,
        Err(CliError::Exit(code, message)) => {
            if !message.is_empty() {
                eprintln!("ERROR: {message}");
            }
            code
        }
        Err(error) => {
            eprintln!("ERROR: {error}");
            exit::ERROR
        }
    }
}

fn version_line() -> String {
    version_line_from(env!("CARGO_PKG_VERSION"), option_env!("MWC_GIT_DESCRIBE"))
}

fn version_line_from(version: &str, describe: Option<&str>) -> String {
    let describe = describe
        .map(str::trim)
        .filter(|describe| !describe.is_empty())
        .map(|describe| describe.trim_start_matches('v'));
    match describe {
        // A tag describe (`0.1.0-12-gabc1234`) already carries the version.
        Some(describe) if describe == version || describe.starts_with(&format!("{version}-")) => {
            format!("mwc {describe} (knife-compatible {KNIFE_COMPAT_VERSION})")
        }
        // A bare commit id or a describe of an older tag stays an annotation.
        Some(describe) => {
            format!("mwc {version} ({describe}, knife-compatible {KNIFE_COMPAT_VERSION})")
        }
        None => format!("mwc {version} (knife-compatible {KNIFE_COMPAT_VERSION})"),
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::version_line_from;
    use super::{Cli, Commands};
    use crate::commands::client::ClientCommand;
    use crate::commands::cookbook::CookbookCommand;
    use crate::commands::data_bag::{BagArgs, DataArgs, DataBagCommand, DataCommand};
    use crate::commands::environment::EnvironmentCommand;
    use crate::commands::key::{KeyArgs, KeyCommand};
    use crate::commands::node::NodeCommand;
    use crate::commands::org::OrgUserCommand;
    use crate::commands::role::RoleCommand;
    use crate::commands::tag::TagCommand;
    use crate::commands::user::UserCommand;

    fn parse(args: &[&str]) -> Commands {
        Cli::try_parse_from(std::iter::once("mwc").chain(args.iter().copied()))
            .unwrap_or_else(|error| panic!("{args:?} must parse: {error}"))
            .command
            .expect("expected a subcommand")
    }

    #[test]
    fn the_version_line_appends_the_describe_annotation() {
        let compat = "knife-compatible 19.0.153";
        assert_eq!(
            version_line_from("0.1.0", None),
            format!("mwc 0.1.0 ({compat})")
        );
        assert_eq!(
            version_line_from("0.1.0", Some("v0.1.0-2-gabc1234")),
            format!("mwc 0.1.0-2-gabc1234 ({compat})")
        );
        assert_eq!(
            version_line_from("0.1.0", Some("abc1234")),
            format!("mwc 0.1.0 (abc1234, {compat})")
        );
        assert_eq!(
            version_line_from("0.1.0", Some("  ")),
            format!("mwc 0.1.0 ({compat})")
        );
    }

    #[test]
    fn every_delete_subcommand_accepts_rm_remove_and_del() {
        for alias in ["rm", "remove", "del"] {
            assert!(
                matches!(
                    parse(&["node", alias, "n1"]),
                    Commands::Node {
                        command: NodeCommand::Delete(_)
                    }
                ),
                "node {alias}"
            );
            assert!(
                matches!(
                    parse(&["role", alias, "r1"]),
                    Commands::Role {
                        command: RoleCommand::Delete(_)
                    }
                ),
                "role {alias}"
            );
            assert!(
                matches!(
                    parse(&["environment", alias, "e1"]),
                    Commands::Environment {
                        command: EnvironmentCommand::Delete(_)
                    }
                ),
                "environment {alias}"
            );
            assert!(
                matches!(
                    parse(&["client", alias, "c1"]),
                    Commands::Client {
                        command: ClientCommand::Delete(_)
                    }
                ),
                "client {alias}"
            );
            assert!(
                matches!(
                    parse(&["client", "key", alias, "c1", "default"]),
                    Commands::Client {
                        command: ClientCommand::Key(KeyArgs {
                            command: KeyCommand::Delete(_)
                        })
                    }
                ),
                "client key {alias}"
            );
            assert!(
                matches!(
                    parse(&["user", alias, "u1"]),
                    Commands::User {
                        command: UserCommand::Delete(_)
                    }
                ),
                "user {alias}"
            );
            assert!(
                matches!(
                    parse(&["user", "key", alias, "u1", "default"]),
                    Commands::User {
                        command: UserCommand::Key(KeyArgs {
                            command: KeyCommand::Delete(_)
                        })
                    }
                ),
                "user key {alias}"
            );
            assert!(
                matches!(
                    parse(&["data", "bag", alias, "secrets"]),
                    Commands::Data(DataArgs {
                        command: DataCommand::Bag(BagArgs {
                            command: DataBagCommand::Delete(_)
                        })
                    })
                ),
                "data bag {alias}"
            );
            assert!(
                matches!(
                    parse(&["cookbook", alias, "nginx"]),
                    Commands::Cookbook {
                        command: CookbookCommand::Delete(_)
                    }
                ),
                "cookbook {alias}"
            );
            assert!(
                matches!(
                    parse(&["tag", alias, "n1", "web"]),
                    Commands::Tag {
                        command: TagCommand::Delete(_)
                    }
                ),
                "tag {alias}"
            );
        }
    }

    #[test]
    fn a_global_user_flag_is_accepted_after_org_user_positionals() {
        let cli =
            Cli::try_parse_from(["mwc", "org", "user", "add", "acme", "bob", "-u", "pivotal"])
                .expect("the positional ids must not collide with the global --user");

        let Some(Commands::Org { command }) = cli.command else {
            panic!("expected an org command");
        };
        let crate::commands::org::OrgCommand::User {
            command: OrgUserCommand::Add(args),
        } = command
        else {
            panic!("expected org user add");
        };
        assert_eq!(args.organization, "acme");
        assert_eq!(args.username, "bob");
        assert_eq!(cli.global.user.as_deref(), Some("pivotal"));
    }
}
