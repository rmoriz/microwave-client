//! Manifest generation for cookbook uploads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use md5::{Digest, Md5};

use super::chefignore::Chefignore;
use super::CookbookError;

#[derive(Debug)]
pub struct ManifestFile {
    pub name: String,
    pub path: String,
    pub checksum: String,
    pub specificity: String,
}

#[derive(Debug)]
pub struct Manifest {
    pub files: Vec<ManifestFile>,
    pub checksums: BTreeMap<String, PathBuf>,
}

/// Walk a cookbook and build the upload manifest.
pub fn build(directory: &Path) -> Result<Manifest, CookbookError> {
    let ignore = Chefignore::from_dir(directory);
    let mut files = Vec::new();
    let mut checksums = BTreeMap::new();
    walk(directory, directory, &ignore, &mut files, &mut checksums)?;
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(Manifest { files, checksums })
}

fn walk(
    root: &Path,
    directory: &Path,
    ignore: &Chefignore,
    files: &mut Vec<ManifestFile>,
    checksums: &mut BTreeMap<String, PathBuf>,
) -> Result<(), CookbookError> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(directory)
        .map_err(|source| CookbookError::Io {
            path: directory.to_path_buf(),
            source,
        })?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    entries.sort();

    let top_level = directory == root;
    for path in entries {
        let relative = path.strip_prefix(root).unwrap_or(&path);
        let metadata = std::fs::symlink_metadata(&path).map_err(|source| CookbookError::Io {
            path: path.clone(),
            source,
        })?;

        if metadata.file_type().is_symlink() {
            let target = std::fs::metadata(&path).map_err(|_| CookbookError::BrokenSymlink {
                root: root.to_path_buf(),
                path: path.clone(),
            })?;
            if target.is_dir() {
                // Upstream does not follow symlinked directories.
                continue;
            }
        } else if metadata.is_dir() {
            let dot_directory = top_level
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with('.'));
            if !dot_directory {
                walk(root, &path, ignore, files, checksums)?;
            }
            continue;
        }

        if relative == Path::new(".uploaded-cookbook-version.json") {
            continue;
        }
        if ignore.ignored(relative) {
            continue;
        }

        let relative = relative.to_string_lossy().replace('\\', "/");
        let checksum = checksum(&path)?;
        let (name, specificity) = record_name(&relative);
        checksums.insert(checksum.clone(), path.clone());
        files.push(ManifestFile {
            name,
            path: relative,
            checksum,
            specificity,
        });
    }
    Ok(())
}

fn checksum(path: &Path) -> Result<String, CookbookError> {
    let bytes = std::fs::read(path).map_err(|source| CookbookError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(hex(Md5::digest(&bytes).as_slice()))
}

/// The lowercase MD5 hex Chef uses for manifest checksums.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn record_name(relative: &str) -> (String, String) {
    let parts: Vec<&str> = relative.split('/').collect();
    if parts.len() == 1 {
        return (format!("root_files/{}", parts[0]), "default".to_string());
    }

    let basename = parts[parts.len() - 1];
    let segment = parts[0];
    let name = format!("{segment}/{basename}");
    if segment == "files" || segment == "templates" {
        let specificity = if parts.len() == 2 {
            "root_default".to_string()
        } else {
            parts[1].to_string()
        };
        (name, specificity)
    } else {
        (name, "default".to_string())
    }
}
