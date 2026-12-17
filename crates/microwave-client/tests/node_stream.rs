#![expect(
    clippy::unwrap_used,
    reason = "integration test code: a panic is the assertion"
)]
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use assert_cmd::Command;
use microwave_client_auth::{load_private_key, sign_request, CanonicalRequest};
use predicates::prelude::*;
use serde_json::{json, Value};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const KEY_PEM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signing/key.pem"
));

const STREAM: &str = concat!(
    "id: boot-1\nevent: log\ndata: {\"org\":\"e2e\",\"node_name\":\"web-01\",\"run_id\":\"run-1\",\"ts\":\"2026-12-16T10:00:01.120Z\",\"kind\":\"log\",\"level\":\"info\",\"line\":\"hello world\"}\n\n",
    "id: boot-2\nevent: resource\ndata: {\"org\":\"e2e\",\"node_name\":\"web-01\",\"run_id\":\"run-1\",\"ts\":\"2026-12-16T10:00:02.000Z\",\"kind\":\"resource\",\"resource_type\":\"service\",\"resource_name\":\"nginx\",\"action\":\"restart\",\"status\":\"updated\",\"duration_ms\":18}\n\n",
    "id: boot-3\nevent: run\ndata: {\"org\":\"e2e\",\"node_name\":\"web-01\",\"run_id\":\"run-1\",\"ts\":\"2026-12-16T10:00:05.000Z\",\"kind\":\"run\",\"status\":\"failure\",\"error\":{\"class\":\"RuntimeError\",\"message\":\"boom\"}}\n\n",
    "id: boot-4\nevent: dropped\ndata: {\"dropped\":3}\n\n",
    "id: boot-5\nevent: resync\ndata: {}\n\n",
);

fn setup(dir: &Path) -> (PathBuf, PathBuf) {
    let key = dir.join("pivotal.pem");
    std::fs::write(&key, KEY_PEM).unwrap();
    (dir.join("home"), key)
}

fn mwc(server: &MockServer, home: &Path, key: &Path) -> Command {
    mwc_url(&format!("{}/organizations/e2e", server.uri()), home, key)
}

fn mwc_url(server_url: &str, home: &Path, key: &Path) -> Command {
    std::fs::create_dir_all(home).unwrap();
    let mut command = Command::cargo_bin("mwc").unwrap();
    command
        .env("HOME", home)
        .current_dir(home)
        .env_remove("CHEF_PROFILE")
        .env_remove("CHEF_CREDENTIALS_FILE")
        .env_remove("KNIFE_HOME")
        .args([
            "-s",
            server_url,
            "-u",
            "pivotal",
            "-k",
            key.to_str().unwrap(),
        ]);
    command
}

async fn mount_stream(server: &MockServer, body: &str) {
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/converge-stream"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .mount(server)
        .await;
}

fn header(request: &Request, name: &str) -> String {
    request
        .headers
        .get(name)
        .unwrap_or_else(|| panic!("missing header {name}"))
        .to_str()
        .unwrap()
        .to_string()
}

fn verify_signed_path(request: &Request, path_without_query: &str) {
    let key = load_private_key(KEY_PEM).unwrap();
    let timestamp = header(request, "x-ops-timestamp");
    let expected = sign_request(
        &key,
        &CanonicalRequest {
            method: "GET",
            path: path_without_query,
            body: b"",
            user_id: "pivotal",
            timestamp: &timestamp,
            api_version: "2",
        },
    )
    .unwrap();

    let mut actual = Vec::new();
    for index in 1.. {
        match request.headers.get(format!("x-ops-authorization-{index}")) {
            Some(value) => actual.push(value.to_str().unwrap().to_string()),
            None => break,
        }
    }
    assert!(!actual.is_empty(), "missing X-Ops-Authorization headers");
    assert_eq!(
        actual, expected.authorization,
        "the signature must cover {path_without_query} without the query string"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn node_stream_prints_human_lines_and_warnings_separately() {
    let server = MockServer::start().await;
    mount_stream(&server, STREAM).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "stream", "--no-reconnect"])
        .assert()
        .code(0)
        .stdout(concat!(
            "10:00:01 web-01 log info hello world\n",
            "10:00:02 web-01 resource service[nginx] restart updated (18ms)\n",
            "10:00:05 web-01 run failure RuntimeError: boom\n",
        ))
        .stderr(
            predicate::str::contains("dropped 3 events").and(predicate::str::contains("resync")),
        );

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0].headers.get("last-event-id").is_none(),
        "no Last-Event-ID is sent without --last-event-id"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn node_stream_json_is_ndjson_data_only() {
    let server = MockServer::start().await;
    mount_stream(&server, STREAM).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    let output = mwc(&server, &home, &key)
        .args(["node", "stream", "-F", "json", "--no-reconnect"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("dropped 3 events"), "{stderr}");
    assert!(stderr.contains("resync"), "{stderr}");
    assert!(!stdout.contains("dropped"), "{stdout}");
    assert!(!stdout.contains("resync"), "{stdout}");

    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{stdout}");
    let objects: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(objects[0]["id"], json!("boot-1"));
    assert_eq!(objects[0]["event"], json!("log"));
    assert_eq!(objects[0]["data"]["line"], json!("hello world"));
    assert_eq!(objects[1]["id"], json!("boot-2"));
    assert_eq!(objects[1]["event"], json!("resource"));
    assert_eq!(objects[1]["data"]["duration_ms"], json!(18));
    assert_eq!(objects[2]["id"], json!("boot-3"));
    assert_eq!(objects[2]["event"], json!("run"));
    assert_eq!(objects[2]["data"]["status"], json!("failure"));
}

#[tokio::test(flavor = "multi_thread")]
async fn node_stream_node_filter_is_encoded_and_signed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/converge-stream"))
        .and(query_param("node", "web 1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(STREAM),
        )
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "stream", "web 1", "--no-reconnect"])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.url.path(), "/organizations/e2e/converge-stream");
    assert_eq!(request.url.query(), Some("node=web%201"));
    verify_signed_path(request, "/organizations/e2e/converge-stream");
}

#[tokio::test(flavor = "multi_thread")]
async fn node_stream_rejects_yaml_and_pp() {
    for format in ["yaml", "pp"] {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let (home, key) = setup(dir.path());

        mwc(&server, &home, &key)
            .args(["-F", format, "node", "stream"])
            .assert()
            .code(1)
            .stderr(predicate::str::contains("supports"));

        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "-F {format} must be rejected before connecting"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn node_stream_requires_an_organization_scoped_server_url() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc_url(&server.uri(), &home, &key)
        .args(["node", "stream", "--no-reconnect"])
        .assert()
        .code(1)
        .stderr(
            predicate::str::contains("chef_server_url")
                .and(predicate::str::contains("organizations/<org>"))
                .and(predicate::str::contains("converge_stream").not()),
        );

    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "a flat server URL must fail before connecting"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn node_stream_404_without_node_hints_at_server_config() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/converge-stream"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"error": "not found"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "stream", "--no-reconnect"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("converge_stream"));
}

#[tokio::test(flavor = "multi_thread")]
async fn node_stream_404_with_node_does_not_hint_at_server_config() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/converge-stream"))
        .and(query_param("node", "missing-1"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"error": "not found"})))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "stream", "missing-1", "--no-reconnect"])
        .assert()
        .code(1)
        .stderr(
            predicate::str::contains("404").and(predicate::str::contains("converge_stream").not()),
        );
}

#[tokio::test(flavor = "multi_thread")]
async fn node_stream_skips_malformed_json_with_warning() {
    let body = concat!(
        "id: boot-1\nevent: log\ndata: {\"org\":\"e2e\",\"node_name\":\"web-01\",\"kind\":\"log\",\"ts\":\"2026-12-16T10:00:01.000Z\",\"line\":\"first\"}\n\n",
        "id: boot-2\nevent: log\ndata: {bad\n\n",
        "id: boot-3\nevent: log\ndata: {\"org\":\"e2e\",\"node_name\":\"web-01\",\"kind\":\"log\",\"ts\":\"2026-12-16T10:00:03.000Z\",\"line\":\"after\"}\n\n",
    );
    let server = MockServer::start().await;
    mount_stream(&server, body).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "stream", "--no-reconnect"])
        .assert()
        .code(0)
        .stdout("10:00:01 web-01 log first\n10:00:03 web-01 log after\n")
        .stderr(predicate::str::contains("malformed JSON"));
}

#[tokio::test(flavor = "multi_thread")]
async fn node_stream_no_reconnect_transport_error_exits_1() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let url = format!("http://{address}/organizations/e2e");

    let started = Instant::now();
    mwc_url(&url, &home, &key)
        .args(["node", "stream", "--no-reconnect"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("failed"));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "--no-reconnect must fail fast"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn node_stream_forwards_initial_last_event_id() {
    let server = MockServer::start().await;
    mount_stream(&server, SAMPLE).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args([
            "node",
            "stream",
            "--last-event-id",
            "boot-9",
            "--no-reconnect",
        ])
        .assert()
        .code(0);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(header(&requests[0], "last-event-id"), "boot-9");
}

const SAMPLE: &str = "id: boot-1\nevent: log\ndata: {\"org\":\"e2e\",\"node_name\":\"web-01\",\"kind\":\"log\",\"ts\":\"2026-12-16T10:00:01.000Z\",\"line\":\"hello\"}\n\n";

const FINITE_STREAM: &str = "id: boot-9\nevent: log\ndata: {\"org\":\"e2e\",\"node_name\":\"web-01\",\"run_id\":\"run-1\",\"ts\":\"2026-12-16T10:00:01.120Z\",\"kind\":\"log\",\"level\":\"info\",\"line\":\"first\"}\n\n";

async fn mount_403(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/converge-stream"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({"error": "denied"})))
        .expect(1)
        .mount(server)
        .await;
}

async fn mount_once(server: &MockServer, body: &str) {
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/converge-stream"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(body),
        )
        .up_to_n_times(1)
        .mount(server)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn decoder_protocol_errors_are_fatal_without_reconnect() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/converge-stream"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_bytes(b"data: \xff\n\n".to_vec()),
        )
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "stream"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(
            predicate::str::contains("invalid event stream")
                .and(predicate::str::contains("reconnecting").not()),
        );

    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests.len(),
        1,
        "a deterministic decoder error must not reconnect"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn malformed_control_event_warns_malformed_json_and_advances_cursor() {
    let server = MockServer::start().await;
    mount_once(&server, "id: boot-6\nevent: dropped\ndata: {bad\n\n").await;
    mount_403(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "stream"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(
            predicate::str::contains("malformed JSON")
                .and(predicate::str::contains("dropped 0 events").not()),
        );

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(header(&requests[1], "last-event-id"), "boot-6");
}

#[tokio::test(flavor = "multi_thread")]
async fn reconnect_resumes_with_last_event_id() {
    let server = MockServer::start().await;
    mount_once(&server, FINITE_STREAM).await;
    mount_403(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "stream"])
        .assert()
        .code(1)
        .stdout("10:00:01 web-01 log info first\n")
        .stderr(predicate::str::contains("reconnecting").and(predicate::str::contains("403")));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[0].headers.get("last-event-id").is_none(),
        "the first request has no Last-Event-ID"
    );
    assert_eq!(header(&requests[1], "last-event-id"), "boot-9");
    verify_signed_path(&requests[1], "/organizations/e2e/converge-stream");
}

#[tokio::test(flavor = "multi_thread")]
async fn resync_without_id_clears_the_cursor() {
    let server = MockServer::start().await;
    mount_once(&server, "event: resync\ndata: {}\n\n").await;
    mount_403(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "stream", "--last-event-id", "old-1"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("resync"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(header(&requests[0], "last-event-id"), "old-1");
    assert!(
        requests[1].headers.get("last-event-id").is_none(),
        "an id-less resync must clear the stored cursor"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn empty_id_clears_the_cursor() {
    let server = MockServer::start().await;
    mount_once(
        &server,
        concat!(
            "id: boot-1\nevent: log\ndata: {\"org\":\"e2e\",\"node_name\":\"web-01\",\"kind\":\"log\",\"ts\":\"2026-12-16T10:00:01.000Z\",\"line\":\"first\"}\n\n",
            "id:\nevent: log\ndata: {\"org\":\"e2e\",\"node_name\":\"web-01\",\"kind\":\"log\",\"ts\":\"2026-12-16T10:00:02.000Z\",\"line\":\"second\"}\n\n",
        ),
    )
    .await;
    mount_403(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "stream"])
        .assert()
        .code(1)
        .stdout("10:00:01 web-01 log first\n10:00:02 web-01 log second\n");

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[1].headers.get("last-event-id").is_none(),
        "an empty id field must clear the stored cursor"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn control_event_and_malformed_json_ids_advance_the_cursor() {
    let server = MockServer::start().await;
    mount_once(
        &server,
        concat!(
            "id: boot-7\nevent: dropped\ndata: {\"dropped\":2}\n\n",
            "id: boot-8\nevent: log\ndata: {bad\n\n",
        ),
    )
    .await;
    mount_403(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "stream"])
        .assert()
        .code(1)
        .stdout("")
        .stderr(
            predicate::str::contains("dropped 2 events")
                .and(predicate::str::contains("malformed JSON")),
        );

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(header(&requests[1], "last-event-id"), "boot-8");
}

#[tokio::test(flavor = "multi_thread")]
async fn initial_503_retries_honoring_retry_after_until_fatal_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/converge-stream"))
        .respond_with(
            ResponseTemplate::new(503)
                .insert_header("retry-after", "0")
                .set_body_json(json!({"error": "overloaded"})),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    mount_403(&server).await;

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());

    mwc(&server, &home, &key)
        .args(["node", "stream"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("overloaded").and(predicate::str::contains("retrying")));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);

    let no_reconnect_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/converge-stream"))
        .respond_with(
            ResponseTemplate::new(503)
                .insert_header("retry-after", "0")
                .set_body_json(json!({"error": "overloaded"})),
        )
        .expect(1)
        .mount(&no_reconnect_server)
        .await;

    mwc(&no_reconnect_server, &home, &key)
        .args(["node", "stream", "--no-reconnect"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("503"));

    let requests = no_reconnect_server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn initial_transport_error_fails_fast_without_reconnect() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);

    let dir = tempfile::tempdir().unwrap();
    let (home, key) = setup(dir.path());
    let url = format!("http://{address}/organizations/e2e");

    let started = Instant::now();
    mwc_url(&url, &home, &key)
        .args(["node", "stream"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("failed"));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "initial transport errors must fail fast without reconnect"
    );
}
