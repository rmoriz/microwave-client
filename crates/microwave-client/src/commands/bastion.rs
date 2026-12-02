//! `mwc bastion start|status|stop` — SSH SOCKS tunnel to the Chef server.

use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use clap::{Args, Subcommand};

use crate::commands::{CliError, Session};
use microwave_client_bastion::{
    self, active_port, chef_host, ensure_tunnel, exit_args, probe_status, read_state, remove_state,
    run_ssh, BastionError, Settings, MAX_TIMEOUT,
};

#[derive(Debug, Args)]
pub struct StartArgs {
    /// Tunnel lifetime in seconds (default 600, maximum 3600).
    #[arg(long = "timeout", default_value_t = microwave_client_bastion::DEFAULT_TIMEOUT)]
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

fn print_info(
    settings: &Settings,
    session: &Session,
    header: &str,
    timeout: Option<u64>,
    port: Option<u16>,
) {
    println!("{header}");
    println!("  * Bastion host: {}", settings.target());
    println!("  *    Chef host: {}", chef_host(&session.config));
    match port.or(settings.preferred_port) {
        Some(port) => println!("  *   Local port: {port}"),
        None => println!("  *   Local port: auto"),
    }
    if let Some(timeout) = timeout {
        println!("  *      Timeout: {timeout} seconds");
    }
    if let Some(port) = port {
        if let Some(state) = read_state(&settings.home) {
            if state.host == settings.host
                && state.user == settings.user
                && state.port == port
                && state.expires_at > state.started_at
            {
                println!(
                    "  *      Expires: {} seconds after start",
                    state.expires_at - state.started_at
                );
            }
        }
    }
}

async fn start(session: &Session, args: StartArgs) -> Result<(), CliError> {
    let settings = settings(session)?;
    let timeout = args.timeout.clamp(1, MAX_TIMEOUT);

    if let Some(port) = active_port(&settings) {
        println!("WARN: A tunnel on port {port} is running; restarting it");
        let running = settings.with_port(port).map_err(fail)?;
        let _ = run_ssh(&exit_args(&running), true);
        remove_state(&settings.home);
        let _ = std::fs::remove_file(&running.control_path);
    }

    print_info(
        &settings,
        session,
        "Creating a tunnel to Chef server:",
        Some(timeout),
        None,
    );
    if let Some(network) = &settings.network {
        println!("Please make sure to use your {network} token");
    }

    let state = ensure_tunnel(&settings, timeout).await.map_err(fail)?;
    if let Some(preferred) = settings.preferred_port {
        if preferred != state.port {
            println!(
                "WARN: Port {preferred} is in use; using port {} instead",
                state.port
            );
        }
    }
    println!("OK:   Successfully started proxy on port {}", state.port);
    Ok(())
}

async fn status(session: &Session) -> Result<(), CliError> {
    let settings = settings(session)?;
    let Some(port) = active_port(&settings) else {
        return Err(fail(BastionError::NotRunning(
            settings.preferred_or_default(),
        )));
    };

    let address = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&address, Duration::from_secs(2)).map_err(|error| {
        fail(BastionError::ProxyUnreachable {
            port,
            message: error.to_string(),
        })
    })?;

    probe_status(&session.config, port).await.map_err(fail)?;

    print_info(
        &settings,
        session,
        "Found an established tunnel:",
        None,
        Some(port),
    );
    println!("OK:   The tunnel is up and running");
    Ok(())
}

async fn stop(session: &Session) -> Result<(), CliError> {
    let settings = settings(session)?;
    let Some(port) = active_port(&settings) else {
        return Err(fail(BastionError::NotRunning(
            settings.preferred_or_default(),
        )));
    };
    let running = settings.with_port(port).map_err(fail)?;
    let status = run_ssh(&exit_args(&running), true).map_err(fail)?;
    if !status.success() {
        return Err(fail(BastionError::StopFailed(status.code().unwrap_or(1))));
    }
    remove_state(&settings.home);
    let _ = std::fs::remove_file(&running.control_path);
    println!("OK:   Tunnel closed, you're safe now");
    Ok(())
}
