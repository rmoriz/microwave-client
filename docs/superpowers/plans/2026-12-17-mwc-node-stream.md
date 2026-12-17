# `mwc node stream` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add `mwc node stream [NODE]` to display Microwave's live converge SSE stream as readable lines or NDJSON, with signed streaming GET, incremental SSE decoding, automatic `Last-Event-ID` reconnect, and actionable errors.

**Architecture:** `microwave-client-api` gains a signed streaming `GET` that returns an unbuffered response and carries `Retry-After` on `Server` errors. `microwave-client` gains a pure incremental SSE decoder and a `node_stream` command that loops over the signed stream, renders `log`/`resource`/`run` events, keeps control events on stderr, and reconnects with backoff and the latest event id.

**Tech Stack:** Rust 1.94, clap, tokio, reqwest 0.13 (`stream`), serde_json, chrono, thiserror, wiremock, assert_cmd.

**Spec:** `docs/superpowers/specs/2026-12-17-mwc-node-stream-design.md`

## Global Constraints

- Signed requests use protocol 1.3 only; query string and unsigned extra headers (`Last-Event-ID`) are not part of the signed canonical request.
- Stdout carries data events only; warnings, control events (`dropped`, `resync`), malformed-JSON notices, reconnect progress and retry notices go to stderr.
- Control events never go to stdout, including with `-F json`.
- `-F summary` and `-F text` print human-readable lines; `-F json` prints one compact data-event envelope per line (NDJSON); `-F yaml` and `-F pp` are rejected with a clear error.
- Every event with an `id` updates the reconnect cursor, including control and malformed-JSON events; an id-less `resync` clears the stored cursor (including an initial `--last-event-id`).
- Backoff starts at 1 second, doubles to 30 seconds, resets after a connection receives an event; `503` honors `Retry-After` seconds or falls back to the current backoff and also retries on the initial connection.
- Before the first stream is established, transport/TLS and non-503 HTTP errors fail immediately with exit 1; fatal client errors (`401`, `403`, `404`, other `4xx`) never retry.
- `--no-reconnect` disables every retry including initial `503`: initial failures exit 1; after an open stream, clean EOF exits 0 and a transport error exits 1.
- `--color` stays accepted but output remains uncolored in v1.
- Keep `completions/bash/mwc.bash` and `completions/zsh/_mwc` regenerated after clap changes.
- No new workspace dependency is needed for SSE parsing.

## Review Focus

- SSE chunks split mid-line, mid-CRLF, mid-UTF-8 character, or deliver several events at once must decode identically; pinned in Task 2.
- A stream event larger than 1 MiB must fail with a bounded-buffer error instead of growing memory; pinned in Task 2.
- Control/malformed events must never pollute NDJSON stdout, while still advancing the resume cursor; pinned in Task 3/4.
- Reconnect must send a freshly signed request with the latest `Last-Event-ID`, and an id-less `resync` must clear it so the next reconnect starts live; pinned in Task 4.
- Initial wrong URL/closed port must fail fast instead of looping, while initial `503` with `Retry-After` retries; pinned in Task 4.
- A closed stdout (for example `mwc node stream -F json | head -1`) must exit cleanly rather than report a write error; pinned in Task 3.
- `?node=` names with spaces/special characters must be URL-encoded and not change the signed path; pinned in Task 1/3.

---

### Task 1: Signed streaming GET and `Retry-After` on API errors

**Files:**
- Modify: `crates/microwave-client-api/src/error.rs`
- Modify: `crates/microwave-client-api/src/lib.rs`
- Test: `crates/microwave-client-api/tests/api.rs`
- Modify exhaustive matches in `crates/microwave-client/src/commands/user.rs` (`ApiError::Server` patterns)

**Interfaces:**
- Consumes: existing `ApiClient` signing/config/proxy/TLS path and `ApiError::from_response`.
- Produces:
  - `ApiError::Server { status: u16, message: String, retry_after_seconds: Option<u64> }` (`Display` stays `HTTP {status}: {message}`; `from_response` keeps returning `retry_after_seconds: None`; new `pub(crate) fn from_response_with_retry_after(status: u16, body: &[u8], retry_after_seconds: Option<u64>) -> Self`).
  - `pub async fn get_stream(&self, path: &str, extra_headers: &[(&str, &str)]) -> Result<reqwest::Response, ApiError>` on `ApiClient`.

- [ ] **Step 1: Write the failing tests**

Append to `crates/microwave-client-api/tests/api.rs`:

```rust
#[tokio::test]
async fn stream_get_is_signed_and_forwards_extra_headers() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/converge-stream"))
        .and(query_param("node", "web 1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string("data: {}\n\n"),
        )
        .mount(&server)
        .await;

    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    let mut response = client
        .get_stream("converge-stream?node=web%201", &[("last-event-id", "boot-1")])
        .await
        .unwrap();

    assert_eq!(header_from_response(&response, "content-type"), "text/event-stream");
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.unwrap() {
        body.extend_from_slice(&chunk);
    }
    assert_eq!(body, b"data: {}\n\n");

    let requests = server.received_requests().await.unwrap();
    let request = &requests[0];
    assert_eq!(header(request, "accept"), "text/event-stream");
    assert_eq!(header(request, "last-event-id"), "boot-1");
    assert_eq!(
        header(request, "x-ops-content-hash"),
        "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="
    );
    let canonical = verify_signature(request, "2");
    assert!(canonical.contains("Path:/organizations/e2e/converge-stream"));
    assert!(!canonical.contains("?node="));
}

#[tokio::test]
async fn stream_errors_keep_retry_after_seconds() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/overflow"))
        .respond_with(
            ResponseTemplate::new(503)
                .insert_header("retry-after", "3")
                .set_body_json(serde_json::json!({"error": ["overloaded"]})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/organizations/e2e/missing"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_json(serde_json::json!({"error": ["not found"]})),
        )
        .mount(&server)
        .await;

    let client = ApiClient::new(&config(&server), 0, None).unwrap();
    match client.get_stream("overflow", &[]).await.unwrap_err() {
        microwave_client_api::ApiError::Server {
            status,
            message,
            retry_after_seconds,
        } => {
            assert_eq!(status, 503);
            assert!(message.contains("overloaded"), "{message}");
            assert_eq!(retry_after_seconds, Some(3));
        }
        other => panic!("expected Server error, got {other:?}"),
    }
    let error = client.get_stream("missing", &[]).await.unwrap_err().to_string();
    assert!(error.contains("404"), "{error}");
    assert!(error.contains("not found"), "{error}");
}
```

Use existing `header`/`verify_signature` helpers; add:

```rust
fn header_from_response(response: &reqwest::Response, name: &str) -> String {
    response
        .headers()
        .get(name)
        .unwrap_or_else(|| panic!("missing response header {name}"))
        .to_str()
        .unwrap()
        .to_string()
}
```

Add one invalid-extra-header case: `get_stream("x", &[("bad header", "v")])` returns `ApiError::Config`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p microwave-client-api --test api stream_`

Expected: compile failure — `get_stream`, the `Server` variant field, and the helpers do not exist.

- [ ] **Step 3: Implement the API change**

- In `error.rs`, add `retry_after_seconds: Option<u64>` to `Server`, keep `from_response` delegating with `None`, add `from_response_with_retry_after`; update the exhaustive `{ status, message }` matches in `microwave-client/src/commands/user.rs`.
- In `lib.rs`, factor request signing/header construction into a private helper so `request` and `get_stream` share it without changing existing signatures.
- `get_stream` sends a signed GET with `Accept: text/event-stream`, forwards extra headers (validate names/values; invalid input returns `ApiError::Config`), preserves query in the URL while signing only `url.path()`, and reuses verbosity/bastion/proxy/TLS behavior.
- On non-2xx, parse `Retry-After` as `u64` seconds from the response headers, read the error body, and return `ApiError::from_response_with_retry_after`. On 2xx return `reqwest::Response` without reading the body.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p microwave-client-api --test api`

Expected: all API tests pass.

- [ ] **Step 5: Commit**

```bash
git add crates/microwave-client-api/src/lib.rs crates/microwave-client-api/src/error.rs crates/microwave-client-api/tests/api.rs crates/microwave-client/src/commands/user.rs
git commit -m "feat(api): add signed streaming GET with retry-after metadata"
```

---

### Task 2: Incremental SSE decoder

**Files:**
- Create: `crates/microwave-client/src/sse.rs`
- Modify: `crates/microwave-client/src/lib.rs` (add `pub mod sse;`)

**Interfaces:**
- Consumes: nothing.
- Produces:
  - `pub struct SseEvent { pub id: Option<String>, pub event: Option<String>, pub data: String }` (`Debug, Clone, PartialEq, Eq`)
  - `pub struct SseDecoder` with `pub fn new() -> Self`, `pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, SseError>` (`Default` impl)
  - `pub enum SseError { TooLarge { limit: usize }, InvalidUtf8 }` (`Debug, thiserror::Error, PartialEq, Eq`)
  - `pub const MAX_EVENT_BYTES: usize = 1_048_576`

- [ ] **Step 1: Write the failing unit tests**

In `sse.rs` `#[cfg(test)]`:

```rust
#[test]
fn decodes_events_across_arbitrary_chunk_splits() {
    let input = "id: boot-1\nevent: log\ndata: {\"a\":\"café\"}\n\nid: boot-2\nevent: run\ndata: {\"status\":\"success\"}\n\n";
    for chunk_size in 1..=input.len() {
        let mut decoder = SseDecoder::new();
        let mut events = Vec::new();
        for chunk in input.as_bytes().chunks(chunk_size) {
            events.extend(decoder.push(chunk).unwrap());
        }
        assert_eq!(events.len(), 2, "chunk_size {chunk_size}");
        assert_eq!(events[0].id.as_deref(), Some("boot-1"));
        assert_eq!(events[0].event.as_deref(), Some("log"));
        assert_eq!(events[0].data, "{\"a\":\"café\"}");
        assert_eq!(events[1].id.as_deref(), Some("boot-2"));
        assert_eq!(events[1].event.as_deref(), Some("run"));
    }
}

#[test]
fn handles_crlf_comments_multiline_data_and_control_events() {
    let mut decoder = SseDecoder::new();
    let events = decoder
        .push(b": keepalive\r\n\r\nretry: 1000\r\nid: boot-1\r\nevent: resync\r\ndata: {}\r\n\r\n")
        .unwrap();
    assert_eq!(
        events,
        vec![SseEvent {
            id: Some("boot-1".to_string()),
            event: Some("resync".to_string()),
            data: "{}".to_string(),
        }]
    );

    let events = decoder.push(b"data: one\ndata: two\n\n").unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].id, None);
    assert_eq!(events[0].event, None);
    assert_eq!(events[0].data, "one\ntwo");

    assert_eq!(decoder.push(b": only a comment\n\n").unwrap(), Vec::new());
    assert_eq!(decoder.push(b"event: run\n\n").unwrap(), Vec::new());
}

#[test]
fn rejects_oversized_events_and_invalid_utf8() {
    let mut decoder = SseDecoder::new();
    let huge = vec![b'x'; MAX_EVENT_BYTES + 1];
    assert_eq!(decoder.push(&huge), Err(SseError::TooLarge { limit: MAX_EVENT_BYTES }));
    let mut decoder = SseDecoder::new();
    assert_eq!(decoder.push(b"data: \xff\n\n"), Err(SseError::InvalidUtf8));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p microwave-client sse::`

Expected: compile failure because `sse` does not exist.

- [ ] **Step 3: Implement `SseDecoder`**

Implement raw-byte line buffering with UTF-8 validation per complete line; strip trailing `\r`; dispatch on blank line; strip one optional leading space after `:`; support `id`, `event`, `data`; join multiple `data` lines with `\n`; ignore comment lines and other fields; emit only when accumulated data is non-empty. Enforce `MAX_EVENT_BYTES` on pending line plus accumulated event data. Update `lib.rs` to expose the module.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p microwave-client sse::`

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/microwave-client/src/sse.rs crates/microwave-client/src/lib.rs
git commit -m "feat(sse): add incremental server-sent events decoder"
```

---

### Task 3: `mwc node stream` command, rendering, first connection, completions

**Files:**
- Create: `crates/microwave-client/src/commands/node_stream.rs`
- Modify: `crates/microwave-client/src/commands/mod.rs` (register module)
- Modify: `crates/microwave-client/src/commands/node.rs` (add `NodeCommand::Stream(StreamArgs)` and dispatch)
- Create: `crates/microwave-client/tests/node_stream.rs`
- Modify: `completions/bash/mwc.bash`, `completions/zsh/_mwc` (regenerate)

**Interfaces:**
- Consumes: `ApiClient::get_stream`, `ApiError::Server { status, message, retry_after_seconds }`, `SseDecoder`/`SseEvent`, `Session`, `microwave_client_api::url::encode_query`.
- Produces:
  - `pub struct StreamArgs { pub node: Option<String>, pub last_event_id: Option<String>, pub no_reconnect: bool }` (clap `Args`)
  - `pub async fn run(session: &Session, args: StreamArgs) -> Result<(), CliError>`
  - Internal helpers with unit tests: `render_human(event_name: &str, data: &Value) -> String`, `control_warning(event_name: &str, data: &Value) -> Option<String>`, `write_line(stdout: &mut impl Write, line: &str) -> Result<bool, CliError>` (returns `false` on `BrokenPipe`).

- [ ] **Step 1: Write the failing tests**

Unit tests in `node_stream.rs`:
- `render_human` exact lines using the design sample:
  - log with level: `10:00:01 web-01 log info hello world`
  - log without level: `10:00:01 web-01 log hello`
  - resource with duration: `10:00:02 web-01 resource service[nginx] restart updated (18ms)`
  - run failure: `10:00:05 web-01 run failure RuntimeError: boom`
  - unknown kind fallback includes time, node, event name and compact JSON.
- `control_warning("dropped", json!({"dropped": 3}))` contains `dropped 3 events`; `control_warning("resync", json!({}))` contains `resync`.
- `write_line` with a writer returning `io::ErrorKind::BrokenPipe` returns `Ok(false)`.

Integration tests in `crates/microwave-client/tests/node_stream.rs` (reuse the `setup`/`mwc` pattern from `list_show.rs`):

```rust
const STREAM: &str = concat!(
    "id: boot-1\nevent: log\ndata: {\"org\":\"e2e\",\"node_name\":\"web-01\",\"run_id\":\"run-1\",\"ts\":\"2026-12-16T10:00:01.120Z\",\"kind\":\"log\",\"level\":\"info\",\"line\":\"hello world\"}\n\n",
    "id: boot-2\nevent: resource\ndata: {\"org\":\"e2e\",\"node_name\":\"web-01\",\"run_id\":\"run-1\",\"ts\":\"2026-12-16T10:00:02.000Z\",\"kind\":\"resource\",\"resource_type\":\"service\",\"resource_name\":\"nginx\",\"action\":\"restart\",\"status\":\"updated\",\"duration_ms\":18}\n\n",
    "id: boot-3\nevent: run\ndata: {\"org\":\"e2e\",\"node_name\":\"web-01\",\"run_id\":\"run-1\",\"ts\":\"2026-12-16T10:00:05.000Z\",\"kind\":\"run\",\"status\":\"failure\",\"error\":{\"class\":\"RuntimeError\",\"message\":\"boom\"}}\n\n",
    "id: boot-4\nevent: dropped\ndata: {\"dropped\":3}\n\n",
    "id: boot-5\nevent: resync\ndata: {}\n\n",
);
```

Tests:
- `node_stream_prints_human_lines_and_warnings_separately`: mock 200 `content-type: text/event-stream` with `STREAM`; run `node stream --no-reconnect`; code 0; stdout exactly the three human lines; stderr contains `dropped 3 events` and `resync`; stdout does not contain `dropped`/`resync`.
- `node_stream_json_is_ndjson_data_only`: `-F json`; parse each stdout line as JSON; exactly 3 objects with `id`, `event`, `data`; no control event in stdout; stderr has warnings.
- `node_stream_node_filter_is_encoded_and_signed`: mock with `query_param("node", "web 1")`, run `node stream "web 1" --no-reconnect`; assert one request with raw query `node=web%201` and canonical path excludes the query.
- `node_stream_rejects_yaml_and_pp`: `-F yaml` and `-F pp` exit 1, stderr contains `supports`/format hint, no request needed.
- `node_stream_404_without_node_hints_at_server_config`: mock 404 JSON; run without node; exit 1; stderr contains `converge_stream`.
- `node_stream_skips_malformed_json_with_warning`: stream with a valid event before and after a malformed `data: {bad`; valid events printed, warning on stderr.
- `node_stream_no_reconnect_transport_error_exits_1`: point at a closed local port; `--no-reconnect` exits 1 quickly.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p microwave-client node_stream`

Expected: compile failure — `node_stream` module / `NodeCommand::Stream` missing.

- [ ] **Step 3: Implement args, dispatch, rendering, and single-connection loop**

- Add `NodeCommand::Stream(StreamArgs)` (`/// Stream live converge logs from nodes.`) and dispatch.
- In `node_stream.rs`:
  - Reject `OutputFormat::Yaml`/`Pp` before connecting with `CliError::Message("node stream supports -F summary, text and json".to_string())`.
  - Build path `converge-stream` plus `?node=<encode_query(node)>` when `node` is set.
  - Connect via `session.api().await?.get_stream(&path, headers)` where `headers` includes `("last-event-id", id)` only when present.
  - Read chunks (`response.chunk().await`), feed `SseDecoder`, map chunk errors via `ApiError` transport conversion or `CliError::Message`; on a clean EOF with `--no-reconnect` return `Ok(())`; transport error with `--no-reconnect` returns exit 1.
  - For each `SseEvent`: if `event` is `dropped`/`resync`, parse data if possible and print `WARNING: ...` to stderr; otherwise parse `data` as JSON, warn and skip malformed JSON, render human (`OutputFormat::Summary`/`Text`) or a compact JSON envelope (`OutputFormat::Json`), and write/flush; stop cleanly on `BrokenPipe`.
  - For now (this task), when not `--no-reconnect` and the stream ends/errors, reconnect after 1 second without cursor/backoff handling; Task 4 replaces that with the full reconnect state machine.
  - Non-2xx errors: map `404` without `--node` to add a hint containing `converge_stream`/`[converge_stream] enabled = true`; other API errors flow through. Initial errors without reconnect exit 1.

- [ ] **Step 4: Regenerate completions**

Run:

```bash
cargo run -p microwave-client -- completions bash --output completions
cargo run -p microwave-client -- completions zsh --output completions
```

Expected: `completions/bash/mwc.bash` and `completions/zsh/_mwc` include `node stream`; `cargo test -p microwave-client completions::` passes.

- [ ] **Step 5: Run tests to verify they pass**

Run: `cargo test -p microwave-client node_stream` and `cargo test -p microwave-client completions::`

Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/microwave-client/src/commands/node_stream.rs crates/microwave-client/src/commands/mod.rs crates/microwave-client/src/commands/node.rs crates/microwave-client/tests/node_stream.rs completions/bash/mwc.bash completions/zsh/_mwc
git commit -m "feat(node): add node stream command for live converge logs"
```

---

### Task 4: Reconnect cursor, backoff, `503` retry and initial-failure rules

**Files:**
- Modify: `crates/microwave-client/src/commands/node_stream.rs`
- Modify: `crates/microwave-client/tests/node_stream.rs`

**Interfaces:**
- Consumes: Task 3 command flow, `ApiError::Server { status, retry_after_seconds, .. }`, `SseEvent.id`.
- Produces: internal `Backoff` (`fn next(&mut self) -> Duration`, `fn reset(&mut self)`) with unit tests; reconnect behavior in `run`.

- [ ] **Step 1: Write the failing tests**

Unit tests in `node_stream.rs`:
```rust
#[test]
fn backoff_starts_at_one_second_doubles_to_cap_and_resets() {
    let mut backoff = Backoff::new();
    let delays: Vec<u64> = (0..6).map(|_| backoff.next().as_secs()).collect();
    assert_eq!(delays, vec![1, 2, 4, 8, 16, 30]);
    assert_eq!(backoff.next().as_secs(), 30);
    backoff.reset();
    assert_eq!(backoff.next().as_secs(), 1);
}
```

Integration tests in `tests/node_stream.rs` using wiremock `up_to_n_times` / `expect`:
- `reconnect_resumes_with_last_event_id`: first mock (`up_to_n_times(1)`) returns finite SSE with final event `id: boot-9`; second mock returns 403 JSON (`expect(1)`). Run `node stream` (no `--no-reconnect`); expect exit 1; stdout has first event; stderr has reconnect notice; inspect received requests: request 2 has `last-event-id: boot-9` and valid signing headers (signature verifies for its path).
- `resync_without_id_clears_the_cursor`: run with `--last-event-id old-1`; first stream sends an id-less `event: resync` then closes; request 1 must carry `last-event-id: old-1`, request 2 must NOT have a `last-event-id` header; respond 403 on second to end test. Also assert warning on stderr.
- `control_event_and_malformed_json_ids_advance_the_cursor`: stream sends a control `dropped` event with `id: boot-7` or malformed JSON event with `id: boot-8`, then closes; next request carries that latest id.
- `initial_503_retries_honoring_retry_after_until_fatal_error`: first mock 503 with `Retry-After: 0` (`up_to_n_times(1)`), second 403; run without `--no-reconnect`; expect two requests, exit 1, stderr mentions retry/overload; with `--no-reconnect` an initial 503 exits 1 with only one request.
- `initial_transport_error_fails_fast_without_reconnect`: closed port with no `--no-reconnect`; exits 1 within a few seconds with one attempt (cannot easily count, assert timeout/code).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p microwave-client node_stream`

Expected: new reconnect tests fail (missing header/backoff/503 classification).

- [ ] **Step 3: Implement the reconnect state machine**

- Add `Backoff` with `Duration` starting at 1s, doubling capped at 30s; call `reset()` after a connection receives any event.
- Track `last_event_id`: initialize from `args.last_event_id`; update on every SSE event with `Some(id)` (data, control, malformed-JSON alike); on id-less `resync`, set to `None`.
- First connection vs established: initial transport/TLS/non-503 HTTP errors return exit 1 (no retry); initial `503` retries after `retry_after_seconds.unwrap_or(backoff.next())` unless `--no-reconnect`; after a successful open, retryable EOF/transport errors and `503` reconnect with the stored cursor and backoff; `401`/`403`/`404`/other `4xx` are fatal and never retry.
- Reconnect notices to stderr (for example `WARNING: stream disconnected; reconnecting in Ns`); `503` waits `Retry-After` when present. `--no-reconnect` remains single-attempt as in Task 3 (clean EOF 0, errors 1).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p microwave-client node_stream`

Expected: PASS, including backoff unit test and reconnect integration tests.

- [ ] **Step 5: Commit**

```bash
git add crates/microwave-client/src/commands/node_stream.rs crates/microwave-client/tests/node_stream.rs
git commit -m "feat(node): reconnect converge stream with cursor and backoff"
```

---

### Task 5: README documentation and full workspace verification

**Files:**
- Modify: `README.md` (command table `node` row and a `Node stream` section; Known gaps if needed)
- Test: existing workspace suites

**Interfaces:**
- Consumes: all previous tasks.
- Produces: user-facing documentation and a green workspace.

- [ ] **Step 1: Update README**

- Add `stream` to the `node` command table row.
- Add a `Node stream` section covering `mwc node stream [NODE]`, `?node=` filtering, default human output, `-F json` NDJSON envelope with `id`/`event`/`data`, stderr control warnings, `--last-event-id`, `--no-reconnect`, reconnect/backoff and `503` retry behavior, `-F yaml`/`-F pp` rejection, server opt-in (`[converge_stream] enabled = true`), and the live-only/no-history limitation.

- [ ] **Step 2: Run the full gate**

Run:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Expected: all commands exit 0.

- [ ] **Step 3: Commit**

```bash
git add README.md
git commit -m "docs(readme): document mwc node stream"
```

---

## Verification

- `cargo test -p microwave-client-api --test api` covers signed streaming GET, query/header forwarding and `Retry-After`.
- `cargo test -p microwave-client sse::` covers SSE chunk boundaries, CRLF, comments, multiline data, control events, malformed UTF-8 and size bound.
- `cargo test -p microwave-client node_stream` covers human/NDJSON output, control warnings on stderr, node filter encoding, error hints, reconnect cursor/backoff/503/initial-failure rules, and `--no-reconnect`.
- Completion drift test passes after regenerating bash/zsh completions.
- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` are the final gate.
