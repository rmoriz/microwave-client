//! SSH bastion support: an OpenSSH SOCKS tunnel and the settings that drive it.
//!
//! Reference: `eligible/knife-bastion` (MIT). The tunnel is an OpenSSH
//! `ControlMaster` (`ssh -f -M -S <socket> -D 127.0.0.1:<port> … sleep <timeout>`),
//! which gives a clean `-O check`/`-O exit` lifecycle without `lsof` or PID
//! files.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use microwave_client_config::Config;

pub const DEFAULT_PORT: u16 = 4443;
pub const DEFAULT_TIMEOUT: u64 = 600;
pub const MAX_TIMEOUT: u64 = 3600;
pub const HOME_CONF_DIR: &str = ".chef";

#[derive(Debug, thiserror::Error)]
pub enum BastionError {
    #[error("knife[:bastion_host] is not configured")]
    MissingHost,
    #[error("no bastion user configured (knife[:bastion_user], CHEF_USER or USER)")]
    MissingUser,
    #[error("invalid knife[:bastion_local_port] {0:?}; expected 1-65535")]
    InvalidPort(String),
    #[error("chef_server_url is not configured")]
    MissingServerUrl,
    #[error("could not run {binary}: {message}")]
    Spawn { binary: String, message: String },
    #[error("failed to start the bastion tunnel (ssh exited with {0})")]
    StartFailed(i32),
    #[error("could not open the SOCKS port through the bastion (ssh exited with {0})")]
    ForwardFailed(i32),
    #[error("the bastion tunnel did not come up; check the ssh output above")]
    NotReady,
    #[error("Tunnel is not open on port {0}")]
    NotRunning(u16),
    #[error("could not stop the bastion tunnel (ssh exited with {0})")]
    StopFailed(i32),
    #[error("the SOCKS proxy on port {port} is not reachable: {message}")]
    ProxyUnreachable { port: u16, message: String },
    #[error("{step} failed through the tunnel: {message}")]
    Probe { step: String, message: String },
    #[error("could not access the bastion state: {0}")]
    State(String),
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub host: String,
    pub user: String,
    pub network: Option<String>,
    /// `knife[:bastion_local_port]`; `None` lets the OS choose a free port.
    pub preferred_port: Option<u16>,
    /// The port this instance points at (the preference, or a chosen one).
    pub port: u16,
    pub control_path: PathBuf,
    pub home: PathBuf,
}

impl Settings {
    /// Read bastion settings from a resolved config. `None` means no bastion.
    pub fn from_config(config: &Config) -> Result<Option<Self>, BastionError> {
        let host = config
            .knife
            .get("bastion_host")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|host| !host.is_empty())
            .map(str::to_string);
        let Some(host) = host else {
            return Ok(None);
        };

        let user = config
            .knife
            .get("bastion_user")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|user| !user.is_empty())
            .map(str::to_string)
            .or_else(|| env_non_empty("CHEF_USER"))
            .or_else(|| env_non_empty("USER"))
            .or_else(|| env_non_empty("LOGNAME"))
            .ok_or(BastionError::MissingUser)?;

        let network = config
            .knife
            .get("bastion_network")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|network| !network.is_empty())
            .map(str::to_string);

        let local_port = configured_port(config)?;
        let home = home_dir();
        let control_path = control_path(&home, &host, &user)?;

        Ok(Some(Self {
            host,
            user,
            network,
            preferred_port: local_port,
            port: local_port.unwrap_or(DEFAULT_PORT),
            control_path,
            home,
        }))
    }

    pub fn target(&self) -> String {
        format!("{}@{}", self.user, self.host)
    }

    /// The configured port, or the historical default. Only used for display
    /// and for the "no tunnel running" message.
    pub fn preferred_or_default(&self) -> u16 {
        self.preferred_port.unwrap_or(DEFAULT_PORT)
    }

    /// The same settings pointed at a concrete local port.
    pub fn with_port(&self, port: u16) -> Result<Self, BastionError> {
        Ok(Self {
            port,
            ..self.clone()
        })
    }
}

/// The explicitly configured bastion SOCKS port, if any.
pub fn configured_port(config: &Config) -> Result<Option<u16>, BastionError> {
    match config.knife.get("bastion_local_port") {
        None => Ok(None),
        Some(value) => parse_port(value).map(Some),
    }
}

fn parse_port(value: &Value) -> Result<u16, BastionError> {
    let number = match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    };
    match number {
        Some(port) if (1..=65535).contains(&port) => {
            Ok(u16::try_from(port).expect("the range check bounds the port to u16"))
        }
        _ => Err(BastionError::InvalidPort(value.to_string())),
    }
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// The `ControlMaster` socket lives in a short, user- and home-private `/tmp`
/// directory: `$HOME/.chef/...` easily exceeds the ~104-byte Unix socket path
/// limit, and keying by the home directory keeps test `HOME`s (and separate
/// installations) from sharing sockets with the real one. One master per
/// host/user, so changing the local port never changes the socket.
pub fn control_path(home: &Path, host: &str, user: &str) -> Result<PathBuf, BastionError> {
    let home_tag = tag(home.as_os_str().as_encoded_bytes());
    let target_tag = target_tag(host, user);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if let Ok(metadata) = std::fs::metadata(home) {
            let uid = metadata.uid();
            let directory = Path::new("/tmp").join(format!("mwc-{uid}-{home_tag}"));
            match std::fs::symlink_metadata(&directory) {
                Ok(existing) if existing.is_dir() && existing.uid() == uid => {}
                Ok(_) => {
                    return Err(BastionError::State(format!(
                        "{} exists but is not a directory owned by this user",
                        directory.display()
                    )))
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    match std::fs::create_dir(&directory) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(error) => {
                            return Err(BastionError::State(format!(
                                "could not create {}: {error}",
                                directory.display()
                            )))
                        }
                    }
                    let created = std::fs::symlink_metadata(&directory).map_err(|error| {
                        BastionError::State(format!(
                            "could not inspect {}: {error}",
                            directory.display()
                        ))
                    })?;
                    if !created.is_dir() || created.uid() != uid {
                        return Err(BastionError::State(format!(
                            "{} is not a directory owned by this user",
                            directory.display()
                        )));
                    }
                    let _ = std::fs::set_permissions(
                        &directory,
                        std::fs::Permissions::from_mode(0o700),
                    );
                }
                Err(error) => {
                    return Err(BastionError::State(format!(
                        "could not inspect {}: {error}",
                        directory.display()
                    )))
                }
            }
            return Ok(directory.join(format!("bastion-{target_tag}.sock")));
        }
    }
    Ok(std::env::temp_dir().join(format!("mwc-{home_tag}-bastion-{target_tag}.sock")))
}

/// A short, stable FNV-1a tag for a byte string.
fn tag(bytes: &[u8]) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

fn target_tag(host: &str, user: &str) -> String {
    tag(format!("{user}@{host}").as_bytes())
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from)
}

pub fn ssh_binary() -> String {
    std::env::var("MWC_SSH")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "ssh".to_string())
}

/// Whether an API command may start the tunnel on demand.
pub fn auto_start_enabled(config: &Config) -> bool {
    if let Ok(value) = std::env::var("MWC_BASTION_AUTO_START") {
        if matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        ) {
            return false;
        }
    }
    match config.knife.get("bastion_auto_start") {
        Some(Value::Bool(enabled)) => *enabled,
        Some(Value::String(value)) => !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        ),
        _ => true,
    }
}

/// Timeout used by auto-start, from `knife[:bastion_timeout]`.
pub fn configured_timeout(config: &Config) -> u64 {
    let value = config.knife.get("bastion_timeout");
    let seconds = match value {
        Some(Value::Number(number)) => number.as_u64(),
        Some(Value::String(text)) => text.trim().parse::<u64>().ok(),
        _ => None,
    }
    .unwrap_or(DEFAULT_TIMEOUT);
    seconds.clamp(1, MAX_TIMEOUT)
}

/// The port of a live tunnel that mwc started for this host/user, if any.
///
/// The `ControlMaster` socket is the source of truth. The state file lets a
/// second invocation find the ephemeral port the first one chose.
pub fn active_port(settings: &Settings) -> Option<u16> {
    let state = read_state(&settings.home, &settings.host, &settings.user)?;
    master_running(settings).then_some(state.port)
}

/// Reuse a live tunnel, or open one and record the port it ended up on.
///
/// The SSH connection is established first (this is where password/MFA
/// prompts happen) and the SOCKS listener is added to that master afterwards
/// with `ssh -O forward`. A busy configured port therefore only costs one more
/// forward attempt on the same connection, never a second authentication.
pub async fn ensure_tunnel(settings: &Settings, timeout: u64) -> Result<State, BastionError> {
    let timeout = timeout.clamp(1, MAX_TIMEOUT);
    if let Some(port) = active_port(settings) {
        let state = read_state(&settings.home, &settings.host, &settings.user)
            .filter(|state| state.port == port);
        return Ok(state.unwrap_or(State {
            host: settings.host.clone(),
            user: settings.user.clone(),
            port,
            started_at: now(),
            expires_at: now(),
        }));
    }

    let started = !master_running(settings);
    if started {
        start_master(settings, timeout).await?;
    }

    let mut candidates = Vec::new();
    if let Some(preferred) = settings.preferred_port {
        candidates.push(preferred);
    }
    while candidates.len() < 4 {
        candidates.push(free_port()?);
    }

    let mut last_error = None;
    for port in candidates {
        match open_forward(settings, port) {
            Ok(()) => return write_state(&settings.with_port(port)?, timeout),
            Err(error) => last_error = Some(error),
        }
    }

    if started {
        let _ = run_ssh(&exit_args(settings), true);
        let _ = std::fs::remove_file(&settings.control_path);
    }
    Err(last_error.unwrap_or(BastionError::NotReady))
}

async fn start_master(settings: &Settings, timeout: u64) -> Result<(), BastionError> {
    // A socket left behind by a master that died without cleanup makes OpenSSH
    // fall back to a plain forwarder ("already exists, disabling multiplexing"),
    // so a new master is never created and the tunnel never comes up.
    let _ = std::fs::remove_file(&settings.control_path);

    let status = run_ssh(&start_args(settings, timeout), false)?;
    if !status.success() {
        return Err(BastionError::StartFailed(status.code().unwrap_or(1)));
    }

    for _ in 0..40 {
        if master_running(settings) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(BastionError::NotReady)
}

/// Ask the running master to open the SOCKS listener on `port`.
pub fn open_forward(settings: &Settings, port: u16) -> Result<(), BastionError> {
    let status = run_ssh(&forward_args(settings, port), false)?;
    if status.success() {
        Ok(())
    } else {
        Err(BastionError::ForwardFailed(status.code().unwrap_or(1)))
    }
}

/// A free loopback port. The listener is dropped immediately, so this is a
/// hint: `ssh` may still race another process for it, which the caller retries.
pub fn free_port() -> Result<u16, BastionError> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| BastionError::State(format!("could not pick a local port: {error}")))?;
    listener
        .local_addr()
        .map(|address| address.port())
        .map_err(|error| BastionError::State(format!("could not pick a local port: {error}")))
}

/// Whether something (not necessarily mwc) is listening on the loopback port.
pub fn port_in_use(port: u16) -> bool {
    match std::net::TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => {
            drop(listener);
            false
        }
        Err(_) => true,
    }
}

pub fn start_args(settings: &Settings, timeout: u64) -> Vec<String> {
    let timeout = timeout.clamp(1, MAX_TIMEOUT);
    vec![
        "-f".to_string(),
        "-n".to_string(),
        "-M".to_string(),
        "-S".to_string(),
        settings.control_path.to_string_lossy().into_owned(),
        "-o".to_string(),
        "ExitOnForwardFailure=yes".to_string(),
        settings.target(),
        "sleep".to_string(),
        timeout.to_string(),
    ]
}

/// Add the SOCKS listener to an already running master.
pub fn forward_args(settings: &Settings, port: u16) -> Vec<String> {
    vec![
        "-S".to_string(),
        settings.control_path.to_string_lossy().into_owned(),
        "-O".to_string(),
        "forward".to_string(),
        "-D".to_string(),
        format!("127.0.0.1:{port}"),
        settings.target(),
    ]
}

pub fn check_args(settings: &Settings) -> Vec<String> {
    vec![
        "-S".to_string(),
        settings.control_path.to_string_lossy().into_owned(),
        "-O".to_string(),
        "check".to_string(),
        settings.target(),
    ]
}

pub fn exit_args(settings: &Settings) -> Vec<String> {
    vec![
        "-S".to_string(),
        settings.control_path.to_string_lossy().into_owned(),
        "-O".to_string(),
        "exit".to_string(),
        settings.target(),
    ]
}

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "capture is the one mode switch: capture output versus attach the terminal"
)]
pub fn run_ssh(args: &[String], capture: bool) -> Result<ExitStatus, BastionError> {
    let binary = ssh_binary();
    let mut command = Command::new(&binary);
    command.args(args);
    let result = if capture {
        command.output().map(|output| output.status)
    } else {
        // The ControlMaster daemonizes and keeps inherited descriptors. Route
        // stdout to /dev/null so a piped `mwc` command (e.g. `mwc node list |
        // head`) does not wait for the tunnel to expire. Stderr stays attached
        // for password and MFA prompts.
        command.stdout(Stdio::null());
        command.status()
    };
    result.map_err(|error| BastionError::Spawn {
        binary,
        message: error.to_string(),
    })
}

pub fn master_running(settings: &Settings) -> bool {
    run_ssh(&check_args(settings), true).is_ok_and(|status| status.success())
}

#[derive(Debug)]
pub struct State {
    pub host: String,
    pub user: String,
    pub port: u16,
    pub started_at: u64,
    pub expires_at: u64,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

pub fn write_state(settings: &Settings, timeout: u64) -> Result<State, BastionError> {
    use std::io::Write;

    let now = now();
    let state = State {
        host: settings.host.clone(),
        user: settings.user.clone(),
        port: settings.port,
        started_at: now,
        expires_at: now + timeout,
    };
    let path = state_path(&settings.home, &settings.host, &settings.user);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| BastionError::State(error.to_string()))?;
    }
    let contents = serde_json::to_vec_pretty(&json!({
        "host": state.host,
        "user": state.user,
        "port": state.port,
        "started_at": state.started_at,
        "expires_at": state.expires_at,
    }))
    .map_err(|error| BastionError::State(error.to_string()))?;
    // Write next to the target and rename, so concurrent invocations never
    // observe a half-written state file.
    let temporary = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let write = (|| -> std::io::Result<()> {
        let mut file = options.open(&temporary)?;
        file.write_all(&contents)?;
        file.sync_all()
    })();
    if let Err(error) = write {
        let _ = std::fs::remove_file(&temporary);
        return Err(BastionError::State(format!(
            "{}: {error}",
            temporary.display()
        )));
    }
    if let Err(error) = std::fs::rename(&temporary, &path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(BastionError::State(format!("{}: {error}", path.display())));
    }
    Ok(state)
}

/// One state file per bastion target, so two configs pointing at different
/// bastions do not overwrite each other's port.
pub fn state_path(home: &Path, host: &str, user: &str) -> PathBuf {
    home.join(HOME_CONF_DIR)
        .join(format!("bastion-{}.json", target_tag(host, user)))
}

fn legacy_state_path(home: &Path) -> PathBuf {
    home.join(HOME_CONF_DIR).join("bastion.json")
}

fn read_state_file(path: &Path) -> Option<State> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    Some(State {
        host: value.get("host")?.as_str()?.to_string(),
        user: value.get("user")?.as_str()?.to_string(),
        port: u16::try_from(value.get("port")?.as_u64()?).ok()?,
        started_at: value.get("started_at")?.as_u64()?,
        expires_at: value.get("expires_at")?.as_u64()?,
    })
}

pub fn read_state(home: &Path, host: &str, user: &str) -> Option<State> {
    let matches = |state: &State| state.host == host && state.user == user;
    read_state_file(&state_path(home, host, user))
        .filter(matches)
        .or_else(|| read_state_file(&legacy_state_path(home)).filter(matches))
}

pub fn remove_state(home: &Path, host: &str, user: &str) {
    let _ = std::fs::remove_file(state_path(home, host, user));
    // A state file written by an older mwc.
    if read_state_file(&legacy_state_path(home))
        .is_some_and(|state| state.host == host && state.user == user)
    {
        let _ = std::fs::remove_file(legacy_state_path(home));
    }
}

/// The host part of `chef_server_url`, for display.
pub fn chef_host(config: &Config) -> String {
    config
        .chef_server_url
        .as_deref()
        .and_then(|url| reqwest::Url::parse(url).ok())
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_default()
}

/// Prove the tunnel end to end with the unsigned health endpoint.
pub async fn probe_status(config: &Config, port: u16) -> Result<(), BastionError> {
    let base = config
        .chef_server_url
        .as_deref()
        .ok_or(BastionError::MissingServerUrl)?;
    let url = reqwest::Url::parse(base).map_err(|error| BastionError::Probe {
        step: "chef_server_url".to_string(),
        message: error.to_string(),
    })?;
    let host = url.host_str().ok_or_else(|| BastionError::Probe {
        step: "chef_server_url".to_string(),
        message: "no host".to_string(),
    })?;
    let authority = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    };
    let status_url = format!("{}://{authority}/_status", url.scheme());

    let _ = rustls::crypto::ring::default_provider().install_default();
    let proxy = reqwest::Proxy::all(format!("socks5h://127.0.0.1:{port}")).map_err(|error| {
        BastionError::Probe {
            step: "SOCKS proxy".to_string(),
            message: error.to_string(),
        }
    })?;
    let client = reqwest::Client::builder()
        .proxy(proxy)
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|error| BastionError::Probe {
            step: "HTTP client".to_string(),
            message: error.to_string(),
        })?;
    let response = client
        .get(&status_url)
        .send()
        .await
        .map_err(|error| BastionError::Probe {
            step: "_status".to_string(),
            message: error.to_string(),
        })?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(BastionError::Probe {
            step: "_status".to_string(),
            message: format!("HTTP {status}: {body}"),
        });
    }
    if !body.contains("pong") && !body.contains("status") {
        return Err(BastionError::Probe {
            step: "_status".to_string(),
            message: format!("unexpected body: {body}"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(knife: &[(&str, Value)]) -> Config {
        let mut config = Config::default();
        for (key, value) in knife {
            config.knife.insert((*key).to_string(), value.clone());
        }
        config
    }

    #[test]
    fn no_host_means_no_bastion() {
        assert!(Settings::from_config(&Config::default()).unwrap().is_none());
    }

    #[test]
    fn reads_settings_and_defaults() {
        let config = config(&[
            ("bastion_host", json!("bastion.example.net")),
            ("bastion_user", json!("alice")),
            ("bastion_network", json!("corp")),
        ]);
        let settings = Settings::from_config(&config).unwrap().unwrap();
        assert_eq!(settings.host, "bastion.example.net");
        assert_eq!(settings.user, "alice");
        assert_eq!(settings.network.as_deref(), Some("corp"));
        assert_eq!(settings.preferred_port, None);
        assert_eq!(settings.preferred_or_default(), DEFAULT_PORT);
        assert!(settings.control_path.to_string_lossy().ends_with(".sock"));
        assert!(
            settings.control_path.as_os_str().len() < 100,
            "{}",
            settings.control_path.display()
        );
        assert_eq!(settings.target(), "alice@bastion.example.net");
    }

    #[test]
    fn configured_port_is_optional_and_accepts_numbers_and_strings() {
        assert_eq!(configured_port(&Config::default()).unwrap(), None);

        let numeric = config(&[
            ("bastion_host", json!("bastion")),
            ("bastion_user", json!("alice")),
            ("bastion_local_port", json!(5555)),
        ]);
        assert_eq!(configured_port(&numeric).unwrap(), Some(5555));
        assert_eq!(
            Settings::from_config(&numeric)
                .unwrap()
                .unwrap()
                .preferred_port,
            Some(5555)
        );

        let text = config(&[("bastion_local_port", json!("6666"))]);
        assert_eq!(configured_port(&text).unwrap(), Some(6666));

        for invalid in [json!("abc"), json!(0), json!(70000)] {
            let config = config(&[("bastion_local_port", invalid.clone())]);
            assert!(
                matches!(configured_port(&config), Err(BastionError::InvalidPort(_))),
                "{invalid}"
            );
        }
    }

    #[test]
    fn with_port_changes_only_the_port() {
        let config = config(&[
            ("bastion_host", json!("bastion")),
            ("bastion_user", json!("alice")),
        ]);
        let settings = Settings::from_config(&config).unwrap().unwrap();
        let other = settings.with_port(51234).unwrap();
        assert_eq!(other.port, 51234);
        assert_eq!(other.control_path, settings.control_path);
        assert_eq!(other.host, settings.host);
        assert_eq!(other.user, settings.user);
        assert_eq!(other.preferred_port, settings.preferred_port);
    }

    #[test]
    fn sockets_and_state_are_keyed_by_target() {
        let one = config(&[
            ("bastion_host", json!("bastion-one")),
            ("bastion_user", json!("alice")),
        ]);
        let two = config(&[
            ("bastion_host", json!("bastion-two")),
            ("bastion_user", json!("alice")),
        ]);
        let one = Settings::from_config(&one).unwrap().unwrap();
        let two = Settings::from_config(&two).unwrap().unwrap();
        assert_ne!(one.control_path, two.control_path);
        assert_ne!(
            state_path(&one.home, &one.host, &one.user),
            state_path(&two.home, &two.host, &two.user)
        );
    }

    #[test]
    fn control_sockets_are_isolated_per_home_directory() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let first = control_path(dir.path(), "bastion", "alice").unwrap();
        let second = control_path(other.path(), "bastion", "alice").unwrap();
        assert_ne!(
            first, second,
            "a test HOME must not share /tmp sockets with the real one"
        );
        assert!(first.as_os_str().len() < 100, "{}", first.display());
    }

    #[test]
    fn free_port_is_bindable() {
        // `free_port` closes its probe listener before returning, so a test
        // running in parallel can be handed the same ephemeral port between
        // that close and this bind. Retry instead of failing the build.
        for _ in 0..20 {
            let port = free_port().unwrap();
            assert_ne!(port, 0);
            if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
                return;
            }
        }
        panic!("free_port never returned a bindable port in 20 attempts");
    }

    #[test]
    fn port_in_use_detects_a_bound_port() {
        // A parallel test can bind the released port between the drop and the
        // probe, so retry with a fresh port instead of failing the build.
        for _ in 0..20 {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            assert!(port_in_use(port));
            drop(listener);
            if !port_in_use(port) {
                return;
            }
        }
        panic!("port_in_use never reported a released port as free");
    }

    #[test]
    fn timeout_is_clamped_and_arguments_are_stable() {
        let config = config(&[
            ("bastion_host", json!("bastion")),
            ("bastion_user", json!("alice")),
            ("bastion_local_port", json!(4443)),
        ]);
        let settings = Settings::from_config(&config).unwrap().unwrap();
        let args = start_args(&settings, 99999);
        assert_eq!(args[0], "-f");
        assert!(!args.contains(&"-D".to_string()), "{args:?}");
        assert!(args.contains(&"ExitOnForwardFailure=yes".to_string()));
        assert!(args.contains(&"alice@bastion".to_string()));
        assert_eq!(args.last().unwrap(), &MAX_TIMEOUT.to_string());

        let forward = forward_args(&settings, 4443);
        assert!(forward.contains(&"-O".to_string()));
        assert!(forward.contains(&"forward".to_string()));
        assert!(forward.contains(&"127.0.0.1:4443".to_string()));
        assert!(forward.contains(&"alice@bastion".to_string()));
        assert!(check_args(&settings).contains(&"check".to_string()));
        assert!(exit_args(&settings).contains(&"exit".to_string()));
    }

    #[test]
    fn auto_start_and_timeout_read_config_values() {
        assert!(auto_start_enabled(&Config::default()));
        for value in [
            json!(false),
            json!("0"),
            json!("false"),
            json!("no"),
            json!("off"),
        ] {
            let config = config(&[("bastion_auto_start", value.clone())]);
            assert!(!auto_start_enabled(&config), "{value}");
        }
        for value in [json!(true), json!("1"), json!("yes"), json!("on")] {
            let config = config(&[("bastion_auto_start", value.clone())]);
            assert!(auto_start_enabled(&config), "{value}");
        }

        assert_eq!(configured_timeout(&Config::default()), DEFAULT_TIMEOUT);
        for (value, expected) in [
            (json!(60), 60),
            (json!("90"), 90),
            (json!(0), 1),
            (json!(99999), MAX_TIMEOUT),
            (json!("bad"), DEFAULT_TIMEOUT),
        ] {
            let config = config(&[("bastion_timeout", value.clone())]);
            assert_eq!(configured_timeout(&config), expected, "{value}");
        }
    }

    #[test]
    fn chef_host_handles_valid_and_invalid_urls() {
        assert_eq!(
            chef_host(&Config {
                chef_server_url: Some("https://chef.example:8443/organizations/e2e".into()),
                ..Config::default()
            }),
            "chef.example"
        );
        assert_eq!(chef_host(&Config::default()), "");
        assert_eq!(
            chef_host(&Config {
                chef_server_url: Some("not a url".into()),
                ..Config::default()
            }),
            ""
        );
    }

    #[test]
    fn start_args_clamp_a_zero_timeout_and_reject_bool_ports() {
        let settings_config = config(&[
            ("bastion_host", json!("bastion")),
            ("bastion_user", json!("alice")),
        ]);
        let settings = Settings::from_config(&settings_config).unwrap().unwrap();
        assert_eq!(start_args(&settings, 0).last().unwrap(), "1");

        let bool_port = config(&[
            ("bastion_host", json!("bastion")),
            ("bastion_user", json!("alice")),
            ("bastion_local_port", json!(true)),
        ]);
        assert!(matches!(
            Settings::from_config(&bool_port),
            Err(BastionError::InvalidPort(_))
        ));
    }

    static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[test]
    fn parse_port_handles_strings_and_invalid_values() {
        assert_eq!(parse_port(&json!("5555")).unwrap(), 5555);
        assert_eq!(parse_port(&json!(" 5555 ")).unwrap(), 5555);
        for invalid in [json!(true), json!("x"), json!(-1), json!(0), json!(65536)] {
            assert!(matches!(
                parse_port(&invalid),
                Err(BastionError::InvalidPort(_))
            ));
        }
        assert_eq!(configured_port(&Config::default()).unwrap(), None);
    }

    fn fake_ssh(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("ssh");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    #[tokio::test]
    async fn env_helpers_trim_and_ignore_empty_values() {
        let _guard = ENV_LOCK.lock().await;
        std::env::set_var("MWC_TEST_BASTION_ENV", "  value  ");
        assert_eq!(
            env_non_empty("MWC_TEST_BASTION_ENV").as_deref(),
            Some("value")
        );
        std::env::set_var("MWC_TEST_BASTION_ENV", "   ");
        assert!(env_non_empty("MWC_TEST_BASTION_ENV").is_none());
        std::env::remove_var("MWC_TEST_BASTION_ENV");

        std::env::set_var("MWC_SSH", "  custom-ssh  ");
        assert_eq!(ssh_binary(), "custom-ssh");
        std::env::set_var("MWC_SSH", "   ");
        assert_eq!(ssh_binary(), "ssh");
        std::env::remove_var("MWC_SSH");
    }

    #[tokio::test]
    async fn ensure_tunnel_reports_a_failed_ssh_without_retrying() {
        let _guard = ENV_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        let ssh = fake_ssh(
            dir.path(),
            &format!(
                "printf '%s\\n' \"$*\" >> {log:?}\nexit 7",
                log = log.display()
            ),
        );
        std::env::set_var("MWC_SSH", &ssh);

        let config = config(&[
            ("bastion_host", json!("bastion")),
            ("bastion_user", json!("alice")),
        ]);
        let mut settings = Settings::from_config(&config).unwrap().unwrap();
        settings.home = dir.path().to_path_buf();
        let error = ensure_tunnel(&settings, 1).await.unwrap_err();
        assert!(matches!(error, BastionError::StartFailed(7)), "{error}");
        let log = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            log.matches("-M ").count(),
            1,
            "auth must not be retried: {log}"
        );
        assert!(!log.contains("-O forward"), "{log}");
        std::env::remove_var("MWC_SSH");
    }

    #[tokio::test]
    async fn a_busy_preferred_port_uses_a_forward_on_the_same_master() {
        let _guard = ENV_LOCK.lock().await;
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let busy_port = busy.local_addr().unwrap().port();

        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("marker");
        let log = dir.path().join("log");
        let ssh = fake_ssh(
            dir.path(),
            &format!(
                "printf '%s\\n' \"$*\" >> {log:?}\ncase \"$*\" in\n  *\"-O check\"*) [ -f {marker:?} ] && exit 0 || exit 1 ;;\n  *\"-O exit\"*) rm -f {marker:?}; exit 0 ;;\n  *\"-O forward\"*)\n    for a in \"$@\"; do case \"$a\" in *\":{busy_port}\") exit 255 ;; esac; done\n    exit 0 ;;\nesac\ntouch {marker:?}\nexit 0",
                log = log.display(),
                marker = marker.display()
            ),
        );
        std::env::set_var("MWC_SSH", &ssh);

        let config = config(&[
            ("bastion_host", json!("bastion")),
            ("bastion_user", json!("alice")),
            ("bastion_local_port", json!(busy_port)),
        ]);
        let mut settings = Settings::from_config(&config).unwrap().unwrap();
        settings.home = dir.path().to_path_buf();

        let state = ensure_tunnel(&settings, 60).await.unwrap();
        assert_ne!(state.port, busy_port);
        let log = std::fs::read_to_string(&log).unwrap();
        assert_eq!(log.matches("-M ").count(), 1, "{log}");
        assert_eq!(log.matches("-O forward").count(), 2, "{log}");
        assert!(log.contains(&format!("-D 127.0.0.1:{busy_port}")), "{log}");
        assert!(
            log.contains(&format!("-D 127.0.0.1:{}", state.port)),
            "{log}"
        );
        std::env::remove_var("MWC_SSH");
    }

    #[tokio::test]
    async fn ensure_tunnel_writes_state_on_success_and_reuses_it() {
        let _guard = ENV_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("marker");
        let log = dir.path().join("log");
        let ssh = fake_ssh(
            dir.path(),
            &format!(
                "printf '%s\\n' \"$*\" >> {log:?}\ncase \"$*\" in\n  *\"-O check\"*) [ -f {marker:?} ] && exit 0 || exit 1 ;;\n  *\"-O exit\"*) rm -f {marker:?}; exit 0 ;;\nesac\ntouch {marker:?}\nexit 0",
                log = log.display(),
                marker = marker.display()
            ),
        );
        std::env::set_var("MWC_SSH", &ssh);

        let config = config(&[
            ("bastion_host", json!("bastion")),
            ("bastion_user", json!("alice")),
        ]);
        let mut settings = Settings::from_config(&config).unwrap().unwrap();
        settings.home = dir.path().to_path_buf();

        let state = ensure_tunnel(&settings, 60).await.unwrap();
        assert_ne!(state.port, 0);
        assert_eq!(state.host, "bastion");
        assert_eq!(
            read_state(dir.path(), "bastion", "alice").unwrap().port,
            state.port
        );
        assert_eq!(active_port(&settings), Some(state.port));

        let reused = ensure_tunnel(&settings, 60).await.unwrap();
        assert_eq!(reused.port, state.port);
        let log = std::fs::read_to_string(&log).unwrap();
        assert_eq!(log.matches("-O forward").count(), 1, "{log}");
        assert_eq!(log.matches("-D 127.0.0.1:").count(), 1, "{log}");
        std::env::remove_var("MWC_SSH");
    }

    #[tokio::test]
    async fn probe_requires_a_server_url() {
        assert!(matches!(
            probe_status(&Config::default(), 1).await,
            Err(BastionError::MissingServerUrl)
        ));
    }

    #[tokio::test]
    async fn probe_rejects_an_invalid_server_url() {
        let config = Config {
            chef_server_url: Some("not a url".into()),
            ..Config::default()
        };
        let error = probe_status(&config, 1).await.unwrap_err().to_string();
        assert!(error.contains("chef_server_url"), "{error}");
    }

    #[test]
    fn malformed_state_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = state_path(dir.path(), "bastion", "alice");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "not json").unwrap();
        assert!(read_state(dir.path(), "bastion", "alice").is_none());
        std::fs::write(&path, r#"{"host":"x"}"#).unwrap();
        assert!(read_state(dir.path(), "bastion", "alice").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn state_file_is_private() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let config = config(&[
            ("bastion_host", json!("bastion")),
            ("bastion_user", json!("alice")),
        ]);
        let mut settings = Settings::from_config(&config).unwrap().unwrap();
        settings.home = dir.path().to_path_buf();
        write_state(&settings, 60).unwrap();
        let mode = std::fs::metadata(state_path(dir.path(), "bastion", "alice"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn state_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(&[
            ("bastion_host", json!("bastion")),
            ("bastion_user", json!("alice")),
        ]);
        let mut settings = Settings::from_config(&config).unwrap().unwrap();
        settings.home = dir.path().to_path_buf();
        let written = write_state(&settings, 600).unwrap();
        let read = read_state(dir.path(), "bastion", "alice").unwrap();
        assert_eq!(read.host, written.host);
        assert_eq!(read.user, "alice");
        assert_eq!(read.port, written.port);
        remove_state(dir.path(), "bastion", "alice");
        assert!(read_state(dir.path(), "bastion", "alice").is_none());
    }
}
