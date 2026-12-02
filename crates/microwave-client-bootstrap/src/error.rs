//! Bootstrap errors.

#[derive(Debug, thiserror::Error)]
pub enum BootstrapError {
    #[error("invalid bootstrap option: {0}")]
    Invalid(String),
}
