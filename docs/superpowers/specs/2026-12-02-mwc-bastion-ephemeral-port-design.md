# mwc bastion — ephemeral local port and shared tunnels

- Date: 2026-12-02
- Status: approved in conversation
- Builds on: `2026-12-02-mwk-bastion-design.md`

## Intent

`mwc` used to bind a fixed local SOCKS port (default 4443). Anything else on
that port — a leftover `ssh -D`, a second tool, another `mwc` — made the start
fail with `bind [127.0.0.1]:4443: Address already in use`, even though the
tunnel could have used any free port. Operators also run several `mwc`
commands (and several terminals) at once; they should share one tunnel instead
of fighting over a port.

## Goals

- No fixed local port by default: the OS picks a free one.
- All `mwc` invocations find and reuse the same tunnel.
- An explicitly configured `bastion_local_port` is still honoured.
- If that configured port is taken by something else, fall back to an
  ephemeral port instead of failing.

## Non-goals

- Unix-socket forwarding or passing a listening fd to `ssh`. OpenSSH `-D`
  accepts only `[bind_address:]port`; it rejects port `0` and socket paths, and
  has no socket activation. A UDS front end would need a custom reqwest
  connector plus our own TLS policy.
- Native SSH or an in-process SOCKS server (still out of scope).
- Adopting foreign SOCKS proxies: `mwc bastion stop` only ever stops masters it
  started (identified by its ControlMaster socket and state file).
- A cross-process start lock. Two simultaneous first starts may briefly create
  two tunnels; the state file converges on one and the other expires with its
  `sleep`. No new dependency for `flock`.

## Design

### Port resolution

`Settings` gains `preferred_port: Option<u16>` (from
`knife[:bastion_local_port]` / `[bastion] local_port`). `None` means "let the
OS choose". The ControlMaster socket is keyed by host and user, not by port, so
one master serves every port decision.

- `start_master()` establishes the SSH connection with no forward
  (`ssh -f -n -M -S <socket> <host> sleep <timeout>`). Password and MFA prompts
  happen here, exactly once.
- The SOCKS listener is then added to that master with
  `ssh -O forward -D 127.0.0.1:<port>`. A busy port fails at this step, on the
  already authenticated connection.
- `ensure_tunnel(settings, timeout) -> State`:
  1. `active_port(settings)` — a live master plus a state file for the same
     host/user. Reuse it, no new ssh.
  2. Otherwise start the master if it is not running (a master without state
     is reused, only the forward is added).
  3. Try the configured port first, then up to three `free_port()` values,
     each with `-O forward`. The first success is recorded.
  4. If every forward fails, exit a master this call started and report the
     forward error.
- Because the fallback stays on one master, a taken port never triggers a
  second authentication prompt.
- Auto-start uses `ensure_tunnel`, so a second command reuses the running
  tunnel. `mwc bastion start` keeps its restart semantics: it stops the active
  tunnel first (waiting briefly for the listener to close), then calls
  `ensure_tunnel`.
- `status` and `stop` resolve the port through `active_port`, so they follow
  ephemeral tunnels. With no live tunnel they report the configured (or
  default) port, as before.

### State file

One file per target: `~/.chef/bastion-<tag>.json` (0600), where the tag is a
hash of `user@host`. Two configs pointing at different bastions therefore do
not overwrite each other's port. A legacy `~/.chef/bastion.json` is still read
(and removed) when its host/user match. Writes go to a per-process temp file
and are renamed into place, so concurrent writers cannot leave half a file
behind.

### Messages

- `bastion start` prints `Local port: <n>`, or `auto` when none is configured,
  and `OK: … port <n>` with the port actually used.
- If a configured port was taken, both `bastion start` (stdout) and auto-start
  (stderr) say which port is used instead.
- `Tunnel is not open on port <n>` still names the configured/default port when
  nothing runs.

## Testing

- Unit: `configured_port` parsing (numbers, strings, invalid), `with_port`
  socket derivation, `free_port` is bindable, `port_in_use` detects a bound
  port, state round-trip stays.
- Integration (fake `ssh`): explicit port still used; configured port taken →
  ephemeral fallback with the announced port and state; no configured port →
  ephemeral port; two API commands share one tunnel (one `-D` in the log).
