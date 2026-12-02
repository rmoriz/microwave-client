//! Configuration file discovery and the final resolution order.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::credentials::load_credentials;
use super::knife_rb::{apply, eval_file};
use super::{Config, ConfigError, Locations, Overrides};

const SIGNING_VERSION: &str = "1.3";

impl Config {
    /// Resolve the effective configuration for one invocation.
    pub fn resolve(locations: &Locations, overrides: &Overrides) -> Result<Self, ConfigError> {
        if overrides.local_mode {
            return Err(ConfigError::Unsupported(
                "local mode (-z) is not supported in this build".to_string(),
            ));
        }

        let mut config = Config::default();

        if let Some(credentials) = load_credentials(locations, overrides.profile.as_deref())? {
            credentials.apply_to(&mut config)?;
        }

        let config_file = match &overrides.config_file {
            Some(path) => {
                if !path.is_file() {
                    return Err(ConfigError::ConfigFileMissing { path: path.clone() });
                }
                Some(path.clone())
            }
            None => discover_config_file(locations),
        };

        if let Some(path) = &config_file {
            let map = eval_file(path)?;
            // knife expands a relative client_key against the directory of the
            // config file that set it, not the working directory.
            apply(
                &map,
                path.parent().unwrap_or_else(|| Path::new(".")),
                &mut config,
            )?;
            config.config_file = Some(path.clone());
        }

        if let Some(directory) = &config.config_d_dir {
            for path in dot_d_files(directory)? {
                let map = eval_file(&path)?;
                apply(
                    &map,
                    path.parent().unwrap_or_else(|| Path::new(".")),
                    &mut config,
                )?;
            }
        }

        // mwc-specific TOML: the home file is the global fallback, then every
        // project file from the outermost ancestor down to the working
        // directory, so the nearest file wins per key.
        let home_toml = locations.home.join(".microwave/client.toml");
        let project_tomls = project_client_tomls(locations);
        if home_toml.is_file() && !project_tomls.contains(&home_toml) {
            super::client_toml::load(&home_toml, &mut config)?;
        }
        for project_toml in project_tomls {
            super::client_toml::load(&project_toml, &mut config)?;
        }

        let mut overrides_map = std::collections::BTreeMap::new();
        if let Some(url) = &overrides.server_url {
            overrides_map.insert("chef_server_url".to_string(), Value::String(url.clone()));
        }
        if let Some(name) = &overrides.node_name {
            overrides_map.insert("node_name".to_string(), Value::String(name.clone()));
        }
        if let Some(key) = &overrides.client_key {
            overrides_map.insert(
                "client_key".to_string(),
                Value::String(key.to_string_lossy().into_owned()),
            );
        }
        for (key, value) in &overrides.config_options {
            overrides_map.insert(key.clone(), value.clone());
        }
        if !overrides_map.is_empty() {
            apply(&overrides_map, &locations.cwd, &mut config)?;
        }

        if config.editor.is_none() {
            if let Some(editor) = config.knife.get("editor").and_then(Value::as_str) {
                config.editor = Some(editor.to_string());
            }
        }

        if config.node_name.is_none() {
            config.node_name = Some(login_name());
        }

        if config.client_key.is_none() && config.client_key_contents.is_none() {
            config.client_key = find_default_key(&config, locations);
        }

        if config.authentication_protocol_version != SIGNING_VERSION {
            return Err(ConfigError::Unsupported(format!(
                "authentication_protocol_version {:?} is not supported; only {:?} is implemented",
                config.authentication_protocol_version, SIGNING_VERSION
            )));
        }

        Ok(config)
    }
}

fn project_client_tomls(locations: &Locations) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = locations
        .cwd
        .ancestors()
        .map(|ancestor| ancestor.join(".microwave/client.toml"))
        .filter(|path| path.is_file())
        .collect();
    files.reverse();
    files
}

fn discover_config_file(locations: &Locations) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(knife_home) = &locations.knife_home {
        candidates.push(knife_home.join("config.rb"));
        candidates.push(knife_home.join("knife.rb"));
    }
    candidates.push(locations.cwd.join("config.rb"));
    candidates.push(locations.cwd.join("knife.rb"));
    for ancestor in locations.cwd.ancestors() {
        candidates.push(ancestor.join(".chef/config.rb"));
        candidates.push(ancestor.join(".chef/knife.rb"));
    }
    candidates.push(locations.home.join(".chef/config.rb"));
    candidates.push(locations.home.join(".chef/knife.rb"));
    candidates.into_iter().find(|path| path.is_file())
}

fn dot_d_files(directory: &Path) -> Result<Vec<PathBuf>, ConfigError> {
    let mut files = Vec::new();
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(files),
        Err(source) => {
            return Err(ConfigError::Io {
                path: directory.to_path_buf(),
                source,
            })
        }
    };
    for entry in entries {
        let entry = entry.map_err(|source| ConfigError::Io {
            path: directory.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if path.extension().is_some_and(|extension| extension == "rb") && path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

fn login_name() -> String {
    ["USER", "LOGNAME", "USERNAME"]
        .iter()
        .find_map(|name| std::env::var(name).ok())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

fn find_default_key(config: &Config, locations: &Locations) -> Option<PathBuf> {
    let node_name = config.node_name.as_deref().unwrap_or_default();
    let mut directories = Vec::new();
    if let Some(config_file) = &config.config_file {
        if let Some(parent) = config_file.parent() {
            directories.push(parent.to_path_buf());
        }
    }
    directories.push(locations.home.join(".chef"));

    for directory in directories {
        for name in [format!("{node_name}.pem"), "user.pem".to_string()] {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
