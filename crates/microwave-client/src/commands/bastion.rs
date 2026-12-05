//! `mwc bastion start|status|stop` — SSH SOCKS tunnel to the Chef server.

use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use clap::{Args, Subcommand};

use crate::commands::{CliError, Session};
use microwave_client_bastion::{
    self, active_port, chef_host, ensure_tunnel, exit_args, master_running, port_in_use,
    probe_status, read_state, remove_state, run_ssh, BastionError, Settings, MAX_TIMEOUT,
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
    CliError::from(error)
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
        if let Some(state) = read_state(&settings.home, &settings.host, &settings.user) {
            if state.port == port && state.expires_at > state.started_at {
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
        let _ = run_ssh(&exit_args(&settings), true);
        remove_state(&settings.home, &settings.host, &settings.user);
        let _ = std::fs::remove_file(&settings.control_path);
        // `-O exit` returns before the master releases the listener.
        for _ in 0..20 {
            if !port_in_use(port) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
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
    let port = active_port(&settings).or_else(|| {
        // A master without a state file: fall back to the configured port.
        master_running(&settings).then_some(settings.preferred_or_default())
    });
    let Some(port) = port else {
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

#[expect(
    clippy::unused_async,
    reason = "the bastion subcommands share one async dispatch signature"
)]
async fn stop(session: &Session) -> Result<(), CliError> {
    let settings = settings(session)?;
    if active_port(&settings).is_none() && !master_running(&settings) {
        return Err(fail(BastionError::NotRunning(
            settings.preferred_or_default(),
        )));
    }
    close(&settings)
}

fn close(settings: &Settings) -> Result<(), CliError> {
    let status = run_ssh(&exit_args(settings), true).map_err(fail)?;
    if !status.success() {
        return Err(fail(BastionError::StopFailed(status.code().unwrap_or(1))));
    }
    remove_state(&settings.home, &settings.host, &settings.user);
    let _ = std::fs::remove_file(&settings.control_path);
    println!("OK:   Tunnel closed, you're safe now");
    Ok(())
}
