//! Process exit codes, matching upstream knife.

/// Successful command, `--help` and `--version`.
pub const OK: i32 = 0;
/// Runtime, API and usage errors.
pub const ERROR: i32 = 1;
/// `from file` was given a path with an unsupported extension.
pub const BAD_FILE: i32 = 30;
