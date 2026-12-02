//! API errors with actionable messages.

use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("{0}")]
    Config(String),
    #[error("request to {url} failed: {source}")]
    Transport { url: String, source: reqwest::Error },
    #[error(
        "request to {url} failed: {source}\nIs the bastion tunnel running? Start it with `mwk bastion start`."
    )]
    TransportBastion { url: String, source: reqwest::Error },
    #[error("HTTP {status}: {message}")]
    Server { status: u16, message: String },
    #[error("invalid JSON response from {path}: {message}: {snippet}")]
    InvalidJson {
        path: String,
        message: String,
        snippet: String,
    },
    #[error("could not write {path}: {message}")]
    Io { path: String, message: String },
}

impl ApiError {
    pub(crate) fn from_response(status: u16, body: &[u8]) -> Self {
        let text = String::from_utf8_lossy(body).trim().to_string();
        let mut message = extract_message(&text).unwrap_or_else(|| snippet(&text, 200));
        if message.is_empty() {
            message = "empty response body".to_string();
        }
        if status == 401 || status == 403 {
            message.push_str(" (check client_name and client_key)");
        }
        Self::Server { status, message }
    }

    pub(crate) fn invalid_json(path: &str, error: &serde_json::Error, body: &[u8]) -> Self {
        Self::InvalidJson {
            path: path.to_string(),
            message: error.to_string(),
            snippet: snippet(&String::from_utf8_lossy(body), 200),
        }
    }
}

fn extract_message(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;

    if let Some(error) = object.get("error") {
        match error {
            Value::String(message) => return Some(message.clone()),
            Value::Array(messages) => {
                let joined = messages
                    .iter()
                    .filter_map(|message| message.as_str())
                    .collect::<Vec<_>>()
                    .join("; ");
                if !joined.is_empty() {
                    return Some(joined);
                }
            }
            _ => {}
        }
    }
    for key in ["message", "error_messages"] {
        if let Some(Value::String(message)) = object.get(key) {
            return Some(message.clone());
        }
    }
    None
}

fn snippet(text: &str, limit: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= limit {
        collapsed
    } else {
        let mut snippet: String = collapsed.chars().take(limit).collect();
        snippet.push('…');
        snippet
    }
}
