//! API errors with actionable messages.

use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("{0}")]
    Config(String),
    #[error("request to {url} failed: {source}")]
    Transport { url: String, source: reqwest::Error },
    #[error(
        "request to {url} failed: {source}\nIs the bastion tunnel running? Start it with `mwc bastion start`."
    )]
    TransportBastion { url: String, source: reqwest::Error },
    #[error("HTTP {status}: {message}")]
    Server {
        status: u16,
        message: String,
        retry_after_seconds: Option<u64>,
    },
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
        Self::from_response_with_retry_after(status, body, None)
    }

    pub(crate) fn from_response_with_retry_after(
        status: u16,
        body: &[u8],
        retry_after_seconds: Option<u64>,
    ) -> Self {
        let text = String::from_utf8_lossy(body).trim().to_string();
        let mut message = extract_message(&text).unwrap_or_else(|| snippet(&text, 200));
        if message.is_empty() {
            message = "empty response body".to_string();
        }
        if status == 401 || status == 403 {
            message.push_str(" (check client_name and client_key)");
        }
        Self::Server {
            status,
            message,
            retry_after_seconds,
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_error_arrays_messages_and_missing_keys() {
        let error = ApiError::from_response(400, br#"{"error":["one","two"]}"#);
        assert!(error.to_string().contains("one; two"), "{error}");

        let error = ApiError::from_response(400, br#"{"message":"message text"}"#);
        assert!(error.to_string().contains("message text"), "{error}");

        let error = ApiError::from_response(400, br#"{"error_messages":"error texts"}"#);
        assert!(error.to_string().contains("error texts"), "{error}");

        let error = ApiError::from_response(400, br#"{"other":"x"}"#);
        assert!(error.to_string().contains("other"), "{error}");

        let error = ApiError::from_response(500, b"");
        assert!(error.to_string().contains("empty response body"), "{error}");

        let error = ApiError::from_response(401, br#"{"error":"denied"}"#);
        assert!(error.to_string().contains("client_key"), "{error}");
    }

    #[test]
    fn invalid_json_names_the_path_and_truncates_the_snippet() {
        let long = format!("{} tail", "x".repeat(300));
        let error = ApiError::invalid_json(
            "nodes/web1",
            &serde_json::from_str::<Value>(&long).unwrap_err(),
            long.as_bytes(),
        );
        let message = error.to_string();
        assert!(message.contains("nodes/web1"), "{message}");
        assert!(message.contains('…'), "{message}");
    }

    #[test]
    fn snippets_collapse_whitespace_and_respect_the_limit() {
        assert_eq!(snippet("a \n b\tc", 20), "a b c");
        assert_eq!(snippet("abc", 2), "ab…");
    }
}
