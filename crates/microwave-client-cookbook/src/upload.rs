//! Cookbook upload: sandbox, dependency check and manifest PUT.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use futures_util::stream::{self, StreamExt, TryStreamExt};
use md5::{Digest, Md5};
use serde_json::{json, Value};

use crate::manifest::{build as build_manifest, Manifest};
use crate::metadata::{load as load_metadata, Metadata};
use crate::CookbookError;
use microwave_client_api::ApiClient;

#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per upload flag; an enum per flag would not make the call sites clearer"
)]
#[derive(Debug, Clone)]
pub struct UploadOptions {
    pub cookbook_paths: Vec<PathBuf>,
    pub names: Vec<String>,
    pub all: bool,
    pub freeze: bool,
    pub force: bool,
    pub include_dependencies: bool,
    pub check_dependencies: bool,
    pub environment: Option<String>,
    pub concurrency: usize,
}

#[derive(Debug)]
struct Cookbook {
    directory: PathBuf,
    metadata: Metadata,
    manifest: Manifest,
}

pub async fn run(api: &ApiClient, options: &UploadOptions) -> Result<(), CookbookError> {
    let mut cookbooks = discover(options)?;
    if options.include_dependencies {
        include_dependencies(&mut cookbooks, &options.cookbook_paths)?;
    }
    if cookbooks.is_empty() {
        return Err(CookbookError::Invalid {
            path: PathBuf::from("."),
            message: "no cookbooks found to upload".to_string(),
        });
    }

    if options.check_dependencies {
        check_dependencies(api, &cookbooks).await?;
    }

    let mut checksums: BTreeMap<String, PathBuf> = BTreeMap::new();
    for cookbook in &cookbooks {
        for (checksum, path) in &cookbook.manifest.checksums {
            checksums.insert(checksum.clone(), path.clone());
        }
    }

    let checksum_body = json!({
        "checksums": checksums.keys().map(|checksum| (checksum.clone(), Value::Null)).collect::<serde_json::Map<_, _>>()
    });
    let sandbox = api
        .post_json("sandboxes", &checksum_body)
        .await
        .map_err(|error| CookbookError::Invalid {
            path: PathBuf::from("."),
            message: format!("could not create the sandbox: {error}"),
        })?;
    let sandbox_uri = sandbox
        .get("uri")
        .and_then(Value::as_str)
        .ok_or_else(|| CookbookError::Invalid {
            path: PathBuf::from("."),
            message: "sandbox response has no uri".to_string(),
        })?
        .to_string();

    let uploads: Vec<(String, PathBuf, String)> = sandbox
        .get("checksums")
        .and_then(Value::as_object)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|(checksum, info)| {
                    if info.get("needs_upload").and_then(Value::as_bool) == Some(true) {
                        let path = checksums.get(checksum)?.clone();
                        let url = info.get("url")?.as_str()?.to_string();
                        Some((checksum.clone(), path, url))
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let concurrency = options.concurrency.max(1);
    stream::iter(uploads)
        .map(|(checksum, path, url)| async move {
            let bytes = tokio::fs::read(&path)
                .await
                .map_err(|error| CookbookError::Io {
                    path: path.clone(),
                    source: error,
                })?;
            let content_md5 = STANDARD.encode(Md5::digest(&bytes));
            api.put_bytes_unsigned(&url, &bytes, &content_md5)
                .await
                .map_err(|error| CookbookError::Invalid {
                    path,
                    message: format!("uploading {checksum} failed: {error}"),
                })?;
            Ok::<_, CookbookError>(())
        })
        .buffer_unordered(concurrency)
        .try_collect::<Vec<_>>()
        .await?;

    commit_sandbox(api, &sandbox_uri).await?;

    for cookbook in &cookbooks {
        println!(
            "Uploading {} [{}]",
            cookbook.metadata.name, cookbook.metadata.version
        );
        save_manifest(api, cookbook, options).await?;
    }

    if let Some(environment) = &options.environment {
        update_environment(api, environment, &cookbooks).await?;
    }

    println!("Uploaded {} cookbook(s)", cookbooks.len());
    Ok(())
}

fn discover(options: &UploadOptions) -> Result<Vec<Cookbook>, CookbookError> {
    let mut found: BTreeMap<String, Cookbook> = BTreeMap::new();
    for root in &options.cookbook_paths {
        let entries = std::fs::read_dir(root).map_err(|source| CookbookError::Io {
            path: root.clone(),
            source,
        })?;
        for entry in entries.filter_map(Result::ok) {
            let directory = entry.path();
            if !directory.is_dir() {
                continue;
            }
            let name = directory
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("")
                .to_string();
            let wanted = options.all || options.names.iter().any(|wanted| wanted == &name);
            if !wanted {
                continue;
            }
            if !directory.join("metadata.json").is_file() {
                if options.names.iter().any(|wanted| wanted == &name) {
                    // Produce the actionable MissingMetadata error for a named cookbook.
                    let _ = load_metadata(&directory)?;
                }
                continue;
            }
            let metadata = load_metadata(&directory)?;
            let manifest = build_manifest(&directory)?;
            found.insert(
                metadata.name.clone(),
                Cookbook {
                    directory,
                    metadata,
                    manifest,
                },
            );
        }
    }

    if !options.all {
        for name in &options.names {
            if !found.contains_key(name) {
                return Err(CookbookError::Invalid {
                    path: PathBuf::from("."),
                    message: format!(
                        "could not find cookbook {name:?} in {}",
                        options
                            .cookbook_paths
                            .iter()
                            .map(|path| path.display().to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                });
            }
        }
    }

    Ok(found.into_values().collect())
}

fn include_dependencies(
    cookbooks: &mut Vec<Cookbook>,
    roots: &[PathBuf],
) -> Result<(), CookbookError> {
    let mut seen: BTreeSet<String> = cookbooks
        .iter()
        .map(|cookbook| cookbook.metadata.name.clone())
        .collect();
    loop {
        let missing: Vec<String> = cookbooks
            .iter()
            .flat_map(|cookbook| cookbook.metadata.dependencies.keys().cloned())
            .filter(|dependency| !seen.contains(dependency))
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        for dependency in missing {
            let directory = find_directory(roots, &dependency).ok_or_else(|| {
                CookbookError::Invalid {
                    path: PathBuf::from("."),
                    message: format!(
                        "cookbook {dependency:?} is a dependency but was not found in the cookbook path"
                    ),
                }
            })?;
            let metadata = load_metadata(&directory)?;
            let manifest = build_manifest(&directory)?;
            seen.insert(dependency);
            cookbooks.push(Cookbook {
                directory,
                metadata,
                manifest,
            });
        }
    }
}

fn find_directory(roots: &[PathBuf], name: &str) -> Option<PathBuf> {
    roots
        .iter()
        .map(|root| root.join(name))
        .find(|directory| directory.join("metadata.json").is_file())
}

async fn check_dependencies(api: &ApiClient, cookbooks: &[Cookbook]) -> Result<(), CookbookError> {
    let uploading: BTreeSet<&str> = cookbooks
        .iter()
        .map(|cookbook| cookbook.metadata.name.as_str())
        .collect();
    for cookbook in cookbooks {
        for (dependency, constraint) in &cookbook.metadata.dependencies {
            if uploading.contains(dependency.as_str()) {
                continue;
            }
            let path = format!("cookbooks/{dependency}");
            let response = match api.get_json(&path).await {
                Ok(response) => response,
                Err(error) => {
                    return Err(CookbookError::Invalid {
                        path: cookbook.directory.clone(),
                        message: format!("dependency {dependency:?} is not on the server: {error}"),
                    })
                }
            };
            let satisfied = response
                .get(dependency)
                .and_then(|entry| entry.get("versions"))
                .and_then(Value::as_array)
                .is_some_and(|versions| {
                    versions.iter().any(|version| {
                        version
                            .get("version")
                            .and_then(Value::as_str)
                            .is_some_and(|version| version_satisfies(version, constraint))
                    })
                });
            if !satisfied {
                return Err(CookbookError::Invalid {
                    path: cookbook.directory.clone(),
                    message: format!(
                        "cookbook {} depends on {dependency} {constraint}, which is not available on the server",
                        cookbook.metadata.name
                    ),
                });
            }
        }
    }
    Ok(())
}

async fn commit_sandbox(api: &ApiClient, uri: &str) -> Result<(), CookbookError> {
    let mut last_error = None;
    for attempt in 0..5 {
        match api.put_json(uri, &json!({"is_completed": true})).await {
            Ok(_) => return Ok(()),
            Err(error) => {
                let retry = matches!(
                    error,
                    microwave_client_api::ApiError::Server { status: 400, .. }
                ) && attempt < 4;
                last_error = Some(error.to_string());
                if retry {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                } else {
                    break;
                }
            }
        }
    }
    Err(CookbookError::Invalid {
        path: PathBuf::from("."),
        message: format!(
            "could not commit the sandbox: {}",
            last_error.unwrap_or_else(|| "unknown error".to_string())
        ),
    })
}

async fn save_manifest(
    api: &ApiClient,
    cookbook: &Cookbook,
    options: &UploadOptions,
) -> Result<(), CookbookError> {
    let files: Vec<Value> = cookbook
        .manifest
        .files
        .iter()
        .map(|file| {
            json!({
                "name": file.name,
                "path": file.path,
                "checksum": file.checksum,
                "specificity": file.specificity,
            })
        })
        .collect();

    let body = json!({
        "name": format!("{}-{}", cookbook.metadata.name, cookbook.metadata.version),
        "cookbook_name": cookbook.metadata.name,
        "version": cookbook.metadata.version,
        "json_class": "Chef::CookbookVersion",
        "chef_type": "cookbook_version",
        "frozen?": options.freeze,
        "metadata": cookbook.metadata.raw,
        "all_files": files,
    });

    let mut path = format!(
        "cookbooks/{}/{}",
        cookbook.metadata.name, cookbook.metadata.version
    );
    if options.force {
        path.push_str("?force=true");
    }
    match api.put_json(&path, &body).await {
        Ok(_) => Ok(()),
        Err(microwave_client_api::ApiError::Server { status: 409, .. }) => {
            Err(CookbookError::Invalid {
                path: cookbook.directory.clone(),
                message: format!(
                    "Version {} of cookbook {} is frozen. Use --force to override.",
                    cookbook.metadata.version, cookbook.metadata.name
                ),
            })
        }
        Err(error) => Err(CookbookError::Invalid {
            path: cookbook.directory.clone(),
            message: error.to_string(),
        }),
    }
}

async fn update_environment(
    api: &ApiClient,
    environment: &str,
    cookbooks: &[Cookbook],
) -> Result<(), CookbookError> {
    let path = format!("environments/{environment}");
    let mut raw = api
        .get_json(&path)
        .await
        .map_err(|error| CookbookError::Invalid {
            path: PathBuf::from("."),
            message: format!("could not load environment {environment}: {error}"),
        })?;
    let versions = raw
        .as_object_mut()
        .ok_or_else(|| CookbookError::Invalid {
            path: PathBuf::from("."),
            message: format!("environment {environment} is not an object"),
        })?
        .entry("cookbook_versions")
        .or_insert_with(|| json!({}));
    let versions = versions
        .as_object_mut()
        .ok_or_else(|| CookbookError::Invalid {
            path: PathBuf::from("."),
            message: format!("environment {environment} has invalid cookbook_versions"),
        })?;
    for cookbook in cookbooks {
        versions.insert(
            cookbook.metadata.name.clone(),
            Value::String(format!("= {}", cookbook.metadata.version)),
        );
    }
    api.put_json(&path, &raw)
        .await
        .map_err(|error| CookbookError::Invalid {
            path: PathBuf::from("."),
            message: format!("could not update environment {environment}: {error}"),
        })?;
    Ok(())
}

fn version_satisfies(version: &str, constraint: &str) -> bool {
    let Some(version) = parse_version(version) else {
        return false;
    };
    constraint.split(',').all(|part| {
        let part = part.trim();
        if part.is_empty() {
            return true;
        }
        let (operator, constraint) = ["~>", ">=", "<=", ">", "<", "="]
            .iter()
            .find_map(|operator| part.strip_prefix(operator).map(|rest| (*operator, rest)))
            .unwrap_or(("=", part));
        let Some(parts) = parse_version_parts(constraint.trim()) else {
            return true;
        };
        let constraint = [
            parts[0],
            parts.get(1).copied().unwrap_or(0),
            parts.get(2).copied().unwrap_or(0),
        ];
        match operator {
            "~>" => {
                let upper = if parts.len() <= 2 {
                    [parts[0] + 1, 0, 0]
                } else {
                    [parts[0], parts[1] + 1, 0]
                };
                version >= constraint && version < upper
            }
            ">=" => version >= constraint,
            "<=" => version <= constraint,
            ">" => version > constraint,
            "<" => version < constraint,
            _ => version == constraint,
        }
    })
}

fn parse_version(version: &str) -> Option<[u64; 3]> {
    let parts = parse_version_parts(version)?;
    Some([
        parts[0],
        parts.get(1).copied().unwrap_or(0),
        parts.get(2).copied().unwrap_or(0),
    ])
}

fn parse_version_parts(version: &str) -> Option<Vec<u64>> {
    let parts: Vec<u64> = version
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<Vec<_>>>()?;
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    Some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn cookbook(root: &std::path::Path, name: &str, version: &str, dependencies: &str) -> PathBuf {
        let directory = root.join(name);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("metadata.json"),
            format!(r#"{{"name":"{name}","version":"{version}","dependencies":{dependencies}}}"#),
        )
        .unwrap();
        directory
    }

    fn options(root: &std::path::Path) -> UploadOptions {
        UploadOptions {
            cookbook_paths: vec![root.to_path_buf()],
            names: Vec::new(),
            all: false,
            freeze: false,
            force: false,
            include_dependencies: false,
            check_dependencies: false,
            environment: None,
            concurrency: 1,
        }
    }

    #[test]
    fn pessimistic_constraints_bump_the_right_component() {
        assert!(version_satisfies("1.2.0", "~> 1.2.0"));
        assert!(version_satisfies("1.2.9", "~> 1.2.0"));
        assert!(!version_satisfies("1.3.0", "~> 1.2.0"));
        assert!(version_satisfies("1.9.0", "~> 1.2"));
        assert!(!version_satisfies("2.0.0", "~> 1.2"));
    }

    #[test]
    fn basic_constraints_and_lists() {
        assert!(version_satisfies("2.1.0", ">= 2.0.0"));
        assert!(!version_satisfies("1.9.9", ">= 2.0.0"));
        assert!(version_satisfies("1.5.0", ">= 1.0.0, < 2.0.0"));
        assert!(!version_satisfies("2.0.0", ">= 1.0.0, < 2.0.0"));
        assert!(version_satisfies("1.0.0", "= 1.0.0"));
        assert!(version_satisfies("1.0.0", "1.0.0"));
        assert!(version_satisfies("1.0.0", "> 0.9.0"));
        assert!(version_satisfies("1.0.0", "<= 1.0.0"));
        assert!(!version_satisfies("1.0.0", "< 1.0.0"));
        assert!(!version_satisfies("not-a-version", ">= 1.0.0"));
        assert!(version_satisfies("1.0.0", ""));
    }

    #[test]
    fn version_parts_accept_one_to_three_numbers() {
        assert_eq!(parse_version("1"), Some([1, 0, 0]));
        assert_eq!(parse_version("1.2"), Some([1, 2, 0]));
        assert_eq!(parse_version("1.2.3"), Some([1, 2, 3]));
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(parse_version("1.x"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn discover_handles_all_named_and_missing_cookbooks() {
        let dir = tempfile::tempdir().unwrap();
        cookbook(dir.path(), "a", "1.0.0", r#"{"b":">= 1.0.0"}"#);
        cookbook(dir.path(), "b", "1.0.0", "{}");

        let mut all = options(dir.path());
        all.all = true;
        assert_eq!(discover(&all).unwrap().len(), 2);

        let mut named = options(dir.path());
        named.names = vec!["a".into()];
        assert_eq!(discover(&named).unwrap().len(), 1);

        let mut missing = options(dir.path());
        missing.names = vec!["missing".into()];
        let error = discover(&missing).unwrap_err().to_string();
        assert!(error.contains("could not find cookbook"), "{error}");

        let mut missing_metadata = options(dir.path());
        fs::create_dir(dir.path().join("empty")).unwrap();
        missing_metadata.names = vec!["empty".into()];
        let error = discover(&missing_metadata).unwrap_err().to_string();
        assert!(error.contains("metadata.json"), "{error}");

        let mut bad_root = options(dir.path());
        bad_root.cookbook_paths = vec![dir.path().join("missing-root")];
        assert!(discover(&bad_root).is_err());
    }

    #[test]
    fn include_dependencies_walks_the_dependency_graph() {
        let dir = tempfile::tempdir().unwrap();
        cookbook(dir.path(), "a", "1.0.0", r#"{"b":">= 1.0.0"}"#);
        cookbook(dir.path(), "b", "1.0.0", r#"{"c":">= 1.0.0"}"#);
        cookbook(dir.path(), "c", "1.0.0", "{}");

        let mut opts = options(dir.path());
        opts.names = vec!["a".into()];
        let mut cookbooks = discover(&opts).unwrap();
        include_dependencies(&mut cookbooks, &opts.cookbook_paths).unwrap();
        let names: BTreeSet<&str> = cookbooks
            .iter()
            .map(|cookbook| cookbook.metadata.name.as_str())
            .collect();
        assert_eq!(names, BTreeSet::from(["a", "b", "c"]));

        let mut missing = options(dir.path());
        missing.names = vec!["a".into()];
        fs::remove_dir_all(dir.path().join("c")).unwrap();
        let mut cookbooks = discover(&missing).unwrap();
        let error = include_dependencies(&mut cookbooks, &missing.cookbook_paths)
            .unwrap_err()
            .to_string();
        assert!(error.contains("dependency"), "{error}");
    }

    #[test]
    fn find_directory_requires_metadata() {
        let dir = tempfile::tempdir().unwrap();
        assert!(find_directory(&[dir.path().to_path_buf()], "missing").is_none());
        let directory = cookbook(dir.path(), "found", "1.0.0", "{}");
        assert_eq!(
            find_directory(&[dir.path().to_path_buf()], "found"),
            Some(directory)
        );
    }
}
