//! `metadata.json` loading and validation.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::CookbookError;

#[derive(Debug)]
pub struct Metadata {
    pub raw: Value,
    pub name: String,
    pub version: String,
    pub dependencies: BTreeMap<String, String>,
}

/// Load and validate a cookbook's `metadata.json`.
pub fn load(directory: &Path) -> Result<Metadata, CookbookError> {
    let path = directory.join("metadata.json");
    if !path.is_file() {
        return Err(CookbookError::MissingMetadata {
            path: directory.to_path_buf(),
        });
    }
    let text = std::fs::read_to_string(&path).map_err(|source| CookbookError::Io {
        path: path.clone(),
        source,
    })?;
    let raw: Value =
        serde_json::from_str(&text).map_err(|error| CookbookError::InvalidMetadata {
            path: path.clone(),
            message: error.to_string(),
        })?;
    let object = raw
        .as_object()
        .ok_or_else(|| CookbookError::InvalidMetadata {
            path: path.clone(),
            message: "expected a JSON object".to_string(),
        })?;

    let name = match object.get("name") {
        Some(Value::String(name)) if !name.is_empty() => name.clone(),
        Some(Value::String(_)) | None => directory
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .ok_or_else(|| CookbookError::InvalidMetadata {
                path: path.clone(),
                message: "name is missing and the directory has no usable name".to_string(),
            })?,
        Some(_) => {
            return Err(CookbookError::InvalidMetadata {
                path: path.clone(),
                message: "name must be a string".to_string(),
            })
        }
    };
    if !name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.'))
    {
        return Err(CookbookError::InvalidMetadata {
            path: path.clone(),
            message: format!("name {name:?} contains unsupported characters"),
        });
    }

    let version = match object.get("version") {
        Some(Value::String(version)) => version.clone(),
        _ => {
            return Err(CookbookError::InvalidMetadata {
                path: path.clone(),
                message: "version is missing".to_string(),
            })
        }
    };
    if !valid_version(&version) {
        return Err(CookbookError::InvalidMetadata {
            path: path.clone(),
            message: format!("version {version:?} is not x.y or x.y.z"),
        });
    }

    let mut dependencies = BTreeMap::new();
    match object.get("dependencies") {
        None => {}
        Some(Value::Object(dependencies_value)) => {
            for (dependency, constraint) in dependencies_value {
                let constraint = match constraint {
                    Value::String(constraint) => constraint.clone(),
                    Value::Null => ">= 0.0.0".to_string(),
                    _ => {
                        return Err(CookbookError::InvalidMetadata {
                            path: path.clone(),
                            message: format!(
                                "dependency {dependency:?} has a non-string constraint"
                            ),
                        })
                    }
                };
                dependencies.insert(dependency.clone(), constraint);
            }
        }
        Some(_) => {
            return Err(CookbookError::InvalidMetadata {
                path: path.clone(),
                message: "dependencies must be an object".to_string(),
            })
        }
    }

    Ok(Metadata {
        raw,
        name,
        version,
        dependencies,
    })
}

/// Validate a metadata path that lives inside a cookbook.
pub fn validate_path(root: &Path, path: &Path) -> Result<(), CookbookError> {
    if path.starts_with(root) {
        Ok(())
    } else {
        Err(CookbookError::Invalid {
            path: PathBuf::from(path),
            message: "path escapes the cookbook directory".to_string(),
        })
    }
}

fn valid_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    (1..=3).contains(&parts.len())
        && parts.iter().all(|part| {
            !part.is_empty() && part.chars().all(|character| character.is_ascii_digit())
        })
}
