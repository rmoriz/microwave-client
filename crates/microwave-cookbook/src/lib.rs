//! Cookbook metadata, chefignore and manifest generation.

pub mod chefignore;
pub mod download;
pub mod manifest;
pub mod metadata;
pub mod upload;

pub use chefignore::Chefignore;
pub use manifest::{build as build_manifest, Manifest, ManifestFile};
pub use metadata::{load as load_metadata, Metadata};

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum CookbookError {
    #[error("could not read {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(
        "cookbook {path} has no metadata.json; generate one with `knife cookbook metadata` (Ruby) or the chef gem and commit it"
    )]
    MissingMetadata { path: PathBuf },
    #[error("invalid metadata.json in {path}: {message}")]
    InvalidMetadata { path: PathBuf, message: String },
    #[error("cookbook {root} contains a broken symlink: {path}")]
    BrokenSymlink { root: PathBuf, path: PathBuf },
    #[error("cookbook {path}: {message}")]
    Invalid { path: PathBuf, message: String },
}
