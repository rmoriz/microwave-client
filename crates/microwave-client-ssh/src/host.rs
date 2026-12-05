//! Host selection from Chef search rows and manual lists.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub target: String,
    pub port: Option<u16>,
    pub prefix: String,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per ssh flag; an enum per flag would not make the call sites clearer"
)]
#[derive(Debug, Clone)]
pub struct SshSettings {
    pub user: Option<String>,
    pub identity_file: Option<std::path::PathBuf>,
    pub port: Option<u16>,
    pub gateway: Option<String>,
    pub forward_agent: bool,
    pub host_key_verify: bool,
    pub timeout: u64,
    pub pty: bool,
    pub concurrency: usize,
    pub exit_on_error: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Selection {
    pub hosts: Vec<Host>,
    pub skipped: usize,
}

/// Select SSH hosts from filtered search rows.
///
/// An explicit `attribute` is strict: rows without it are skipped, never
/// falling back to the cloud hostname or fqdn.
pub fn select_hosts(
    rows: &[Value],
    attribute: Option<&str>,
    prefix_attribute: Option<&str>,
) -> Selection {
    let mut selection = Selection::default();
    for row in rows {
        let item = row.get("data").unwrap_or(row);
        let target = match attribute {
            Some(_) => lookup(item, "target").and_then(string_value),
            None => lookup(item, "cloud.public_hostname")
                .and_then(string_value)
                .or_else(|| lookup(item, "fqdn").and_then(string_value)),
        };
        let Some(target) = target.filter(|target| valid_target(target)) else {
            selection.skipped += 1;
            continue;
        };
        let port = lookup(item, "cloud.public_ssh_port").and_then(port_value);
        let prefix = prefix_attribute
            .and_then(|_| lookup(item, "prefix"))
            .and_then(string_value)
            .unwrap_or_else(|| target.clone());
        selection.hosts.push(Host {
            target,
            port,
            prefix,
        });
    }
    selection
}

/// Split a manual list on whitespace.
pub fn manual_hosts(query: &str) -> Vec<Host> {
    query
        .split_whitespace()
        .filter(|entry| valid_target(entry))
        .map(|entry| Host {
            target: entry.to_string(),
            port: None,
            prefix: entry.to_string(),
        })
        .collect()
}

/// Targets come from node attributes, so they must never look like options.
fn valid_target(target: &str) -> bool {
    !target.is_empty()
        && !target.starts_with('-')
        && !target
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
}

fn lookup<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = value;
    for segment in path.split('.') {
        current = current.get(segment)?;
    }
    Some(current)
}

fn string_value(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn port_value(value: &Value) -> Option<u16> {
    let port = match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    }?;
    u16::try_from(port).ok()
}
