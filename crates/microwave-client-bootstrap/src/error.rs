//! Bootstrap errors.

#[derive(Debug, thiserror::Error)]
pub enum BootstrapError {
    #[error("invalid bootstrap option: {0}")]
    Invalid(String),
    #[error("could not run {binary}: {message}")]
    Spawn { binary: String, message: String },
    #[error("could not send the bootstrap script: {0}")]
    Stdin(String),
}
