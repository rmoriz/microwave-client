//! Effective workstation configuration.

pub mod client_toml;
pub mod credentials;
pub mod discovery;
pub mod knife_rb;

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::Value;

/// Where TLS certificate verification is configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SslVerifyMode {
    #[default]
    VerifyPeer,
    VerifyNone,
}

/// The inputs the configuration resolver reads from the process environment.
#[derive(Debug, Clone)]
pub struct Locations {
    pub home: PathBuf,
    pub cwd: PathBuf,
    pub knife_home: Option<PathBuf>,
    pub credentials_file: Option<PathBuf>,
    pub profile: Option<String>,
}

impl Locations {
    /// Build locations from the current process environment.
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let knife_home = std::env::var_os("KNIFE_HOME").map(PathBuf::from);
        let credentials_file = std::env::var_os("CHEF_CREDENTIALS_FILE").map(PathBuf::from);
        let profile = std::env::var("CHEF_PROFILE").ok();
        Self {
            home,
            cwd,
            knife_home,
            credentials_file,
            profile,
        }
    }
}

/// Command-line overrides that win over every configuration source.
#[derive(Debug, Clone, Default)]
pub struct Overrides {
    pub config_file: Option<PathBuf>,
    pub profile: Option<String>,
    pub server_url: Option<String>,
    pub node_name: Option<String>,
    pub client_key: Option<PathBuf>,
    pub config_options: Vec<(String, Value)>,
    pub environment: Option<String>,
    pub local_mode: bool,
}

/// The effective configuration for one invocation.
#[derive(Debug, Clone)]
pub struct Config {
    pub node_name: Option<String>,
    pub client_key: Option<PathBuf>,
    pub client_key_contents: Option<String>,
    pub chef_server_url: Option<String>,
    pub cookbook_path: Vec<PathBuf>,
    pub ssl_verify_mode: SslVerifyMode,
    pub verify_api_cert: bool,
    pub trusted_certs_dir: Option<PathBuf>,
    pub editor: Option<String>,
    pub authentication_protocol_version: String,
    pub api_version: String,
    pub profile: Option<String>,
    pub config_file: Option<PathBuf>,
    pub credentials_file: Option<PathBuf>,
    pub config_d_dir: Option<PathBuf>,
    pub knife: BTreeMap<String, Value>,
    pub extra: BTreeMap<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            node_name: None,
            client_key: None,
            client_key_contents: None,
            chef_server_url: None,
            cookbook_path: Vec::new(),
            ssl_verify_mode: SslVerifyMode::VerifyPeer,
            verify_api_cert: false,
            trusted_certs_dir: None,
            editor: None,
            authentication_protocol_version: "1.3".to_string(),
            api_version: "2".to_string(),
            profile: None,
            config_file: None,
            credentials_file: None,
            config_d_dir: None,
            knife: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }
}

impl Config {
    /// The Chef Infra Server root URL, without an organization path.
    ///
    /// An explicit `chef_server_root` (from `knife[:chef_server_root]` or a
    /// top-level assignment) wins over deriving the root from
    /// `chef_server_url`. An empty string counts as not configured.
    pub fn chef_server_root(&self) -> Result<String, ConfigError> {
        for value in [
            self.knife.get("chef_server_root"),
            self.extra.get("chef_server_root"),
        ]
        .into_iter()
        .flatten()
        {
            let root = value.as_str().ok_or_else(|| ConfigError::InvalidValue {
                key: "chef_server_root".to_string(),
                message: "expected a string".to_string(),
            })?;
            if !root.is_empty() {
                return Ok(root.to_string());
            }
        }

        let url = self.chef_server_url.as_deref().ok_or_else(|| {
            ConfigError::Unsupported("chef_server_url is not configured".to_string())
        })?;
        let root = match url.rfind("/organizations/") {
            Some(index) => &url[..index],
            None => url,
        };
        Ok(root.strip_suffix('/').unwrap_or(root).to_string())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("could not read {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("could not parse credentials file {path}: {message}")]
    Toml { path: PathBuf, message: String },
    #[error("credentials file {path} does not exist")]
    CredentialsFileMissing { path: PathBuf },
    #[error("configuration file {path} does not exist")]
    ConfigFileMissing { path: PathBuf },
    #[error("profile {profile:?} does not exist; add it to {path}")]
    UnknownProfile { profile: String, path: PathBuf },
    #[error(
        "do not specify both client_name and node_name in the credentials profile (prefer client_name)"
    )]
    BothClientAndNodeName,
    #[error("unsupported configuration: {0}")]
    Unsupported(String),
    #[error("{path}:{line}: {message}")]
    UnsupportedRuby {
        path: PathBuf,
        line: usize,
        message: String,
    },
    #[error("invalid value for {key}: {message}")]
    InvalidValue { key: String, message: String },
}
