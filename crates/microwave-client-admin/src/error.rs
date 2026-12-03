//! Administration errors.

/// Validation, usage and payload errors raised by the admin crate.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AdminError {
    #[error("invalid name {0:?}: use only letters, digits, '-', '_' and '.'")]
    InvalidName(String),
    #[error("unknown member type {0:?}: expected client, group or user")]
    UnknownKind(String),
    #[error("{0} is protected and cannot be modified")]
    Protected(String),
    #[error("invalid regular expression {pattern:?}: {message}")]
    Regex { pattern: String, message: String },
    #[error("invalid value for {field}: {message}")]
    InvalidValue { field: String, message: String },
}

#[cfg(test)]
mod tests {
    use super::AdminError;

    #[test]
    fn invalid_names_explain_the_rule() {
        let message = AdminError::InvalidName("a b".to_string()).to_string();
        assert!(message.contains("invalid name"), "{message}");
        assert!(message.contains("a b"), "{message}");
    }

    #[test]
    fn unknown_kinds_list_the_supported_ones() {
        let message = AdminError::UnknownKind("node".to_string()).to_string();
        assert!(message.contains("node"), "{message}");
        assert!(message.contains("client"), "{message}");
        assert!(message.contains("group"), "{message}");
        assert!(message.contains("user"), "{message}");
    }
}
