//! The data bag passphrase.

use std::path::Path;

use super::DataBagError;

/// A data bag secret. Its `Debug` output is always redacted.
pub struct Secret(Vec<u8>);

impl Secret {
    /// Use a literal secret exactly as given.
    pub fn from_literal(value: &str) -> Result<Self, DataBagError> {
        if value.is_empty() {
            return Err(DataBagError::EmptySecret);
        }
        Ok(Self(value.as_bytes().to_vec()))
    }

    /// Read a secret file and strip it like Ruby's `String#strip`.
    pub fn from_file(path: &Path) -> Result<Self, DataBagError> {
        let bytes = std::fs::read(path).map_err(|source| DataBagError::SecretIo {
            path: path.to_path_buf(),
            source,
        })?;
        let stripped = strip_ruby(&bytes);
        if stripped.is_empty() {
            return Err(DataBagError::EmptySecret);
        }
        Ok(Self(stripped.to_vec()))
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Secret(<redacted>)")
    }
}

/// Ruby's `String#strip` removes NUL and ASCII whitespace at both ends.
fn strip_ruby(bytes: &[u8]) -> &[u8] {
    fn strip_byte(byte: u8) -> bool {
        matches!(
            byte,
            0x00 | b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'
        )
    }
    let start = bytes
        .iter()
        .position(|byte| !strip_byte(*byte))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|byte| !strip_byte(*byte))
        .map(|index| index + 1)
        .unwrap_or(start);
    &bytes[start..end]
}
