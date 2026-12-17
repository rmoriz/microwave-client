//! `mwc node stream` — live converge log stream.

use std::io::{self, Write};
use std::time::Duration;

use chrono::{DateTime, Utc};
use clap::Args;
use serde_json::{Map, Value};

use crate::cli::OutputFormat;
use crate::commands::{CliError, Session};
use crate::sse::{SseDecoder, SseEvent};
use microwave_client_api::url::encode_query;
use microwave_client_api::{ApiClient, ApiError};

const UNSUPPORTED_FORMAT: &str = "node stream supports -F summary, text and json";
const RECONNECT_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Args)]
pub struct StreamArgs {
    /// Show only events for this node.
    pub node: Option<String>,

    /// Initial Last-Event-ID value for resuming the stream.
    #[arg(long = "last-event-id", value_name = "ID")]
    pub last_event_id: Option<String>,

    /// Exit when the stream ends instead of reconnecting.
    #[arg(long = "no-reconnect")]
    pub no_reconnect: bool,
}

enum ConnectionEnd {
    Eof,
    BrokenPipe,
}

pub async fn run(session: &Session, args: StreamArgs) -> Result<(), CliError> {
    let format = session.ui.format;
    if matches!(format, OutputFormat::Yaml | OutputFormat::Pp) {
        return Err(CliError::Message(UNSUPPORTED_FORMAT.to_string()));
    }

    let path = stream_path(args.node.as_deref());
    let mut stdout = io::stdout();
    let mut response = connect(
        session,
        &path,
        args.last_event_id.as_deref(),
        args.node.as_deref(),
    )
    .await?;

    loop {
        match read_stream(format, response, &mut stdout).await {
            Ok(ConnectionEnd::BrokenPipe) => return Ok(()),
            Ok(ConnectionEnd::Eof) => {
                if args.no_reconnect {
                    return Ok(());
                }
                warn("WARNING: stream disconnected; reconnecting in 1s");
            }
            Err(error) => {
                if args.no_reconnect {
                    return Err(error);
                }
                warn(&format!(
                    "WARNING: stream disconnected ({error}); reconnecting in 1s"
                ));
            }
        }
        tokio::time::sleep(RECONNECT_DELAY).await;
        response = connect(
            session,
            &path,
            args.last_event_id.as_deref(),
            args.node.as_deref(),
        )
        .await?;
    }
}

fn stream_path(node: Option<&str>) -> String {
    match node {
        Some(node) => format!("converge-stream?node={}", encode_query(node)),
        None => "converge-stream".to_string(),
    }
}

async fn connect(
    session: &Session,
    path: &str,
    last_event_id: Option<&str>,
    node: Option<&str>,
) -> Result<reqwest::Response, CliError> {
    let api: &ApiClient = session.api().await?;
    let mut headers = Vec::new();
    if let Some(id) = last_event_id {
        headers.push(("last-event-id", id));
    }
    api.get_stream(path, &headers)
        .await
        .map_err(|error| map_connect_error(error, node))
}

fn map_connect_error(error: ApiError, node: Option<&str>) -> CliError {
    match error {
        ApiError::Server {
            status: 404,
            message,
            ..
        } if node.is_none() => CliError::Message(format!(
            "HTTP 404: {message}\nconverge streaming may be disabled; set `[converge_stream] enabled = true` in the Microwave server configuration"
        )),
        other => CliError::Api(other),
    }
}

async fn read_stream(
    format: OutputFormat,
    mut response: reqwest::Response,
    stdout: &mut impl Write,
) -> Result<ConnectionEnd, CliError> {
    let mut decoder = SseDecoder::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| CliError::Message(format!("stream read failed: {error}")))?
    {
        let events = decoder
            .push(&chunk)
            .map_err(|error| CliError::Message(format!("invalid event stream: {error}")))?;
        for event in events {
            if !handle_event(format, &event, stdout)? {
                return Ok(ConnectionEnd::BrokenPipe);
            }
        }
    }
    Ok(ConnectionEnd::Eof)
}

fn handle_event(
    format: OutputFormat,
    event: &SseEvent,
    stdout: &mut impl Write,
) -> Result<bool, CliError> {
    let event_name = event.event.as_deref().unwrap_or("message");
    let parsed = serde_json::from_str::<Value>(&event.data);
    let null = Value::Null;
    if let Some(warning) = control_warning(event_name, parsed.as_ref().unwrap_or(&null)) {
        warn(&warning);
        return Ok(true);
    }
    let data = match parsed {
        Ok(data) => data,
        Err(error) => {
            warn(&format!(
                "WARNING: skipping malformed JSON {event_name} event: {error}"
            ));
            return Ok(true);
        }
    };
    let line = match format {
        OutputFormat::Summary | OutputFormat::Text => render_human(event_name, &data),
        OutputFormat::Json => render_json_envelope(event, &data),
        OutputFormat::Yaml | OutputFormat::Pp => {
            return Err(CliError::Message(UNSUPPORTED_FORMAT.to_string()));
        }
    };
    write_line(stdout, &line)
}

fn render_json_envelope(event: &SseEvent, data: &Value) -> String {
    let mut envelope = Map::new();
    if let Some(id) = &event.id {
        envelope.insert("id".to_string(), Value::String(id.clone()));
    }
    if let Some(name) = &event.event {
        envelope.insert("event".to_string(), Value::String(name.clone()));
    }
    envelope.insert("data".to_string(), data.clone());
    Value::Object(envelope).to_string()
}

fn render_human(event_name: &str, data: &Value) -> String {
    let time = event_time(data);
    let node = data
        .get("node_name")
        .and_then(Value::as_str)
        .filter(|node| !node.is_empty())
        .unwrap_or("-");
    match event_name {
        "log" => {
            let line = text_field(data, "line");
            match data
                .get("level")
                .and_then(Value::as_str)
                .filter(|level| !level.is_empty())
            {
                Some(level) => format!("{time} {node} log {level} {line}"),
                None => format!("{time} {node} log {line}"),
            }
        }
        "resource" => render_resource(&time, node, data),
        "run" => {
            let mut line = format!("{time} {node} run {}", text_field(data, "status"));
            if let Some(error) = format_error(data) {
                line.push(' ');
                line.push_str(&error);
            }
            line
        }
        _ => format!("{time} {node} {event_name} {data}"),
    }
}

fn render_resource(time: &str, node: &str, data: &Value) -> String {
    let resource_type = text_field(data, "resource_type");
    let resource_name = text_field(data, "resource_name");
    let action = text_field(data, "action");
    let status = text_field(data, "status");
    let mut line =
        format!("{time} {node} resource {resource_type}[{resource_name}] {action} {status}");
    if let Some(duration) = data.get("duration_ms").and_then(Value::as_u64) {
        line.push_str(" (");
        line.push_str(&duration.to_string());
        line.push_str("ms)");
    }
    if let Some(error) = format_error(data) {
        line.push(' ');
        line.push_str(&error);
    }
    line
}

fn format_error(data: &Value) -> Option<String> {
    let error = data.get("error")?;
    if error.is_null() {
        return None;
    }
    if let Some(object) = error.as_object() {
        let class = object.get("class").and_then(Value::as_str);
        let message = object.get("message").and_then(Value::as_str);
        return match (class, message) {
            (Some(class), Some(message)) => Some(format!("{class}: {message}")),
            (Some(class), None) => Some(class.to_string()),
            (None, Some(message)) => Some(message.to_string()),
            (None, None) => Some(error.to_string()),
        };
    }
    Some(
        error
            .as_str()
            .map_or_else(|| error.to_string(), str::to_string),
    )
}

fn event_time(data: &Value) -> String {
    let Some(timestamp) = data.get("ts").and_then(Value::as_str) else {
        return "--:--:--".to_string();
    };
    DateTime::parse_from_rfc3339(timestamp).map_or_else(
        |_| timestamp.to_string(),
        |parsed| parsed.with_timezone(&Utc).format("%H:%M:%S").to_string(),
    )
}

fn text_field<'a>(data: &'a Value, key: &str) -> &'a str {
    data.get(key).and_then(Value::as_str).unwrap_or("")
}

fn control_warning(event_name: &str, data: &Value) -> Option<String> {
    match event_name {
        "dropped" => {
            let dropped = data.get("dropped").and_then(Value::as_u64).unwrap_or(0);
            Some(format!("WARNING: stream dropped {dropped} events"))
        }
        "resync" => Some(
            "WARNING: stream resync: requested resume point is unavailable; continuing live"
                .to_string(),
        ),
        _ => None,
    }
}

fn write_line(stdout: &mut impl Write, line: &str) -> Result<bool, CliError> {
    let result = writeln!(stdout, "{line}").and_then(|()| stdout.flush());
    match result {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(error) => Err(CliError::Message(format!(
            "could not write output: {error}"
        ))),
    }
}

fn warn(message: &str) {
    let _ = writeln!(io::stderr(), "{message}");
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};

    use serde_json::json;

    use super::*;

    struct BrokenPipeWriter;

    impl Write for BrokenPipeWriter {
        fn write(&mut self, _buffer: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
        }
    }

    #[test]
    fn renders_human_lines_for_log_resource_and_run() {
        assert_eq!(
            render_human(
                "log",
                &json!({
                    "ts": "2026-12-16T10:00:01.120Z",
                    "node_name": "web-01",
                    "level": "info",
                    "line": "hello world"
                })
            ),
            "10:00:01 web-01 log info hello world"
        );

        assert_eq!(
            render_human(
                "log",
                &json!({
                    "ts": "2026-12-16T10:00:01.120Z",
                    "node_name": "web-01",
                    "line": "hello"
                })
            ),
            "10:00:01 web-01 log hello"
        );

        assert_eq!(
            render_human(
                "resource",
                &json!({
                    "ts": "2026-12-16T10:00:02.000Z",
                    "node_name": "web-01",
                    "resource_type": "service",
                    "resource_name": "nginx",
                    "action": "restart",
                    "status": "updated",
                    "duration_ms": 18
                })
            ),
            "10:00:02 web-01 resource service[nginx] restart updated (18ms)"
        );

        assert_eq!(
            render_human(
                "run",
                &json!({
                    "ts": "2026-12-16T10:00:05.000Z",
                    "node_name": "web-01",
                    "status": "failure",
                    "error": {"class": "RuntimeError", "message": "boom"}
                })
            ),
            "10:00:05 web-01 run failure RuntimeError: boom"
        );
    }

    #[test]
    fn render_human_unknown_kind_falls_back_to_compact_json() {
        let data = json!({
            "ts": "2026-12-16T10:00:03.000Z",
            "node_name": "web-01",
            "future": true
        });
        let line = render_human("future_event", &data);
        assert!(line.starts_with("10:00:03 web-01 future_event "), "{line}");
        assert!(line.contains(&data.to_string()), "{line}");
    }

    #[test]
    fn control_warnings_describe_dropped_and_resync_events() {
        let dropped = control_warning("dropped", &json!({"dropped": 3}))
            .expect("dropped must produce a warning");
        assert!(dropped.contains("dropped 3 events"), "{dropped}");

        let resync = control_warning("resync", &json!({})).expect("resync must produce a warning");
        assert!(resync.contains("resync"), "{resync}");

        assert!(control_warning("log", &json!({"line": "x"})).is_none());
    }

    #[test]
    fn write_line_returns_false_on_broken_pipe() {
        let mut writer = BrokenPipeWriter;
        assert!(!write_line(&mut writer, "hello").unwrap());
    }
}
