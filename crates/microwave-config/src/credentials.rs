//! `~/.chef/credentials` TOML profiles.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Config, ConfigError, Locations, SslVerifyMode};

/// One resolved credentials profile.
#[derive(Debug, Clone)]
pub struct Credentials {
    pub profile: String,
    pub path: PathBuf,
    pub home_chef: PathBuf,
    pub values: BTreeMap<String, Value>,
}

/// Parse a credentials TOML file into a table.
pub fn parse_file(path: &Path) -> Result<toml::Table, ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    toml::from_str::<toml::Table>(&text).map_err(|error| ConfigError::Toml {
        path: path.to_path_buf(),
        message: error.to_string(),
    })
}

/// The active profile: `--profile`, then `$CHEF_PROFILE`, then `~/.chef/context`, then `default`.
pub fn active_profile(
    locations: &Locations,
    profile_override: Option<&str>,
) -> Result<String, ConfigError> {
    if let Some(profile) = profile_override {
        return Ok(profile.to_string());
    }
    if let Some(profile) = &locations.profile {
        return Ok(profile.clone());
    }
    let context = locations.home.join(".chef/context");
    match std::fs::read_to_string(&context) {
        Ok(profile) => {
            let profile = profile.trim();
            if profile.is_empty() {
                Ok("default".to_string())
            } else {
                Ok(profile.to_string())
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok("default".to_string()),
        Err(source) => Err(ConfigError::Io {
            path: context,
            source,
        }),
    }
}

/// Load the active credentials profile. `None` means no credentials file exists.
pub fn load_credentials(
    locations: &Locations,
    profile_override: Option<&str>,
) -> Result<Option<Credentials>, ConfigError> {
    let path = match &locations.credentials_file {
        Some(path) => {
            if !path.is_file() {
                return Err(ConfigError::CredentialsFileMissing { path: path.clone() });
            }
            path.clone()
        }
        None => locations.home.join(".chef/credentials"),
    };

    if !path.is_file() {
        return Ok(None);
    }

    let profile = active_profile(locations, profile_override)?;
    let table = parse_file(&path)?;
    let Some(profile_table) = table.get(&profile) else {
        if profile == "default" {
            return Ok(None);
        }
        return Err(ConfigError::UnknownProfile { profile, path });
    };

    let mut values = BTreeMap::new();
    if let Some(table) = profile_table.as_table() {
        for (key, value) in table {
            values.insert(key.clone(), toml_to_json(value));
        }
    }

    Ok(Some(Credentials {
        profile,
        path,
        home_chef: locations.home.join(".chef"),
        values,
    }))
}

impl Credentials {
    /// Apply this profile onto a configuration.
    pub fn apply_to(&self, config: &mut Config) -> Result<(), ConfigError> {
        if self.values.contains_key("client_name") && self.values.contains_key("node_name") {
            return Err(ConfigError::BothClientAndNodeName);
        }

        for (key, value) in &self.values {
            match key.as_str() {
                "client_name" | "node_name" => {
                    config.node_name = Some(expect_string(key, value)?.to_string());
                }
                "client_key" => apply_key(
                    value,
                    &mut config.client_key,
                    &mut config.client_key_contents,
                    &self.home_chef,
                )?,
                "chef_server_url" => {
                    config.chef_server_url = Some(expect_string(key, value)?.to_string());
                }
                "cookbook_path" => {
                    config.cookbook_path = expect_string_or_array(key, value)?
                        .into_iter()
                        .map(PathBuf::from)
                        .collect();
                }
                "ssl_verify_mode" => {
                    config.ssl_verify_mode = parse_ssl_verify_mode(expect_string(key, value)?)?;
                }
                "verify_api_cert" => {
                    config.verify_api_cert =
                        value.as_bool().ok_or_else(|| ConfigError::InvalidValue {
                            key: key.clone(),
                            message: "expected true or false".into(),
                        })?;
                }
                "trusted_certs_dir" => {
                    config.trusted_certs_dir = Some(PathBuf::from(expect_string(key, value)?));
                }
                "editor" => config.editor = Some(expect_string(key, value)?.to_string()),
                "authentication_protocol_version" => {
                    config.authentication_protocol_version = expect_string(key, value)?.to_string();
                }
                "api_version" => config.api_version = scalar_to_string(key, value)?,
                "config_d_dir" => {
                    config.config_d_dir = Some(PathBuf::from(expect_string(key, value)?));
                }
                "knife" => {
                    let table = value.as_object().ok_or_else(|| ConfigError::InvalidValue {
                        key: key.clone(),
                        message: "expected a table".into(),
                    })?;
                    for (name, setting) in table {
                        config.knife.insert(name.clone(), setting.clone());
                    }
                }
                _ => {
                    config.extra.insert(key.clone(), value.clone());
                }
            }
        }

        config.profile = Some(self.profile.clone());
        config.credentials_file = Some(self.path.clone());
        Ok(())
    }
}

fn apply_key(
    value: &Value,
    path: &mut Option<PathBuf>,
    contents: &mut Option<String>,
    home_chef: &Path,
) -> Result<(), ConfigError> {
    let key = expect_string("client_key", value)?;
    if key.starts_with("-----BEGIN") {
        *contents = Some(key.to_string());
        *path = None;
    } else {
        let key_path = PathBuf::from(key);
        *path = Some(if key_path.is_absolute() {
            key_path
        } else {
            home_chef.join(key_path)
        });
        *contents = None;
    }
    Ok(())
}

fn expect_string<'a>(key: &str, value: &'a Value) -> Result<&'a str, ConfigError> {
    value.as_str().ok_or_else(|| ConfigError::InvalidValue {
        key: key.to_string(),
        message: "expected a string".into(),
    })
}

fn scalar_to_string(key: &str, value: &Value) -> Result<String, ConfigError> {
    match value {
        Value::String(value) => Ok(value.clone()),
        Value::Number(value) => Ok(value.to_string()),
        _ => Err(ConfigError::InvalidValue {
            key: key.to_string(),
            message: "expected a string or number".into(),
        }),
    }
}

fn expect_string_or_array(key: &str, value: &Value) -> Result<Vec<String>, ConfigError> {
    match value {
        Value::String(value) => Ok(vec![value.clone()]),
        Value::Array(values) => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| ConfigError::InvalidValue {
                        key: key.to_string(),
                        message: "expected an array of strings".into(),
                    })
            })
            .collect(),
        _ => Err(ConfigError::InvalidValue {
            key: key.to_string(),
            message: "expected a string or an array of strings".into(),
        }),
    }
}

fn parse_ssl_verify_mode(value: &str) -> Result<SslVerifyMode, ConfigError> {
    match value.trim_start_matches(':') {
        "verify_peer" => Ok(SslVerifyMode::VerifyPeer),
        "verify_none" => Ok(SslVerifyMode::VerifyNone),
        other => Err(ConfigError::InvalidValue {
            key: "ssl_verify_mode".into(),
            message: format!("unknown mode {other:?}"),
        }),
    }
}

fn toml_to_json(value: &toml::Value) -> Value {
    match value {
        toml::Value::String(value) => Value::String(value.clone()),
        toml::Value::Integer(value) => Value::Number((*value).into()),
        toml::Value::Float(value) => serde_json::Number::from_f64(*value)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        toml::Value::Boolean(value) => Value::Bool(*value),
        toml::Value::Datetime(value) => Value::String(value.to_string()),
        toml::Value::Array(values) => Value::Array(values.iter().map(toml_to_json).collect()),
        toml::Value::Table(table) => Value::Object(
            table
                .iter()
                .map(|(key, value)| (key.clone(), toml_to_json(value)))
                .collect(),
        ),
    }
}
