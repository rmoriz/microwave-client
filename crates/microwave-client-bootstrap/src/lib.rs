//! Cinc bootstrap over SSH for `mwc`.

pub mod error;
pub mod script;
pub mod ssh;

pub use error::BootstrapError;
pub use script::{
    render_script, validate_plan, BootstrapOptions, InstallSettings, NodeSslVerifyMode, TrustedCert,
};
pub use ssh::{run_ssh, run_with, ssh_argv, HostKeyPolicy, SshSettings};
