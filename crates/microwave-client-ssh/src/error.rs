//! SSH runner errors.

#[derive(Debug, thiserror::Error)]
pub enum SshError {
    #[error("could not run {binary}: {message}")]
    Spawn { binary: String, message: String },
    #[error("could not read ssh output: {0}")]
    Io(String),
}
