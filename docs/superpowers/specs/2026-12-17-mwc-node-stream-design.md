# `mwc node stream` — live converge log display

- **Date:** 2026-12-17
- **Status:** Proposed for approval
- **Scope:** `crates/microwave-client-api`, `crates/microwave-client`, `README.md`,
  `completions/`
- **Approach chosen:** A — dedicated live-tail command backed by a signed
  streaming GET and an SSE decoder

## Intent

Microwave now exposes an opt-in live converge stream
(`GET /organizations/:org/converge-stream`, Server-Sent Events) where a node's
`cinc-client` run ships `log`, `resource`, and `run` events during the
converge. Operators should be able to watch that stream from `mwc` without
hand-signing `curl` requests or writing a custom SSE consumer.

This first slice is the **display** half: consuming and rendering the live
stream. Ingesting/publishing events from `mwc` is a separate later slice.

The command lives under `node` as `mwc node stream`, not as `mwc converge`:
"converge" could be read as a push command that triggers a converge on a node,
while this command tails converge output. The designation "stream" matches the
server feature and leaves the name open for a future action command.

## What exists today

- The server mounts `POST` and `GET /organizations/:org/converge-stream` only
  when `[converge_stream] enabled = true`; otherwise both return `404`.
- The subscribe route is a normal signed Chef request for a user or client
  principal in the organization. The signature is verified at connect time
  only, so reconnects must be freshly signed.
- Query parameter `node=<name>` restricts the stream to one node (exact match;
  `404` when absent, `403` when unreadable). Without it the stream is
  organization-wide and ACL-filtered per node.
- Each data event has SSE `id` (`<boot_id>-<seq>`), `event` equal to `kind`
  (`log`, `resource`, `run`), and one JSON `data` object carrying `org`,
  `node_name`, `run_id`, `ts`, `kind`, and kind-specific fields. Control events
  are `dropped` (`{"dropped":N}`) and `resync` (`{}`); idle connections receive
  `: keepalive` comment heartbeats.
- `Last-Event-ID: <boot_id>-<seq>` resumes from the per-process ring; an
  unsatisfiable id yields `resync` and continues live. A fresh connection
  without it starts live only. When the subscriber cap is reached the server
  answers `503` with `Retry-After`.
- `mwc` has no streaming request path: `ApiClient::request` buffers the whole
  response body with `response.bytes()`. There is no SSE decoder and no command
  for the converge stream.
- `mwc` output formats are `-F summary|text|json|yaml|pp`; `summary` is the
  default and normally prints a command-specific text summary, while the other
  formats render a single JSON/YAML/pp document.

## Goals

- `mwc node stream [NODE]` connects to the signed org-scoped SSE endpoint and
  prints events as they arrive.
- Without `NODE`, the stream is organization-wide and mixes hosts with each
  line clearly attributable to its node. With `NODE`, the server-side
  `?node=` filter is used.
- Default output is a compact human-readable line per event; `-F json` emits
  one JSON object per line (NDJSON) for scripts.
- Reconnects are automatic, freshly signed, and resume with `Last-Event-ID`
  from the last event seen in the process. `--last-event-id` sets the initial
  id.
- Server control events (`dropped`, `resync`) are reported to stderr; they do
  not corrupt machine-readable stdout. Heartbeat comments are ignored.
- Errors are actionable: a disabled server route (`404`) explains that
  converge streaming must be enabled server-side; `403`/`404` for a node filter
  and `503` subscriber exhaustion are distinguished.
- Works through the existing config, TLS, proxy, bastion tunnel, and signing
  path, against any conforming server.

## Non-goals

- Ingesting events (`POST /organizations/:org/converge-stream`) or the node
  cookbook recipe — a later slice.
- Triggering a converge on a node (that would be a different "push" command).
- Storing stream records, browsing history, or replaying from disk; only the
  server's `Last-Event-ID` ring is used.
- A full-screen TUI/dashboard, colorized output, or multi-node client-side
  filtering (the server accepts one `node=` exact match).
- Sending `-E/--environment` or search-query node selection to the stream;
  the org-wide stream is not environment-scoped.

## Constraints

- Signed request 1.3 only; query strings and extra headers such as
  `Last-Event-ID` are not part of the signed canonical path/headers (the
  existing `ApiClient::url_for` already signs `url.path()` without the query).
- `--color` remains accepted but output stays uncolored in v1, consistent with
  the rest of `mwc`.
- Human-readable output and machine-readable stdout rules: events go to
  stdout, warnings/progress/reconnect notices to stderr.
- Clippy's strict workspace lints (`unwrap_used`, pedantic, etc.) and
  `cargo fmt --all --check`; checked-in completions must be regenerated after
  the clap tree changes.
- No new crate dependency is required for SSE parsing; `reqwest`'s streaming
  feature and `tokio` are already in the workspace.

## Approaches considered

### A — Dedicated `mwc node stream` live tail (chosen)

Add a signed streaming GET to `microwave-client-api` and an incremental SSE
decoder plus reconnect loop in the CLI, exposed as `mwc node stream [NODE]`.
Human-readable by default, NDJSON with `-F json`, automatic reconnect with
`Last-Event-ID`, clear error mapping and stderr control messages.

Trade-off: touches the API crate and adds a new command module, but gives a
proper operator tool and a reusable streaming foundation.

### B — Minimal raw streaming flag

Add only a streaming GET and `mwc raw --stream` that prints raw `data:` lines.
Fastest, but no readable rendering, no node query convenience, no reconnect,
and poor error messages.

### C — Full-screen dashboard

A TUI that groups active runs and nodes, reconnecting underneath. Attractive
for many nodes but much larger scope, harder to test, and unnecessary for the
first display slice.

Approach A was picked, with the command named `mwc node stream`. B is rejected
as insufficient for the operator workflow; C is deferred.

## Design

### CLI surface

```text
mwc node stream [NODE]
    [--last-event-id ID]
    [--no-reconnect]
```

- `NODE`: optional single node name. When given, request
  `converge-stream?node=<url-encoded NODE>`; the server enforces existence and
  Read permission. Omitted means the org-wide stream.
- `--last-event-id ID`: initial `Last-Event-ID` header value (for example when
  resuming a previous process's last id). In-process reconnects overwrite it
  with the latest event id seen.
- `--no-reconnect`: stop instead of reconnecting when the stream ends or the
  connection drops. A clean server EOF exits `0`; a transport error exits `1`.
- Uses the existing global `-F/--format`, `-V`, `-c/-u/-k/-s`, profile,
  environment-independent config resolution, and bastion/proxy/TLS behavior.

### Output

`-F summary` (default) and `-F text` print one human-readable line per data
event to stdout:

```text
10:00:01 web-01 log      info  * service[nginx] action restart
10:00:01 web-01 resource service[nginx] restart updated (18ms)
10:00:05 web-01 run      failure RuntimeError: boom
10:00:06 web-02 run      started
10:00:09 web-02 run      success
```

- Timestamp: `HH:MM:SS` derived from the event's UTC RFC 3339 `ts` (shown as
  time only; full `ts` remains in JSON output).
- `log`: node, `log`, optional level, then `line`.
- `resource`: node, `resource`, `resource_type[resource_name]`, `action`,
  `status`, optional `(<duration_ms>ms)`, optional `error.class: error.message`.
- `run`: node, `run`, `status`, optional `error.class: error.message`.
- Unknown/future event kinds are printed forward-compatibly as node, event
  name, and the compact JSON data instead of being dropped or failing.

`-F json` prints one compact JSON object per **data** event as NDJSON:

```json
{"id":"0b6f...-42","event":"log","data":{"org":"acme","node_name":"web-01","run_id":"3d1f...","ts":"2026-12-16T10:00:01.120Z","kind":"log","level":"info","line":"..."}}
```

- `id` is omitted when an event has no id; `event` and `data` are kept as
  received.
- Each line is flushed as it is written.

`-F yaml` and `-F pp` are rejected with a clear usage-style error because a
live stream has no single document to render.

Control events never go to stdout in any format (including `-F json`): `dropped`
prints a stderr warning such as `WARNING: stream dropped 3 events`, and `resync`
prints a warning that the requested resume point was unavailable and the stream
continues live. Heartbeat comments (`: keepalive`) are ignored. Malformed event
JSON is warned about on stderr and skipped without killing the stream.

### Streaming request in `microwave-client-api`

Add a signed streaming GET method (for example `get_stream` /
`open_event_stream`) that:

- Builds the same URL, signature, Chef headers, `X-Ops-Server-API-Version`,
  user agent, content hash, and verbosity logging as `request`.
- Sends `Accept: text/event-stream` and permits extra unsigned headers
  (`Last-Event-ID`).
- Returns immediately after response headers instead of reading `.bytes()`, so
  the caller can read chunks incrementally.
- For non-2xx responses, reads the (small) error body and maps it to the
  existing `ApiError::from_response(status, &bytes)` so 403/404/503 messages
  match other commands. For `503`, expose the `Retry-After` header to the
  caller (or return a typed error carrying it).

The signing/header construction is shared with `request` rather than
duplicated. The streaming request works through configured proxies, TLS
verification/trusted certs, and the auto-started bastion tunnel because it goes
through the existing `ApiClient` / `Session::api()` path.

### SSE decoding

Add a small, pure incremental SSE decoder in the CLI crate (for example
`src/sse.rs`):

- Feed arbitrary byte chunks; buffer incomplete lines across chunks and detect
  complete events at a blank line. Tolerate CRLF and LF.
- Parse `id`, `event`, and `data` fields; join multiple `data:` lines with
  `\n`; ignore comment lines starting with `:` and unknown fields.
- Emit an event only when it has data; parse data as `serde_json::Value`.
- Bound the pending line/event buffer (for example 1 MiB) so a broken or
  hostile stream cannot grow memory without bound; exceeding it is a protocol
  error.
- Unit-tested with arbitrary chunk splits, multi-line data, comments,
  `resync`/`dropped`, unknown events, invalid JSON, and oversized input.

### Reconnect and error handling

- **Cursor:** every SSE event carrying an `id` updates the stored
  `Last-Event-ID`, including control events and malformed-JSON data events
  whose body was skipped; server ids are monotonic, so resuming after the last
  id actually received is always correct. `resync` also updates the cursor when
  it carries an id; when it has no id (no records have been assigned yet), the
  stored cursor — including any initial `--last-event-id` — is cleared so the
  next reconnect starts live instead of sending the unsatisfiable id again.
- **After a stream has been established**, a clean EOF or transport error
  reconnects automatically with a fresh signature, the same node filter, and
  `Last-Event-ID` set to the stored cursor (when one exists). Backoff starts at
  1 second and doubles up to 30 seconds, resetting after a connection receives
  an event; notices go to stderr.
- **`503`** honors `Retry-After` (seconds, falling back to the current backoff)
  and retries; the server's `Retry-After: 1` fits the normal cap. This applies
  to `503` on the initial connection too: it is an explicit transient signal
  from the server, so the command waits and retries instead of failing.
- **Before the first stream is established**, transport/TLS errors and non-503
  HTTP errors fail immediately with exit `1` (no retry loop), avoiding an
  endless retry on a wrong URL, bad certificate, or missing credentials.
- Fatal client errors never reconnect: `401`/`403` (auth/ACL) and `404` for a
  missing route or missing `?node=` node fail with the server error. A `404`
  without `?node=` adds a hint that converge streaming is likely disabled
  (`[converge_stream] enabled = true`). Other `4xx` responses are fatal too.
- `resync` from the server is not fatal: warn and continue live, with the
  cursor handling above.
- `--no-reconnect` disables every retry including initial `503`: initial
  failures exit `1`; once a stream was open, a clean server EOF exits `0` and a
  transport error exits `1`.

### Code layout (proposed)

- `crates/microwave-client-api/src/lib.rs` (plus tests): signed streaming GET
  and shared request-building helpers.
- `crates/microwave-client/src/sse.rs` (plus tests): incremental SSE decoder
  producing typed events.
- `crates/microwave-client/src/commands/node_stream.rs`: command args, stream
  connection/reconnect loop, formatting, and error messages.
- `crates/microwave-client/src/commands/node.rs`: add `NodeCommand::Stream`
  and dispatch.
- `crates/microwave-client/src/commands/mod.rs`: register the module.
- `completions/bash/mwc.bash` and `completions/zsh/_mwc`: regenerated with the
  documented `mwc completions` commands.
- `README.md`: command table row and a short `node stream` section covering
  usage, formats, reconnect, and server opt-in.

## Verification

- API tests: signed streaming GET sends the standard signing headers, signs
  the path without query/extra headers, sends `?node=`, forwards
  `Last-Event-ID`, checks errors (404/403/503) and streams a chunked
  `text/event-stream` without buffering.
- SSE unit tests: chunk-boundary splits, CRLF/LF, comments/heartbeats,
  multi-line data, control events, malformed JSON, unknown event kinds, size
  bound.
- CLI tests: human-readable output for log/resource/run, NDJSON with `-F json`,
  rejected `-F yaml`/`-F pp`, `?node=` encoding, disabled-route 404 hint,
  control messages on stderr vs clean stdout (including `-F json`), cursor
  updates from control/malformed events and clearing on an id-less `resync`,
  reconnect with `Last-Event-ID` (for example a first finite SSE response
  closing, then a second request asserted to carry the last id), initial
  failure without retry, initial `503` retry, and `--no-reconnect` exit.
- Completion drift test passes after regenerating bash/zsh completions.
- Full gate: `cargo fmt --all --check`, `cargo clippy --workspace
  --all-targets -- -D warnings`, `cargo test --workspace`.

## What is left to the builder

- Exact names and signatures of the new streaming method/wrapper in
  `microwave-client-api` and whether it returns `reqwest::Response` directly
  or a small wrapper; `Retry-After` parsing detail.
- Exact module/type names in the CLI (`sse.rs`, `NodeCommand::Stream`,
  `StreamArgs`, event structs) and whether rendering lives in
  `node_stream.rs` or a small helper module.
- Exact spacing/padding of the human-readable lines (columns need only be
  stable and readable; the field order above is the contract).
- Test server mechanics for finite SSE and reconnect assertions (local TCP
  test server vs wiremock streaming bodies).
- Whether to factor shared signing/header code inside `ApiClient` through a
  private helper without changing existing method signatures.
