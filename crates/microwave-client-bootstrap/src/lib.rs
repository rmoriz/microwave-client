//! Cinc bootstrap over SSH for `mwc`.

pub mod error;
pub mod script;

pub use error::BootstrapError;
pub use script::{
    render_script, BootstrapOptions, InstallSettings, NodeSslVerifyMode, TrustedCert,
};
