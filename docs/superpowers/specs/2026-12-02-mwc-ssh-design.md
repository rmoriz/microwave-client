# mwc ssh

- Date: 2026-12-02
- Status: draft, awaiting approval
- Reference implementation: `../knife/lib/chef/knife/ssh.rb`
- Scope decision: default target `fqdn`, overridable with `-a`/`knife[:ssh_attribute]`

## Intent

`knife ssh` is the remaining everyday operator command that `mwc` does not
provide. Operators use it to search the Chef server for nodes and run one
command on all of them, for example:

```sh
mwc ssh 'name:web1' 'hostname; sudo cinc-client --version'
mwc ssh -a wt0 'role:web' 'sudo cinc-client'
```

The command must use the system OpenSSH binary, exactly like bastion and
bootstrap, so `~/.ssh/config`, ssh-agent, hardware keys, known_hosts and `-J`
keep working. It must not implement SSH itself.

## Goals

- Search the `node` index with the same query syntax as `mwc search`.
- Choose the SSH target from a node attribute:
  - `-a/--attribute` or `knife[:ssh_attribute]` when set: **strict**, no
    fallback; a node without that attribute is skipped. This avoids running a
    command on the node's public fqdn when the operator asked for a tunnel
    address such as `wt0`;
  - otherwise `cloud.public_hostname` when non-empty;
  - otherwise `fqdn`.
- Support `-m/--manual-list`: `QUERY` is a space-separated host list.
- Run `COMMAND` on every matching host with bounded concurrency.
- Prefix every output line with the host (or `--prefix-attribute`) like knife.
- Pass through SSH user, port, identity, agent forwarding, jump host, timeout,
  host-key policy and optional PTY.
- Exit with the highest remote exit status; `-e/--exit-on-error` stops after
  the first failure.
- Reuse the existing signed API client, search pagination and error model.

## Non-goals

- `interactive`, `screen`, `tmux`, `macterm`, `cssh` modes. They are rejected
  with a clear error.
- Password SSH authentication, `--ssh-password`, sudo password prompting.
  Key/agent auth and passwordless sudo are assumed, as with bootstrap.
- PTY by default. `--pty` opts in; the default is `-T`.
- `--tmux-split`, duplicated-FQDN policy flags, gateway identity files.
- Running commands through the Chef API or the bastion SOCKS proxy. Only the
  SSH jump host (`-J`) is relevant here.

## Approaches considered

1. **One system `ssh` process per host (chosen).** Reuses OpenSSH behaviour,
   supports the same flags as bootstrap, and is testable with a fake `MWC_SSH`.
   Concurrency is a small tokio supervisor around child processes.
2. **A Rust SSH library (`russh`/`ssh2`).** Rejected: it would reimplement
   ssh_config, agent, known_hosts, host-key prompts and jump hosts, and it
   would not match the operator's OpenSSH setup.
3. **One `ssh` process with multiple hosts.** Not possible with OpenSSH and
   would lose per-host output attribution and exit statuses.

## Design

### CLI

```
mwc ssh [OPTIONS] <QUERY> <COMMAND>...
```

`COMMAND` is the remaining positional arguments joined with spaces, so quoting
works as with knife:

```sh
mwc ssh 'role:web' 'hostname; uptime'
```

| Option | Meaning | Default / config |
|---|---|---|
| `-a, --attribute ATTR` | Node attribute for the SSH target (dot paths allowed) | `knife[:ssh_attribute]`; when set, strict (no fqdn fallback) |
| `--prefix-attribute ATTR` | Node attribute used as the output prefix | host |
| `-m, --manual-list` | `QUERY` is a space-separated host list | off |
| `-C, --concurrency NUM` | Maximum parallel SSH processes | 10 |
| `-x, --ssh-user USER` | SSH login user | `knife[:ssh_user]`, else ssh_config |
| `-i, --ssh-identity-file PATH` | Identity file | `knife[:ssh_identity_file]` |
| `-p, --ssh-port PORT` | SSH port | `knife[:ssh_port]`, else cloud port; otherwise omit `-p` and let ssh_config decide |
| `-G, --ssh-gateway GATEWAY` | OpenSSH jump host (`-J`) | `knife[:ssh_gateway]` |
| `-A, --forward-agent` | Forward the ssh-agent | `knife[:forward_agent]` |
| `--[no-]host-key-verify` | Verify host keys | on |
| `-t, --ssh-timeout SECONDS` | Connect timeout | `knife[:ssh_timeout]`, 120 |
| `--[no-]pty` | Request a PTY (`-t` vs `-T`) | no PTY |
| `--exit-on-error` | Stop after the first failed host (long-only: `-e` is the global `--editor`) | off |

The query and command are required. `interactive`, `screen`, `tmux`,
`macterm` and `cssh` are rejected with "not supported".

### Node search

For a search (not `--manual-list`):

1. Build a `filter_result` request for the fields needed:
   - `fqdn`;
   - `cloud`;
   - `target` when `-a`/config is set;
   - `prefix` when `--prefix-attribute` is set.
2. Call the existing `search::fetch_all` for the `node` index with the query.
3. For each row:
   - `target`: when `-a`/config is set, use only `item["target"]` (strict);
     otherwise `cloud.public_hostname` when non-empty, else `fqdn`;
   - skip rows without a usable target and count them;
   - `port`: CLI `-p`, else `cloud.public_ssh_port`; when neither is set,
     omit `-p` and let ssh_config choose (22 by OpenSSH default);
   - `prefix`: explicit prefix attribute (`item["prefix"]`), else target.
4. If no host has a target:
   - no search results: exit 10 with "No nodes returned from search";
   - results but no attribute: exit 10 naming the attribute and stating that
     no fallback was used.

Search pagination and query encoding reuse `commands::search`.

### Manual list

With `-m`, split `QUERY` on whitespace. Each entry is `[user@]host`. `-x`
applies to entries without a user; `-p` applies to all only when a port was
configured (CLI or `knife[:ssh_port]`). There is no search and no attribute
lookup. Prefix is the host.

### SSH invocation

For each target, run the system `ssh` (or `MWC_SSH` for tests):

```sh
ssh -T [-t] [-A] [-i key] [-p port] [-J gateway] \
  [-o ConnectTimeout=<seconds>] \
  [-o StrictHostKeyChecking=yes|no] \
  [-o UserKnownHostsFile=/dev/null] \
  [user@]host '<command>'
```

- Default is `-T` (no PTY); `--pty` switches to `-t`.
- `--no-host-key-verify` adds `StrictHostKeyChecking=no` and
  `UserKnownHostsFile=/dev/null`; the default is `yes`.
- `-G` maps to `-J`, matching bootstrap and OpenSSH.
- `-p` is passed only when `-p`/`knife[:ssh_port]` is configured, or a node
  supplies `cloud.public_ssh_port`; otherwise ssh_config decides.
- `-x` is applied only when the target has no `user@`.
- The command is passed as one argument; no shell interpolation on the
  workstation.
- No sudo rewrite or password handling. A command that starts with `sudo` runs
  as-is and relies on passwordless sudo.

### Output and exit status

- Each stdout/stderr line is prefixed with the host (or prefix) and a space,
  padded to the longest prefix in the run, like knife. Prefixes go to stdout
  for stdout and stderr for stderr.
- Output from concurrent hosts is line-interleaved but each line is complete;
  no captured-buffer reordering.
- Exit status is the maximum remote status across all hosts. A local spawn
  failure is reported as status 255 for that host.
- `--exit-on-error` (long-only, because `-e` is the global `--editor`) stops
  launching new hosts after the first non-zero result; already running hosts
  finish and are reported.
- No nodes / no usable target: exit 10.

### Configuration

Read the usual `knife[...]` keys as fallbacks:
`ssh_user`, `ssh_identity_file`, `ssh_port`, `ssh_gateway`,
`forward_agent`, `ssh_timeout`, `ssh_attribute`. `MWC_SSH` overrides the ssh
binary; `--host-key-verify` is a CLI-only boolean for this cut.

The API search uses the normal `Session::api()` and therefore the configured
bastion SOCKS tunnel for Chef traffic. The SSH connections go directly to the
target, or through `-G`; the API bastion is not reused as an SSH jump host.

## Testing

- Unit tests:
  - target selection precedence (explicit strict, cloud hostname, fqdn);
  - an explicit attribute missing on a node is skipped, never falls back;
  - nested attribute paths (`wt0`, `cloud.public_hostname`);
  - manual-list parsing with and without `user@`;
  - port and prefix selection, including omitting `-p` when unconfigured;
  - SSH argv construction (`-T`/`-t`, `-J`, `-p` only when configured, `-i`,
    `-A`, host-key flags, timeout);
  - no-host and no-attribute error messages/exit 10.
- CLI integration tests with wiremock and a fake `MWC_SSH`:
  - search returns two nodes; fake ssh records argv and emits host-specific
    stdout/stderr; assert prefixes and argv;
  - `-a wt0` uses the nested attribute;
  - `cloud.public_hostname` fallback and `cloud.public_ssh_port`;
  - `--manual-list` bypasses search;
  - `--exit-on-error` stops after the first non-zero host;
  - exit status is the maximum remote status;
  - no nodes exits 10;
  - command arguments are joined exactly once and are not shell-expanded on the
    workstation.
- Optional live test against a real Chef server and hosts, env-gated; not CI.

## What is left to the builder

- Exact output padding and whether stderr lines use the same prefix width.
- Whether a local spawn failure prints the ssh error to stderr or only the
  status line.
- Default concurrency (10) and whether `-C 0` means unlimited.
- Whether to add `--duplicated-fqdns` parity later.
- Where the per-host supervisor lives: a `microwave-client-ssh` crate or the
  CLI `commands/ssh.rs`. A crate is preferred if the argv/output logic grows.
