//! OpenSSH argv construction.

use super::{Host, SshSettings};

pub fn ssh_binary() -> String {
    std::env::var("MWC_SSH")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "ssh".to_string())
}

pub fn ssh_argv(host: &Host, settings: &SshSettings, command: &str) -> Vec<String> {
    let mut args = vec![if settings.pty {
        "-t".to_string()
    } else {
        "-T".to_string()
    }];
    if settings.forward_agent {
        args.push("-A".to_string());
    }
    if let Some(identity_file) = &settings.identity_file {
        args.push("-i".to_string());
        args.push(identity_file.to_string_lossy().into_owned());
    }
    if let Some(port) = settings.port.or(host.port) {
        args.push("-p".to_string());
        args.push(port.to_string());
    }
    if let Some(gateway) = &settings.gateway {
        args.push("-J".to_string());
        args.push(gateway.clone());
    }
    args.push("-o".to_string());
    args.push("BatchMode=yes".to_string());
    args.push("-o".to_string());
    args.push(format!("ConnectTimeout={}", settings.timeout));
    args.push("-o".to_string());
    if settings.host_key_verify {
        args.push("StrictHostKeyChecking=yes".to_string());
    } else {
        args.push("StrictHostKeyChecking=no".to_string());
        args.push("-o".to_string());
        args.push("UserKnownHostsFile=/dev/null".to_string());
    }
    args.push("--".to_string());
    args.push(target(host, settings));
    args.push(command.to_string());
    args
}

fn target(host: &Host, settings: &SshSettings) -> String {
    if host.target.contains('@') {
        host.target.clone()
    } else if let Some(user) = &settings.user {
        format!("{user}@{}", host.target)
    } else {
        host.target.clone()
    }
}
