//! Run one command on Chef nodes over OpenSSH.

pub const DEFAULT_TIMEOUT: u64 = 120;

pub mod command;
pub mod error;
pub mod host;
pub mod runner;

pub use command::{ssh_argv, ssh_binary};
pub use error::SshError;
pub use host::{manual_hosts, select_hosts, Host, Selection, SshSettings};
pub use runner::{run, RunOutcome};
