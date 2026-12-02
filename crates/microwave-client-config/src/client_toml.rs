//! mwc-specific TOML configuration.
//!
//! Files live at `~/.microwave/client.toml` and at every ancestor
//! `<dir>/.microwave/client.toml` from the working directory upwards. All of
//! them are layered from the outermost directory inwards, so the nearest file
//! wins per key; project files win over the home file, both win over `knife.rb`
//! and the credentials profile, and CLI flags still win over everything.
//!
//! The TOML mirrors the config keys, with two convenience tables:
//! `[knife]` (same as `knife[...]` in knife.rb), `[bastion]` (mapped to the
//! `knife[:bastion_*]` keys) and `[http]` (proxy keys).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use super::knife_rb;
use super::{Config, ConfigError};

/// Load and apply one `client.toml`.
pub fn load(path: &Path, config: &mut Config) -> Result<(), ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let table = toml::from_str::<toml::Table>(&text).map_err(|error| ConfigError::Toml {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;

    let mut flat = BTreeMap::new();
    flatten(&table, &mut flat);
    let base = path
        .parent()
        .and_then(|microwave| microwave.parent())
        .unwrap_or_else(|| path.parent().unwrap_or_else(|| Path::new(".")));
    resolve_paths(&mut flat, base);
    knife_rb::apply(&flat, base, config)
}

fn resolve_paths(flat: &mut BTreeMap<String, Value>, base: &Path) {
    for key in ["client_key", "trusted_certs_dir", "config_d_dir"] {
        if let Some(Value::String(value)) = flat.get_mut(key) {
            let path = Path::new(value);
            if path.is_relative() {
                *value = base.join(path).to_string_lossy().into_owned();
            }
        }
    }
    if let Some(Value::String(value)) = flat.get_mut("cookbook_path") {
        let path = Path::new(value);
        if path.is_relative() {
            *value = base.join(path).to_string_lossy().into_owned();
        }
    }
    if let Some(Value::Array(values)) = flat.get_mut("cookbook_path") {
        for value in values {
            if let Value::String(text) = value {
                let path = Path::new(text);
                if path.is_relative() {
                    *text = base.join(path).to_string_lossy().into_owned();
                }
            }
        }
    }
}

fn flatten(table: &toml::Table, out: &mut BTreeMap<String, Value>) {
    for (key, value) in table {
        match (key.as_str(), value) {
            ("knife", toml::Value::Table(nested)) => {
                for (nested_key, nested_value) in nested {
                    out.insert(format!("knife.{nested_key}"), toml_to_json(nested_value));
                }
            }
            ("bastion", toml::Value::Table(nested)) => {
                for (nested_key, nested_value) in nested {
                    let name = match nested_key.as_str() {
                        "auto_start" => "bastion_auto_start".to_string(),
                        "timeout" => "bastion_timeout".to_string(),
                        other => format!("bastion_{other}"),
                    };
                    out.insert(format!("knife.{name}"), toml_to_json(nested_value));
                }
            }
            ("http", toml::Value::Table(nested)) => {
                for (nested_key, nested_value) in nested {
                    out.insert(nested_key.clone(), toml_to_json(nested_value));
                }
            }
            (_, value) => {
                out.insert(key.clone(), toml_to_json(value));
            }
        }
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
