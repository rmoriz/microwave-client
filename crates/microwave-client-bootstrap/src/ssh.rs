//! The OpenSSH command that carries the bootstrap script.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::BootstrapError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKeyPolicy {
    Always,
    AcceptNew,
    Never,
}

#[derive(Debug, Clone)]
pub struct SshSettings {
    pub target: String,
    pub port: Option<u16>,
    pub identity_file: Option<PathBuf>,
    pub forward_agent: bool,
    pub gateway: Option<String>,
    pub host_key: HostKeyPolicy,
    pub sudo: bool,
}

pub fn ssh_argv(settings: &SshSettings) -> Vec<String> {
    let mut args = vec!["-T".to_string()];
    if settings.forward_agent {
        args.push("-A".to_string());
    }
    if let Some(identity_file) = &settings.identity_file {
        args.push("-i".to_string());
        args.push(identity_file.to_string_lossy().into_owned());
    }
    if let Some(port) = settings.port {
        args.push("-p".to_string());
        args.push(port.to_string());
    }
    if let Some(gateway) = &settings.gateway {
        args.push("-J".to_string());
        args.push(gateway.clone());
    }
    let strict = match settings.host_key {
        HostKeyPolicy::Always => "yes",
        HostKeyPolicy::AcceptNew => "accept-new",
        HostKeyPolicy::Never => "no",
    };
    args.push("-o".to_string());
    args.push(format!("StrictHostKeyChecking={strict}"));
    if settings.host_key == HostKeyPolicy::Never {
        args.push("-o".to_string());
        args.push("UserKnownHostsFile=/dev/null".to_string());
    }
    args.push(settings.target.clone());
    args.push(if settings.sudo {
        "sudo -n sh -s".to_string()
    } else {
        "sh -s".to_string()
    });
    args
}

pub fn run_ssh(settings: &SshSettings, script: &[u8]) -> Result<i32, BootstrapError> {
    let binary = std::env::var("MWC_SSH").unwrap_or_else(|_| "ssh".to_string());
    run_with(&binary, &ssh_argv(settings), script)
}

pub fn run_with(binary: &str, argv: &[String], script: &[u8]) -> Result<i32, BootstrapError> {
    let mut child = Command::new(binary)
        .args(argv)
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| BootstrapError::Spawn {
            binary: binary.to_string(),
            message: error.to_string(),
        })?;

    let write_result = child
        .stdin
        .take()
        .ok_or_else(|| BootstrapError::Stdin("stdin is not available".to_string()))
        .and_then(|mut stdin| {
            stdin
                .write_all(script)
                .map_err(|error| BootstrapError::Stdin(error.to_string()))
        });

    let status = child.wait().map_err(|error| BootstrapError::Spawn {
        binary: binary.to_string(),
        message: error.to_string(),
    })?;
    let code = status.code().unwrap_or(1);

    // The child's exit status is the authority: a remote failure (for example
    // sudo without a password) can close stdin before the whole script was
    // written, and that is not a local transport error.
    match write_result {
        Ok(()) => Ok(code),
        Err(_) if code != 0 => Ok(code),
        Err(error) => Err(error),
    }
}
