//! Cookbook download.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::CookbookError;
use microwave_client_api::ApiClient;

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub download_directory: PathBuf,
    pub latest: bool,
    pub force: bool,
}

/// Download one cookbook version and return the directory it was written to.
pub async fn run(
    api: &ApiClient,
    name: &str,
    version: Option<String>,
    options: &DownloadOptions,
) -> Result<PathBuf, CookbookError> {
    let version = match version {
        Some(version) => version,
        None => choose_version(api, name, options.latest).await?,
    };

    let manifest = api
        .get_json(&format!("cookbooks/{name}/{version}"))
        .await
        .map_err(|error| CookbookError::Invalid {
            path: PathBuf::from("."),
            message: format!("could not load cookbook {name} {version}: {error}"),
        })?;

    if !safe_component(name) || !safe_component(&version) {
        return Err(CookbookError::Invalid {
            path: PathBuf::from("."),
            message: format!("unsafe cookbook name or version {name:?} {version:?}"),
        });
    }
    let directory = options.download_directory.join(format!("{name}-{version}"));
    if directory.exists() {
        if options.force {
            std::fs::remove_dir_all(&directory).map_err(|source| CookbookError::Io {
                path: directory.clone(),
                source,
            })?;
        } else {
            return Err(CookbookError::Invalid {
                path: directory,
                message: "directory exists, use --force to overwrite".to_string(),
            });
        }
    }
    std::fs::create_dir_all(&directory).map_err(|source| CookbookError::Io {
        path: directory.clone(),
        source,
    })?;

    let files = manifest
        .get("all_files")
        .or_else(|| manifest.get("root_files"))
        .and_then(Value::as_array);
    let Some(files) = files else {
        return Err(CookbookError::Invalid {
            path: PathBuf::from("."),
            message: format!("cookbook {name} {version} has no files"),
        });
    };

    for file in files {
        let path =
            file.get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| CookbookError::Invalid {
                    path: PathBuf::from("."),
                    message: "manifest entry has no path".to_string(),
                })?;
        let url =
            file.get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| CookbookError::Invalid {
                    path: PathBuf::from("."),
                    message: format!("manifest entry {path:?} has no url"),
                })?;
        let relative = safe_relative_path(path).ok_or_else(|| CookbookError::Invalid {
            path: PathBuf::from("."),
            message: format!("refusing unsafe manifest path {path:?}"),
        })?;
        let destination = directory.join(relative);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|source| CookbookError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        api.stream_to(url, &destination)
            .await
            .map_err(|error| CookbookError::Invalid {
                path: destination.clone(),
                message: format!("download failed: {error}"),
            })?;
    }

    Ok(directory)
}

async fn choose_version(
    api: &ApiClient,
    name: &str,
    latest: bool,
) -> Result<String, CookbookError> {
    let response = api
        .get_json(&format!("cookbooks/{name}"))
        .await
        .map_err(|error| CookbookError::Invalid {
            path: PathBuf::from("."),
            message: format!("could not list versions of {name}: {error}"),
        })?;
    let versions = versions_of(&response, name);
    if versions.is_empty() {
        return Err(CookbookError::Invalid {
            path: PathBuf::from("."),
            message: format!("no versions of cookbook {name} found"),
        });
    }
    if versions.len() == 1 {
        return Ok(versions[0].clone());
    }
    if latest {
        return versions
            .into_iter()
            .max_by(|left, right| compare_versions(left, right))
            .ok_or_else(|| CookbookError::Invalid {
                path: PathBuf::from("."),
                message: format!("no versions of cookbook {name} found"),
            });
    }
    Err(CookbookError::Invalid {
        path: PathBuf::from("."),
        message: format!(
            "cookbook {name} has several versions ({}); pass a version or --latest",
            versions.join(", ")
        ),
    })
}

pub fn versions_of(response: &Value, name: &str) -> Vec<String> {
    response
        .get(name)
        .and_then(|entry| entry.get("versions"))
        .and_then(Value::as_array)
        .map(|versions| {
            versions
                .iter()
                .filter_map(|version| version.get("version").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    parse_version(left).cmp(&parse_version(right))
}

fn parse_version(version: &str) -> [u64; 3] {
    let mut padded = [0u64; 3];
    for (index, part) in version.split('.').take(3).enumerate() {
        padded[index] = part.parse().unwrap_or(0);
    }
    padded
}

fn safe_component(value: &str) -> bool {
    !value.is_empty()
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
        && value != "."
        && value != ".."
}

fn safe_relative_path(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    let mut safe = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => safe.push(part),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) | Component::ParentDir => return None,
        }
    }
    if safe.as_os_str().is_empty() {
        None
    } else {
        Some(safe)
    }
}

pub fn directory_exists(path: &Path) -> bool {
    path.exists()
}
