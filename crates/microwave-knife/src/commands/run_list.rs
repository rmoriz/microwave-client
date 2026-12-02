//! Run-list mutation helpers.

use serde_json::Value;

/// Split `recipe[a],role[b]` arguments into individual entries.
pub fn parse_entries(arguments: &[String]) -> Vec<String> {
    arguments
        .iter()
        .flat_map(|argument| argument.split(','))
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn add(run_list: &mut Vec<Value>, entries: &[String]) {
    run_list.extend(entries.iter().cloned().map(Value::String));
}

pub fn remove(run_list: &mut Vec<Value>, entries: &[String]) {
    run_list.retain(|value| {
        value
            .as_str()
            .is_none_or(|entry| !entries.iter().any(|removed| removed == entry))
    });
}

pub fn set(run_list: &mut Vec<Value>, entries: &[String]) {
    *run_list = entries.iter().cloned().map(Value::String).collect();
}

pub fn clear(run_list: &mut Vec<Value>) {
    run_list.clear();
}
