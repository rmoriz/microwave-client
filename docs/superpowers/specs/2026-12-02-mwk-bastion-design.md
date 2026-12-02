# mwc bastion support — design

- Date: 2026-12-02
- Status: approved in conversation (approach A, auto-routing, `/_status` health check)
- Reference: `eligible/knife-bastion` (MIT)

## Intent

Operators reach the Chef server only through a bastion host. `knife-bastion`
opens an SSH SOCKS proxy and routes Chef traffic through it. `mwc` gets the
same workflow, without Ruby:

```sh
mwc bastion start [--timeout SECONDS]
mwc node list           # routed through the tunnel automatically
mwc bastion status
mwc bastion stop
```

## Configuration

Read from `knife.rb` (the `knife[...]` sub-table), exactly like the plugin:

```ruby
knife[:bastion_host] = "bastion.example.net"
knife[:bastion_user] = ENV["CHEF_USER"] || ENV["USER"]
knife[:bastion_network] = "corp"          # optional, only a reminder
knife[:bastion_local_port] = 4443         # optional, default 4443
```

- Bastion settings may also live in `.microwave/client.toml` under
  `[bastion]` (`host`, `user`, `network`, `local_port`, `auto_start`,
  `timeout`); that file and the general TOML config are described in the main
  design.
- `require "knife-bastion/activate"` in `knife.rb` is accepted as a no-op
  (bastion is built in); other `require` calls remain errors.
- `bastion_host` required to enable anything; absent means no bastion.
- User fallback: `knife[:bastion_user]`, `CHEF_USER`, `USER`, `LOGNAME`.
- Port: integer or numeric string, 1..=65535, default 4443.
- Auto-routing: whenever `bastion_host` is configured, every Chef request
  (API, sandbox uploads and downloads) goes through
  `socks5h://127.0.0.1:<port>`.
- Auto-start: when an API command finds no live ControlMaster, it starts one
  before the first request (timeout from `knife[:bastion_timeout]`, default
  600, max 3600). `knife[:bastion_auto_start] = false` or
  `MWC_BASTION_AUTO_START=0` restores the explicit-start behaviour. Commands
  that do not use the API (`config`, `ssl`, `bastion status/stop`) never
  auto-start.
- An explicit `http_proxy`/`https_proxy` is ignored while bastion is enabled.

## Tunnel lifecycle

OpenSSH only; no native SSH implementation in v1.

- `start` runs
  `ssh -f -n -M -S <socket> -D 127.0.0.1:<port> -o ExitOnForwardFailure=yes <user>@<host> sleep <timeout>`.
  The tty is inherited so password/MFA prompts work. Timeout defaults to 600 s,
  clamped to 1..=3600.
- A dedicated ControlMaster socket (`/tmp/mwc-<uid>/bastion-<port>.sock`, in a
  0700 per-user directory) is used
  instead of the plugin's `lsof`/PID lookup: `ssh -O check` proves the master
  is alive, `ssh -O exit` stops it cleanly. `ControlPath=none` is deliberately
  not used.
- `start` first exits an existing master on that port, then starts a new one and
  waits for `-O check` to succeed.
- `status` requires a live master, a listening SOCKS port, and an unsigned
  `GET /_status` through the proxy (server root). The last step proves the
  end-to-end path.
- `stop` exits the master and removes the socket/state.
- `~/.chef/bastion.json` (0600) records host, user, port and expiry for status
  output. It is informational; the ControlMaster socket is the source of truth.

## Routing

`ApiClient` installs `reqwest::Proxy::all("socks5h://127.0.0.1:<port>")` when
`bastion_host` is set. `socks5h` resolves the Chef hostname at the bastion.
Transport failures while bastion is enabled add: “Is the bastion tunnel
running? Start it with `mwc bastion start`.” The SOCKS feature is enabled on
reqwest; no new runtime crate is added.

## Errors

- Missing host/user, invalid port: actionable message before any process starts.
- `ssh` missing or exits non-zero: report the status/diagnostic.
- Tunnel not up, SOCKS port closed, or `/_status` failing: exit 1 with the
  failing step named.

## Testing

- Unit: settings parsing (defaults, port strings, invalid values, user
  fallbacks), timeout clamping, exact SSH argument construction, state
  round-trip/permissions.
- Integration with a fake `ssh` (`MWC_SSH`): start/stop/check behaviour, state
  file, timeout clamp in the command, “not running” error.
- A small SOCKS5 test server forwards to wiremock, proving both status probing
  and automatic routing (a `node list` through the bastion reaches the mock).
- The existing live suite is unaffected; bastion is not enabled there.

## Non-goals

- Native SSH (russh) or SOCKS implementation in the binary.
- Windows support (out of scope for v1).
- Multiple simultaneous bastions per invocation.
- MFA token caching; ssh/agent handles credentials.
