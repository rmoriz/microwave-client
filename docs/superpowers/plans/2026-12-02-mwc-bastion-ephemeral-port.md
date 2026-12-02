# Bastion Ephemeral Port Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let `mwc` use an OS-assigned SOCKS port, share one tunnel between concurrent invocations, and fall back to an ephemeral port when the configured port is taken.

**Architecture:** The bastion crate owns port selection: `active_port()` finds a live master from the state file (validated by host/user) or on the preferred control socket, and `ensure_tunnel()` reuses it or starts a new master on the preferred or a free port. The CLI resolves the proxy port through that function. The state file records the effective port so every invocation agrees.

**Tech Stack:** Rust 2021, tokio, OpenSSH ControlMaster, assert_cmd + wiremock integration tests.

**Spec:** `docs/superpowers/specs/2026-12-02-mwc-bastion-ephemeral-port-design.md`

## Global Constraints

- Default port when `bastion_local_port` is unset: none — the OS picks.
- Explicit `bastion_local_port` must still be honoured when free.
- No new dependency (no `libc`/`fs2`/lock crates).
- `mwc bastion stop` only stops masters mwc started.
- State file stays `~/.chef/bastion.json`, mode 0600.
- Windows remains out of scope (`cfg(unix)` paths unchanged).

## Review Focus

- A configured port bound by a foreign process: `mwc` must not fail with the ssh bind error and must announce the port it uses instead.
- Two commands started at the same time: later commands must reuse the tunnel named by the state file, not start a new one on every invocation.
- `bastion status`/`stop` with an ephemeral tunnel: they must use the recorded port, not 4443.
- Auth/MFA/host-key failures: must not be retried on another port (that would prompt repeatedly).
- A state file for another host/user: must not be reused (the port would point at the wrong bastion).

---

### Task 1: Port selection and tunnel reuse in the bastion crate

**Files:**
- Modify: `crates/microwave-client-bastion/src/lib.rs`
- Test: same file, `mod tests`

**Interfaces:**
- Consumes: `Settings`, `master_running`, `run_ssh`, `start_args`, `exit_args`, `write_state`, `read_state`, `remove_state`, `state_path`.
- Produces:
  - `Settings { pub preferred_port: Option<u16>, … }` (replaces `local_port: u16`)
  - `Settings::with_port(&self, port: u16) -> Result<Settings, BastionError>`
  - `Settings::preferred_or_default(&self) -> u16`
  - `configured_port(config: &Config) -> Result<Option<u16>, BastionError>`
  - `free_port() -> Result<u16, BastionError>`
  - `port_in_use(port: u16) -> bool`
  - `active_port(settings: &Settings) -> Option<u16>`
  - `async ensure_tunnel(settings: &Settings, timeout: u64) -> Result<State, BastionError>`
  - `State` unchanged.

- [ ] **Step 1: Write failing unit tests** in `mod tests`: `configured_port` returns `None` by default and parses numbers/strings/rejects invalid; `with_port` derives `/tmp/mwc-<uid>/bastion-<port>.sock`; `free_port()` returns a port that `TcpListener::bind` accepts; `port_in_use()` is true for a held listener and false after it drops.

- [ ] **Step 2: Run `cargo test -p microwave-client-bastion`** — expected: compile errors for the missing names.

- [ ] **Step 3: Implement** `preferred_port`, `with_port`, `preferred_or_default`, `configured_port`, `free_port`, `port_in_use`, `active_port`, and `ensure_tunnel` per the spec. Extract `now()` from `write_state`. Make `write_state` atomic (temp file + rename). Replace `start_tunnel` with `ensure_tunnel` (the restart stays in the command layer). Remove `local_port()`.

- [ ] **Step 4: Run `cargo test -p microwave-client-bastion`** — expected: PASS.

- [ ] **Step 5: Commit** `feat(bastion): pick and record an ephemeral local port`

### Task 2: CLI wiring and integration tests

**Files:**
- Modify: `crates/microwave-client/src/commands/mod.rs` (`build_api`)
- Modify: `crates/microwave-client/src/commands/bastion.rs` (`start`, `status`, `stop`, `print_info`)
- Test: `crates/microwave-client/tests/bastion.rs`

**Interfaces:**
- Consumes: `Settings::from_config`, `active_port`, `ensure_tunnel`, `with_port`, `preferred_or_default`, `exit_args`, `remove_state`.
- Produces: CLI behaviour only.

- [ ] **Step 1: Extend the fake ssh** in `tests/bastion.rs` to exit 255 when the `-D` port equals `$MWC_TEST_BUSY_PORT`, and add `setup_without_port()`.
- [ ] **Step 2: Write failing integration tests:** (a) configured port taken → start exits 0, prints the fallback port, state and `-D` agree; (b) no configured port → start uses the ephemeral port from stdout/state/`-D`; (c) two `node list` runs → exactly one `-D` in the ssh log.
- [ ] **Step 3: Run `cargo test -p microwave-client --test bastion`** — expected: FAIL.
- [ ] **Step 4: Implement the wiring.** `build_api` resolves `active_port`/`ensure_tunnel` and builds the proxy URL from the resulting port; prints the start line only when nothing is live, and the fallback note (stderr) when the preferred port was taken. `bastion start` stops the active tunnel first, prints `Local port: <n>` or `auto`, announces a fallback, then `OK: … port <n>`. `status`/`stop` use `active_port` and report `NotRunning(preferred_or_default())` when nothing runs.
- [ ] **Step 5: Run `cargo test -p microwave-client --test bastion`** — expected: PASS. Then `cargo test` (workspace).
- [ ] **Step 6: Commit** `feat(bastion): share one tunnel and use it from every command`

### Task 3: Documentation

**Files:**
- Modify: `README.md` (Bastion section, behavior notes)
- Existing: design and plan docs

- [ ] **Step 1: Update the README** to say the port is optional and ephemeral by default, the state file records the effective port, the configured port is preferred and falls back when taken, and concurrent invocations share the tunnel.
- [ ] **Step 2: Run `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings`** — expected: clean.
- [ ] **Step 3: Commit** `docs: describe the ephemeral bastion port`
