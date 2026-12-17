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
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);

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

#[derive(Debug)]
struct Backoff {
    next: Duration,
}

impl Backoff {
    fn new() -> Self {
        Self {
            next: Duration::from_secs(1),
        }
    }

    fn next(&mut self) -> Duration {
        let delay = self.next;
        self.next = delay.saturating_mul(2).min(MAX_RECONNECT_DELAY);
        delay
    }

    fn reset(&mut self) {
        self.next = Duration::from_secs(1);
    }
}

enum ConnectionEnd {
    Eof,
    BrokenPipe,
}

enum ReadError {
    Retryable(CliError),
    Fatal(CliError),
}

pub async fn run(session: &Session, args: StreamArgs) -> Result<(), CliError> {
    let format = session.ui.format;
    if matches!(format, OutputFormat::Yaml | OutputFormat::Pp) {
        return Err(CliError::Message(UNSUPPORTED_FORMAT.to_string()));
    }
    validate_server_url(session)?;

    let path = stream_path(args.node.as_deref());
    let mut stdout = io::stdout();
    let mut cursor = args.last_event_id;
    let mut backoff = Backoff::new();
    let mut established = false;

    loop {
        let response = match connect(session, &path, cursor.as_deref()).await {
            Ok(response) => {
                established = true;
                response
            }
            Err(error) => {
                let retryable = match &error {
                    ApiError::Server { status: 503, .. } => true,
                    ApiError::Transport { .. } | ApiError::TransportBastion { .. } => established,
                    _ => false,
                };
                if args.no_reconnect || !retryable {
                    return Err(map_connect_error(error, args.node.as_deref()));
                }
                let (delay, notice) = connect_retry_notice(&error, &mut backoff);
                warn(&notice);
                tokio::time::sleep(delay).await;
                continue;
            }
        };

        match read_stream(format, response, &mut stdout, &mut cursor, &mut backoff).await {
            Ok(ConnectionEnd::BrokenPipe) => return Ok(()),
            Ok(ConnectionEnd::Eof) => {
                if args.no_reconnect {
                    return Ok(());
                }
                let delay = backoff.next();
                warn(&format!(
                    "WARNING: stream disconnected; reconnecting in {}s",
                    delay.as_secs()
                ));
                tokio::time::sleep(delay).await;
            }
            Err(ReadError::Fatal(error)) => return Err(error),
            Err(ReadError::Retryable(error)) => {
                if args.no_reconnect {
                    return Err(error);
                }
                let delay = backoff.next();
                warn(&format!(
                    "WARNING: stream disconnected ({error}); reconnecting in {}s",
                    delay.as_secs()
                ));
                tokio::time::sleep(delay).await;
            }
        }
    }
}

fn connect_retry_notice(error: &ApiError, backoff: &mut Backoff) -> (Duration, String) {
    match error {
        ApiError::Server {
            status: 503,
            retry_after_seconds,
            ..
        } => {
            let delay = match retry_after_seconds {
                Some(seconds) if *seconds > 0 => Duration::from_secs(*seconds),
                _ => backoff.next(),
            };
            (
                delay,
                format!(
                    "WARNING: converge stream overloaded (HTTP 503); retrying in {}s",
                    delay.as_secs()
                ),
            )
        }
        other => {
            let delay = backoff.next();
            (
                delay,
                format!(
                    "WARNING: stream disconnected ({other}); reconnecting in {}s",
                    delay.as_secs()
                ),
            )
        }
    }
}

fn validate_server_url(session: &Session) -> Result<(), CliError> {
    let Some(raw) = session.config.chef_server_url.as_deref() else {
        return Ok(());
    };
    let parsed = reqwest::Url::parse(raw)
        .map_err(|error| CliError::Message(format!("invalid chef_server_url {raw:?}: {error}")))?;
    if has_organization_path(parsed.path()) {
        return Ok(());
    }
    Err(CliError::Message(format!(
        "mwc node stream requires an organization-scoped chef_server_url \
         (https://host/organizations/<org>); current chef_server_url is {raw:?}\n\
         add /organizations/<org> to chef_server_url or pass -s"
    )))
}

fn has_organization_path(path: &str) -> bool {
    let mut segments = path.rsplit('/').filter(|segment| !segment.is_empty());
    matches!(
        (segments.next(), segments.next()),
        (Some(_), Some("organizations"))
    )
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
) -> Result<reqwest::Response, ApiError> {
    let api: &ApiClient = session.api().await.map_err(api_error)?;
    let mut headers = Vec::new();
    if let Some(id) = last_event_id {
        headers.push(("last-event-id", id));
    }
    api.get_stream(path, &headers).await
}

fn api_error(error: CliError) -> ApiError {
    match error {
        CliError::Api(error) => error,
        other => ApiError::Config(other.to_string()),
    }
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
    cursor: &mut Option<String>,
    backoff: &mut Backoff,
) -> Result<ConnectionEnd, ReadError> {
    let mut decoder = SseDecoder::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        ReadError::Retryable(CliError::Message(format!("stream read failed: {error}")))
    })? {
        let events = decoder.push(&chunk).map_err(|error| {
            ReadError::Fatal(CliError::Message(format!("invalid event stream: {error}")))
        })?;
        for event in events {
            backoff.reset();
            update_cursor(&event, cursor);
            if !handle_event(format, &event, stdout).map_err(ReadError::Fatal)? {
                return Ok(ConnectionEnd::BrokenPipe);
            }
        }
    }
    Ok(ConnectionEnd::Eof)
}

fn update_cursor(event: &SseEvent, cursor: &mut Option<String>) {
    if let Some(id) = &event.id {
        if id.is_empty() {
            *cursor = None;
        } else {
            *cursor = Some(id.clone());
        }
    } else if event.event.as_deref() == Some("resync") {
        *cursor = None;
    }
}

fn handle_event(
    format: OutputFormat,
    event: &SseEvent,
    stdout: &mut impl Write,
) -> Result<bool, CliError> {
    let event_name = event.event.as_deref().unwrap_or("message");
    let data = match serde_json::from_str::<Value>(&event.data) {
        Ok(data) => data,
        Err(error) => {
            warn(&format!(
                "WARNING: skipping malformed JSON {event_name} event: {error}"
            ));
            return Ok(true);
        }
    };
    if let Some(warning) = control_warning(event_name, &data) {
        warn(&warning);
        return Ok(true);
    }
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
    let event_name = event.event.as_deref().unwrap_or("message");
    envelope.insert("event".to_string(), Value::String(event_name.to_string()));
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
            let mut parts = vec![time, node.to_string(), "log".to_string()];
            if let Some(level) = data
                .get("level")
                .and_then(Value::as_str)
                .filter(|level| !level.is_empty())
            {
                parts.push(level.to_string());
            }
            push_nonempty(&mut parts, text_field(data, "line"));
            parts.join(" ")
        }
        "resource" => render_resource(&time, node, data),
        "run" => {
            let mut parts = vec![time, node.to_string(), "run".to_string()];
            push_nonempty(&mut parts, text_field(data, "status"));
            if let Some(error) = format_error(data) {
                push_nonempty(&mut parts, &error);
            }
            parts.join(" ")
        }
        _ => format!("{time} {node} {event_name} {data}"),
    }
}

fn render_resource(time: &str, node: &str, data: &Value) -> String {
    let resource_type = text_field(data, "resource_type");
    let resource_name = text_field(data, "resource_name");
    let mut parts = vec![
        time.to_string(),
        node.to_string(),
        "resource".to_string(),
        format!("{resource_type}[{resource_name}]"),
    ];
    push_nonempty(&mut parts, text_field(data, "action"));
    push_nonempty(&mut parts, text_field(data, "status"));
    if let Some(duration) = data.get("duration_ms").and_then(Value::as_u64) {
        parts.push(format!("({duration}ms)"));
    }
    if let Some(error) = format_error(data) {
        push_nonempty(&mut parts, &error);
    }
    parts.join(" ")
}

fn push_nonempty(parts: &mut Vec<String>, value: &str) {
    if !value.is_empty() {
        parts.push(value.to_string());
    }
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
    fn organization_path_accepts_only_an_org_scoped_base_path() {
        assert!(has_organization_path("/organizations/acme"));
        assert!(has_organization_path("/organizations/acme/"));
        assert!(has_organization_path("/chef/organizations/acme"));

        assert!(!has_organization_path("/"));
        assert!(!has_organization_path("/organizations"));
        assert!(!has_organization_path("/organizations/acme/nodes"));
        assert!(!has_organization_path("/nodes"));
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

    #[test]
    fn retry_after_zero_and_missing_fall_back_to_backoff_and_positive_is_honored() {
        let overloaded_zero = ApiError::Server {
            status: 503,
            message: "overloaded".to_string(),
            retry_after_seconds: Some(0),
        };
        let mut backoff = Backoff::new();
        let (delay, notice) = connect_retry_notice(&overloaded_zero, &mut backoff);
        assert_eq!(delay, Duration::from_secs(1));
        assert!(notice.contains("retrying in 1s"), "{notice}");
        let (delay, _) = connect_retry_notice(&overloaded_zero, &mut backoff);
        assert_eq!(delay, Duration::from_secs(2));

        let overloaded_missing = ApiError::Server {
            status: 503,
            message: "overloaded".to_string(),
            retry_after_seconds: None,
        };
        let mut backoff = Backoff::new();
        let (delay, notice) = connect_retry_notice(&overloaded_missing, &mut backoff);
        assert_eq!(delay, Duration::from_secs(1));
        assert!(notice.contains("retrying in 1s"), "{notice}");
        assert_eq!(backoff.next(), Duration::from_secs(2));

        let overloaded_positive = ApiError::Server {
            status: 503,
            message: "overloaded".to_string(),
            retry_after_seconds: Some(7),
        };
        let mut backoff = Backoff::new();
        let (delay, notice) = connect_retry_notice(&overloaded_positive, &mut backoff);
        assert_eq!(delay, Duration::from_secs(7));
        assert!(notice.contains("retrying in 7s"), "{notice}");
        assert_eq!(backoff.next(), Duration::from_secs(1));
    }

    #[test]
    fn render_human_omits_missing_fields_without_extra_spaces() {
        assert_eq!(
            render_human(
                "log",
                &json!({"ts": "2026-12-16T10:00:01.120Z", "node_name": "web-01"})
            ),
            "10:00:01 web-01 log"
        );
        assert_eq!(
            render_human(
                "resource",
                &json!({
                    "ts": "2026-12-16T10:00:02.000Z",
                    "node_name": "web-01",
                    "resource_type": "service",
                    "resource_name": "nginx",
                    "action": "restart"
                })
            ),
            "10:00:02 web-01 resource service[nginx] restart"
        );
        assert_eq!(
            render_human(
                "run",
                &json!({
                    "ts": "2026-12-16T10:00:05.000Z",
                    "node_name": "web-01",
                    "error": "boom"
                })
            ),
            "10:00:05 web-01 run boom"
        );
    }

    #[test]
    fn backoff_starts_at_one_second_doubles_to_cap_and_resets() {
        let mut backoff = Backoff::new();
        let delays: Vec<u64> = (0..6).map(|_| backoff.next().as_secs()).collect();
        assert_eq!(delays, vec![1, 2, 4, 8, 16, 30]);
        assert_eq!(backoff.next().as_secs(), 30);
        backoff.reset();
        assert_eq!(backoff.next().as_secs(), 1);
    }

    #[test]
    fn json_envelope_defaults_unnamed_events_to_message() {
        let event = SseEvent {
            id: None,
            event: None,
            data: "{\"line\":\"x\"}".to_string(),
        };
        let rendered = render_json_envelope(&event, &json!({"line": "x"}));
        let envelope: Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(envelope["event"], json!("message"));
        assert_eq!(envelope["data"]["line"], json!("x"));
        assert!(envelope.get("id").is_none());
    }

    #[test]
    fn cursor_updates_from_every_id_and_clears_on_idless_resync() {
        let mut cursor = Some("old-1".to_string());

        let with_id = SseEvent {
            id: Some("boot-7".to_string()),
            event: Some("dropped".to_string()),
            data: "{}".to_string(),
        };
        update_cursor(&with_id, &mut cursor);
        assert_eq!(cursor.as_deref(), Some("boot-7"));

        let resync_with_id = SseEvent {
            id: Some("boot-8".to_string()),
            event: Some("resync".to_string()),
            data: "{}".to_string(),
        };
        update_cursor(&resync_with_id, &mut cursor);
        assert_eq!(cursor.as_deref(), Some("boot-8"));

        let resync_without_id = SseEvent {
            id: None,
            event: Some("resync".to_string()),
            data: "{}".to_string(),
        };
        update_cursor(&resync_without_id, &mut cursor);
        assert_eq!(cursor, None);

        let mut cursor = Some("keep".to_string());
        let plain_without_id = SseEvent {
            id: None,
            event: Some("log".to_string()),
            data: "{}".to_string(),
        };
        update_cursor(&plain_without_id, &mut cursor);
        assert_eq!(cursor.as_deref(), Some("keep"));

        let empty_id = SseEvent {
            id: Some(String::new()),
            event: Some("log".to_string()),
            data: "{}".to_string(),
        };
        update_cursor(&empty_id, &mut cursor);
        assert_eq!(cursor, None, "an empty id must clear the stored cursor");
    }
}
