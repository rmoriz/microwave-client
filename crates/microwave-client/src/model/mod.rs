//! Typed views over API objects. The raw JSON is always kept so edits and
//! `--print-after` round-trip fields the CLI does not know about.

pub mod client;
pub mod data_bag;
pub mod environment;
pub mod node;
pub mod role;

use serde_json::Value;

/// Walk a nested JSON object.
pub(crate) fn dig<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    Some(current)
}

pub(crate) fn string<'a>(value: &'a Value, path: &[&str]) -> Option<&'a str> {
    dig(value, path)?.as_str()
}

pub(crate) fn strings(value: &Value, path: &[&str]) -> Vec<String> {
    dig(value, path)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}
