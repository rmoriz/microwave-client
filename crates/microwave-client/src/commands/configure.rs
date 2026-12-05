//! `mwc configure` — write a credentials profile.

use std::path::PathBuf;

use clap::Args;

use crate::commands::{CliError, Session};
use crate::exit;
use crate::prompt;

#[derive(Debug, Args)]
pub struct ConfigureArgs {
    /// Create an initial user (not supported in this build).
    #[arg(long = "initial")]
    pub initial: bool,
}

#[expect(
    clippy::unused_async,
    reason = "every command handler shares the same async dispatch signature"
)]
pub async fn run(session: &Session, args: ConfigureArgs) -> Result<(), CliError> {
    if args.initial {
        return Err(CliError::Message(
            "--initial is not supported in this build".to_string(),
        ));
    }

    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
    let directory = home.join(".chef");
    let file = directory.join("credentials");

    let hostname = std::env::var("HOSTNAME").unwrap_or_else(|_| "localhost".to_string());
    let default_url = format!("https://{hostname}/organizations/myorg");
    let default_name = login_name(&home);
    let default_key = session
        .config
        .client_key
        .clone()
        .unwrap_or_else(|| directory.join(format!("{default_name}.pem")));

    let server = prompt::ask(
        "Please enter the chef server URL:",
        Some(
            session
                .config
                .chef_server_url
                .as_deref()
                .unwrap_or(&default_url),
        ),
        session.ui.defaults,
    )?;
    let client_name = prompt::ask(
        "Please enter an existing username or clientname for the API:",
        Some(session.config.node_name.as_deref().unwrap_or(&default_name)),
        session.ui.defaults,
    )?;
    let key_default = default_key.to_string_lossy().into_owned();
    let key = prompt::ask(
        "Please enter the client key path:",
        Some(&key_default),
        session.ui.defaults,
    )?;

    if file.exists() && !session.confirm(&format!("Overwrite {}", file.display()), false)? {
        return Err(CliError::Exit(exit::ERROR, String::new()));
    }

    std::fs::create_dir_all(&directory).map_err(|error| {
        CliError::Message(format!("could not create {}: {error}", directory.display()))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700));
    }

    let contents = format!(
        "[default]\nclient_name     = '{client_name}'\nclient_key       = '{key}'\nchef_server_url  = '{server}'\n"
    );
    std::fs::write(&file, contents).map_err(|error| {
        CliError::Message(format!("could not write {}: {error}", file.display()))
    })?;
    println!("Knife configuration file written to {}", file.display());
    Ok(())
}

fn login_name(home: &std::path::Path) -> String {
    let home_name = home
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("user");
    ["USER", "LOGNAME"]
        .iter()
        .find_map(|name| std::env::var(name).ok())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| home_name.to_string())
}
