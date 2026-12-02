//! `mwk bastion start|status|stop` — SSH SOCKS tunnel to the Chef server.

use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use clap::{Args, Subcommand};

use crate::bastion::{
    self, chef_host, exit_args, master_running, probe_status, read_state, remove_state, run_ssh,
    start_args, write_state, BastionError, Settings, MAX_TIMEOUT,
};
use crate::commands::{CliError, Session};

#[derive(Debug, Args)]
pub struct StartArgs {
    /// Tunnel lifetime in seconds (default 600, maximum 3600).
    #[arg(long = "timeout", default_value_t = bastion::DEFAULT_TIMEOUT)]
    pub timeout: u64,
}

#[derive(Debug, Subcommand)]
pub enum BastionCommand {
    /// Establish the SSH SOCKS tunnel.
    Start(StartArgs),
    /// Verify the tunnel end to end.
    Status,
    /// Close the tunnel.
    Stop,
}

pub async fn run(session: &Session, command: BastionCommand) -> Result<(), CliError> {
    match command {
        BastionCommand::Start(args) => start(session, args).await,
        BastionCommand::Status => status(session).await,
        BastionCommand::Stop => stop(session).await,
    }
}

fn settings(session: &Session) -> Result<Settings, CliError> {
    Settings::from_config(&session.config)
        .map_err(fail)?
        .ok_or_else(|| CliError::Message(BastionError::MissingHost.to_string()))
}

fn fail(error: BastionError) -> CliError {
    CliError::Message(error.to_string())
}

fn print_info(settings: &Settings, session: &Session, header: &str, timeout: Option<u64>) {
    println!("{header}");
    println!("  * Bastion host: {}", settings.target());
    println!("  *    Chef host: {}", chef_host(&session.config));
    println!("  *   Local port: {}", settings.local_port);
    if let Some(timeout) = timeout {
        println!("  *      Timeout: {timeout} seconds");
    }
    if let Some(state) = read_state(&settings.home) {
        if state.expires_at > state.started_at {
            println!(
                "  *      Expires: {} seconds after start",
                state.expires_at - state.started_at
            );
        }
    }
}

async fn start(session: &Session, args: StartArgs) -> Result<(), CliError> {
    let settings = settings(session)?;
    let timeout = args.timeout.clamp(1, MAX_TIMEOUT);

    if master_running(&settings) {
        println!(
            "WARN: A tunnel on port {} is running; restarting it",
            settings.local_port
        );
        let _ = run_ssh(&exit_args(&settings), true);
        remove_state(&settings.home);
        let _ = std::fs::remove_file(&settings.control_path);
    }

    print_info(
        &settings,
        session,
        "Creating a tunnel to Chef server:",
        Some(timeout),
    );
    if let Some(network) = &settings.network {
        println!("Please make sure to use your {network} token");
    }

    let status = run_ssh(&start_args(&settings, timeout), false).map_err(fail)?;
    if !status.success() {
        return Err(fail(BastionError::StartFailed(status.code().unwrap_or(1))));
    }

    let mut up = false;
    for _ in 0..40 {
        if master_running(&settings) {
            up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !up {
        return Err(fail(BastionError::NotReady));
    }

    write_state(&settings, timeout).map_err(fail)?;
    println!(
        "OK:   Successfully started proxy on port {}",
        settings.local_port
    );
    Ok(())
}

async fn status(session: &Session) -> Result<(), CliError> {
    let settings = settings(session)?;
    if !master_running(&settings) {
        return Err(fail(BastionError::NotRunning(settings.local_port)));
    }

    let address = SocketAddr::from(([127, 0, 0, 1], settings.local_port));
    TcpStream::connect_timeout(&address, Duration::from_secs(2)).map_err(|error| {
        fail(BastionError::ProxyUnreachable {
            port: settings.local_port,
            message: error.to_string(),
        })
    })?;

    probe_status(&session.config, settings.local_port)
        .await
        .map_err(fail)?;

    print_info(&settings, session, "Found an established tunnel:", None);
    println!("OK:   The tunnel is up and running");
    Ok(())
}

async fn stop(session: &Session) -> Result<(), CliError> {
    let settings = settings(session)?;
    if !master_running(&settings) {
        return Err(fail(BastionError::NotRunning(settings.local_port)));
    }
    let status = run_ssh(&exit_args(&settings), true).map_err(fail)?;
    if !status.success() {
        return Err(fail(BastionError::StopFailed(status.code().unwrap_or(1))));
    }
    remove_state(&settings.home);
    let _ = std::fs::remove_file(&settings.control_path);
    println!("OK:   Tunnel closed, you're safe now");
    Ok(())
}
