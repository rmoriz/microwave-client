# mwc

`mwc` is a Rust implementation of the `knife` command-line client for the Chef
Infra Server API. It is built for the microwave stack and works against any
conforming Chef Infra Server.

The tool is named `mwc` only; it installs no `knife` alias and never shadows an
existing Ruby knife.

## Workspace

| Crate | Contents |
|---|---|
| `microwave-client-auth` | RSA keys, X-Ops-Sign 1.3, fingerprints |
| `microwave-client-config` | Config model, credentials TOML, `knife.rb` subset, discovery |
| `microwave-client-api` | Signed HTTP client, URL encoding, API errors |
| `microwave-client-cookbook` | `metadata.json`, chefignore, manifest, upload/download |
| `microwave-client-bastion` | SSH ControlMaster tunnel, state, `/_status` probe |
| `microwave-client-bootstrap` | Cinc bootstrap script rendering and OpenSSH runner |
| `microwave-client-data-bag` | Chef encrypted data bag detection and v1/v2/v3 crypto |
| `microwave-client-admin` | users, groups, ACLs, user keys and organization membership rules |
| `microwave-client-ssh` | node SSH target selection, OpenSSH argv and runner |
| `microwave-client` | CLI, commands, models, editor, render, binary `mwc` |

## Status

v1 ("workstation minimum") covers configuration, signed requests, object CRUD,
search, cookbook upload/download, server certificate handling, and encrypted
data bags (v1/v2/v3 read, configured version write, default v3). Bootstrap over
SSH is implemented for Linux/Cinc, and server administration covers global
users, user keys, invitations, organization membership, groups, and ACLs. Local
mode, policyfiles, ChefFS tree commands, Supermarket, Vault, and full
organization CRUD are not implemented yet. See [Known gaps](#known-gaps).

- Design: `docs/superpowers/specs/2026-12-01-mwc-design.md`
- Plan: `docs/superpowers/plans/2026-12-01-mwc-v1.md`
- Bastion design: `docs/superpowers/specs/2026-12-02-mwc-bastion-design.md`
- Bootstrap design: `docs/superpowers/specs/2026-12-02-mwc-bootstrap-design.md`
- Bootstrap plan: `docs/superpowers/plans/2026-12-02-mwc-bootstrap.md`
- Admin design: `docs/superpowers/specs/2026-12-03-mwc-admin-design.md`
- Admin plan: `docs/superpowers/plans/2026-12-03-mwc-admin.md`

## Install

```sh
cargo install --path crates/microwave-client
# or
cargo build --release -p microwave-client   # target/release/mwc
```

Targets: Linux (x86_64, aarch64) and macOS (aarch64). Windows is out of scope
for v1. The TLS stack uses rustls with the ring provider, so the build needs a
C compiler/assembler (no cmake or aws-lc).

Tagged `v*` releases publish tarballs for those targets. Every push to `main`
also refreshes a `rolling` prerelease at a stable URL: the Linux tarballs are
rebuilt by the push, and the macOS tarball follows from a separate workflow
that can lag behind by one commit while an arm64 runner is unavailable. Each
tarball contains `mwc` and `completions/`.

### Shell completion

```sh
# bash (requires the bash-completion package)
mwc completions bash > ~/.local/share/bash-completion/completions/mwc

# zsh (a directory on $fpath, after compinit)
mwc completions zsh --output ~/.zfunc
```

`mwc completions <shell>` also accepts `fish`, `elvish` and `powershell`; it
writes the script to stdout unless `-o/--output DIR` is given. It never reads
the configuration, so it works before the first `mwc configure`. The checked-in
`completions/bash/mwc.bash` and `completions/zsh/_mwc` are produced by the same
command, and a test fails when they drift from the command tree.

## Quick start

```sh
mwc configure          # writes ~/.chef/credentials [default]
mwc node list
mwc node show web1
mwc cookbook upload mycookbook
mwc search node 'role:web'
```

`configure` writes a TOML profile, the same format knife 19 uses:

```toml
[default]
client_name     = 'alice'
client_key       = '/home/alice/.chef/alice.pem'
chef_server_url  = 'https://chef.example/organizations/acme'
```

Profiles live in `~/.chef/credentials`; `mwc config use NAME` writes
`~/.chef/context`. `CHEF_PROFILE`, `CHEF_CREDENTIALS_FILE`, and `KNIFE_HOME`
are honoured like knife.

## Configuration compatibility

`mwc` resolves configuration like knife 19:

1. command-line flags (`-c`, `--profile`, `-s`, `-u`, `-k`, `--config-option`)
2. `~/.chef/credentials` for the active profile
3. `config.rb`/`knife.rb` discovery: `$KNIFE_HOME`, the current directory, the
   nearest ancestor `.chef`, then `~/.chef`
4. `config_d_dir` files
5. `~/.microwave/client.toml`
6. every `.microwave/client.toml` from the working directory upwards, applied
   from the outermost directory inwards so the nearest file wins per key
7. defaults: login name, `<name>.pem`/`user.pem` key discovery

`knife.rb` is Ruby. `mwc` evaluates a strict subset and fails with `file:line`
on anything else:

- comments, local assignments, and `key value` calls
- string literals (`'…'`, `"…"`, `%q`, `%Q`, `%w`) with interpolation of local
  variables and `ENV[...]`
- arrays and hashes of literals
- `File.dirname(__FILE__)`, `File.join(...)`, `File.expand_path(...)`
- `STDOUT`/`STDERR` as `log_location`

Heredocs are rejected (the design's earlier sentence listing them was wrong).
`require "knife-bastion/activate"` is ignored because bastion support is built
in; every other `require` is rejected.
Plain assignments to unknown keys are stored (Chef::Config behaviour).
Conditionals, `require`, heredocs, blocks, and method chains are rejected.

A relative `client_key` in `knife.rb` (or a `config_d_dir` file) resolves
against the directory of the file that set it, as knife does — so
`.chef/knife.rb` plus `client_key 'admin.pem'` finds `.chef/admin.pem` from any
working directory. A `-k` path resolves against the working directory.

## mwc TOML configuration

Optional, in addition to `knife.rb`:

```toml
# ~/.microwave/client.toml or any <dir>/.microwave/client.toml up the tree
node_name        = "alice"
chef_server_url  = "https://chef.example/organizations/acme"
chef_server_root = "https://chef.example"  # optional; derived from chef_server_url
client_key       = "keys/alice.pem"      # relative to this file
cookbook_path    = ["cookbooks"]
editor           = "vim"
ssl_verify_mode  = "verify_peer"

[knife]
log_level = "warn"

[bastion]
host       = "bastion.example.net"
user       = "alice"
network    = "corp"
local_port = 4443          # optional; defaults to a free port
auto_start = true
timeout    = 600

[http]
no_proxy = "localhost,127.0.0.1"
```

Keys mirror the resolved configuration; `[knife]` is the same as `knife[...]`
in `knife.rb`, `[bastion]` maps to the `knife[:bastion_*]` keys, and `[http]`
flattens to the proxy keys (`http_proxy`, `https_proxy`, `no_proxy`). Relative
paths (`client_key`, `cookbook_path`, `trusted_certs_dir`, `config_d_dir`)
resolve against the directory that contains `.microwave/` (the project root, or
home for the home file). Precedence: CLI flags win,
then the project TOML, the home TOML, and finally `knife.rb` and the
credentials profile. A malformed file fails with its path.

## Commands (v1)

| Group | Commands |
|---|---|
| `configure` | interactive credentials profile |
| `config` | `show`, `get`, `list`, `use` plus the deprecated `use-profile`, `list-profiles`, `get-profile` |
| `completions` | emit a completion script: `bash`, `zsh`, `fish`, `elvish`, `powershell` (`-o/--output DIR`) |
| `node` | `list`, `show` (`-a/--attribute`, `-S`), `create`, `edit`, `from file`, `delete`, `run_list add/remove/set`, `environment set`, `stream [NODE]` |
| `role` | `list`, `show`, `create`, `edit`, `from file`, `delete`, `run_list add/remove/set/clear` |
| `environment` | `list`, `show`, `create`, `edit`, `from file`, `delete` |
| `client` | `list`, `show`, `create`, `edit`, `delete`, `key list/show/create/delete/edit` |
| `user` | `list`, `show`, `create`, `edit`, `delete`, `password`, `reregister`, `dissociate`, `key list/show/create/delete/edit`, `invite list/add/rescind` |
| `org user` | `add ORG USER [-a]`, `remove ORG USER [-f]` |
| `group` | `list`, `show`, `create`, `destroy`, `add TYPE NAME GROUP`, `remove TYPE NAME GROUP` |
| `acl` | `show OBJECT_TYPE OBJECT_NAME`, `add MEMBER_TYPE MEMBER_NAME OBJECT_TYPE OBJECT_NAME PERMS`, `remove …`, `bulk add/remove … REGEX PERMS` |
| `data bag` | `list`, `show`, `create`, `edit`, `from file`, `delete`; encrypted items with `--secret`/`--secret-file`/`--encrypt` |
| `cookbook` | `list`, `show`, `upload`, `download`, `delete` |
| `search` | `search INDEX QUERY` (`-b/--start`, `-R/--rows`, `-r/--run-list`) |
| `status` | node check-in status (`-r/--run-list`, `--sort-reverse`, `--hide-by-mins`) |
| `raw` | arbitrary signed API request |
| `tag` | `list`, `create`, `delete` |
| `ssl` | `check`, `fetch` |
| `bastion` | `start [--timeout SECONDS]`, `status`, `stop` |
| `bootstrap` | Cinc bootstrap over SSH (`-N`, `-x`, `-r`, `--secret-file`, …) |
| `ssh` | run a command on searched nodes (`QUERY COMMAND...`, `-a`, `-m`, `-C`, SSH options) |
| `recipe` | `list` |

Every `delete` subcommand also answers to `rm`, `remove` and `del`
(`mwc node rm web1`, `mwc data bag del secrets`, `mwc cookbook remove nginx`).

Global flags: `-c/--config`, `--config-option`, `-V`, `--[no-]color`,
`-E/--environment`, `-e/--editor`, `-d/--disable-editing`, `-u/--user`,
`-k/--key`, `-s/--server-url`, `-y/--yes`, `--defaults`, `--print-after`,
`-F/--format summary|text|json|yaml|pp`, `--profile`, `-v/--version`.

Some upstream short flags collide with globals and are long-only here:
`--description` (role create), `--prevent-keygen`, `--key-name`,
`--expiration-date` (key commands), `--include-dependencies` (cookbook upload),
and `--sort-reverse` (status; `-s` is `--server-url`). `cookbook download`
takes `-D/--download-directory` and `-N/--latest`; `-d` is always
`--disable-editing`.

## Bootstrap

`mwc bootstrap [USER@]HOST` creates a Cinc client and node through the API,
writes the client key and configuration on the target over OpenSSH, installs
Cinc only, and runs `cinc-client` once:

```sh
mwc bootstrap -N web1 -x rmoriz -G chef.moriz.net \
  -r 'role[base]' --secret-file ~/.chef/encrypted_data_bag_secret 100.103.0.10
```

- Only Cinc is installed (`cinc-client`, `/etc/cinc`, `-P cinc`); Chef Infra
  Client and license activation are not supported.
- The configured data bag secret is copied to
  `/etc/cinc/encrypted_data_bag_secret` with mode 0600 and referenced from
  `client.rb`. `--secret-file` overrides `knife[:secret_file]`.
- Key/agent SSH auth and passwordless sudo are required. Use `-i`, `-p`, `-A`,
  and `-J` as with OpenSSH; `TARGET` without `user@` is passed through so
  `~/.ssh/config` can resolve user, port, identity, and jump host.
- `-y` answers the node/client overwrite prompts and also allows replacing a
  different existing node identity in `/etc/cinc/client.rb`.
- Install settings come from `knife[:bootstrap_url]`,
  `knife[:bootstrap_version]`, `knife[:bootstrap_preinstall_command]`, and
  `knife[:bootstrap_install_command]` when the matching flags are absent.

## SSH

`mwc ssh QUERY COMMAND...` runs one command on every node matching a Chef
search query:

```sh
mwc ssh 'role:web' 'hostname; uptime'
mwc ssh -a wt0 -G chef.moriz.net 'role:web' 'sudo cinc-client'
```

- The default target is `cloud.public_hostname`, then `fqdn`. An explicit
  `-a`/`knife[:ssh_attribute]` is **strict**: a node without that attribute is
  skipped, never run on its fqdn instead.
- `-m/--manual-list` treats the query as a space-separated host list and
  bypasses the search.
- `-p` is passed only when `-p`/`knife[:ssh_port]` or a node's
  `cloud.public_ssh_port` provides a port; otherwise `~/.ssh/config` decides.
- SSH options: `-x`, `-i`, `-G` (jump host), `-A`, `-t` timeout,
  `--prefix-attribute`, `--[no-]host-key-verify`, `--[no-]pty` (no PTY by
  default) and `-C` concurrency. `--exit-on-error` is long-only because `-e`
  is `--editor`. Stdin is not forwarded to the remote hosts.
- Output is prefixed with the host; the exit status is the highest remote
  status. No nodes or no usable attribute exits 10.
- Key/agent auth only; there is no password or sudo-password handling. The
  interactive/screen/tmux modes are not supported.

## Node stream

`mwc node stream [NODE]` tails the organization's live converge stream over
Server-Sent Events:

```sh
mwc node stream                 # every node in the organization
mwc node stream web-01          # server-side ?node=web-01 filter
mwc node stream web-01 -F json  # NDJSON for scripts
```

- `chef_server_url` must include the organization path
  (`https://host/organizations/<org>`), like the rest of the API. A flat root
  URL fails before connecting with a configuration error instead of turning
  the resulting `404` into a misleading server-config hint.
- The server must opt in with `[converge_stream] enabled = true`; otherwise
  the route returns `404` and, when no `NODE` is given, `mwc` explains how to
  enable it (a `404` for an explicit `NODE` does not include that hint).
  Without `NODE` the API is org-wide and ACL-filtered per node; with `NODE` the
  command sends `converge-stream?node=<url-encoded NODE>` and the server
  enforces existence and read permission.
- Default `-F summary`/`-F text` prints a compact human-readable line per data
  event (UTC `HH:MM:SS`, node, `log`, `resource` or `run`, plus kind-specific
  fields). Unknown future event kinds print their name and compact JSON data.
- `-F json` prints one compact NDJSON object per data event with `id` (omitted
  when the event has no id), `event`, and `data`. `-F yaml` and `-F pp` are
  rejected because a live stream has no single document to render.
- Server control events never go to stdout in any format: `dropped` and
  `resync` print warnings on stderr (as do reconnect notices and malformed
  event JSON), leaving machine-readable stdout clean. Heartbeat comments are
  ignored.
- `--last-event-id ID` sets the initial `Last-Event-ID` resume cursor. After a
  stream is established, a clean EOF or transport error reconnects with a
  fresh signature and the latest event id seen; `resync` without an id clears
  the cursor so the next reconnect starts live. Reconnect backoff starts at
  1 second, doubles to 30 seconds, and resets once an event arrives. `503`
  honors `Retry-After` (falling back to the current backoff) and retries,
  including on the initial connection.
- Before the first connection is established, transport and TLS errors fail
  immediately with exit `1`; non-503 HTTP errors (including `401`/`403`, `404`
  and other `4xx` replies) are always fatal and never reconnect. `--no-reconnect`
  disables all retries including initial `503`: once open, a clean server EOF
  exits `0` and transport, read or protocol/stream errors also exit `1`.
- The stream is live-only with no history or on-disk replay; only the server's
  in-process `Last-Event-ID` ring is used. `-E/--environment` does not scope the
  stream.

## Users, groups and ACLs

`mwc` manages global users, user keys, organization membership, groups, and
object ACLs. These endpoints are not all under `/organizations/ORG`, so the
commands split between the server root and the configured organization:

- **Server root** (`/users`, `/users/NAME`, `/users/NAME/keys`):
  `user show|create|edit|delete|password|reregister` and `user key`.
- **Configured organization** (`/organizations/ORG`): `user list`,
  `user dissociate`, `user invite`, `group`, and `acl`.
- `org user add` posts a server-root association request and accepts it;
  `org user remove` removes the membership (and the admin-group entries) in
  the organization named on the command line.

The root URL is `chef_server_url` with the trailing `/organizations/ORG`
removed; any other path prefix is kept, so
`https://host/chef/organizations/acme` becomes `https://host/chef`. Set
`chef_server_root` (top-level or `knife[:chef_server_root]`) to override it:

```ruby
knife[:chef_server_root] = "https://chef.example"
```

API version headers are part of the signature, so versioned requests use
dedicated clients:

- `user create` posts to `/users` with API version 1 and retries with version 0
  when the server rejects the version, matching `Chef::UserV1`.
- `user reregister` is version 0 only and fails with an actionable message if
  the server rejects that version.
- `user edit` and `user password` use the configured `api_version`.

Private keys from `user create`, `user reregister`, `user key create`, and
`client key create` are written only to `--file` (mode 0600) or stdout when no
file is given. Passwords are accepted on the command line only for knife
parity and are visible in the process list; they are never echoed, and
`--print-after`/`-VVV` request bodies redact `password`, `private_key`, and
`chef_key`. `user password USER PASSWORD` sets a local password;
`user password USER --enable-external-auth` disables local recovery
authentication instead.

Destructive and bulk changes confirm unless `-y/--yes` is given: `user delete`,
`user dissociate`, `user invite rescind`, `org user remove`, `group destroy`,
`group remove`, `user key delete`, and `acl bulk add|remove`. `group destroy`
refuses the special groups `admins`, `billing-admins`, `clients`, and `users`;
the `users` group cannot be modified with `group add|remove`. `acl add` accepts
only a `client` or `group` (knife best practice), `acl remove` also accepts a
`user`, and bulk ACL changes refuse `containers` and `groups`.

```sh
mwc user create alice --email alice@example.com --password '…' --file alice.pem
mwc user key create alice --key-name laptop --file alice-laptop.pem
mwc org user add acme alice --admin
mwc group add user alice devs
mwc acl show nodes web1
mwc acl add group devs nodes web1 read,update
mwc acl bulk remove user alice nodes '^web' update
```

## Encrypted data bags

`mwc data bag` reads Chef encrypted items in format v1, v2 and v3 and writes
the configured version (default 3):

```sh
mwc data bag show secrets passwords --secret-file ~/.chef/encrypted_data_bag_secret
mwc data bag edit secrets passwords --secret-file ~/.chef/encrypted_data_bag_secret
mwc data bag create secrets passwords --secret-file ~/.chef/encrypted_data_bag_secret
mwc data bag from file secrets data_bags/secrets/passwords.json --encrypt
```

- `--secret` is a literal passphrase; `--secret-file` reads a file. Both
  together are an error. `--secret` is visible in the process list; prefer
  `--secret-file`.
- Config fallbacks are `knife[:secret]` / `knife[:secret_file]` (or top-level
  `secret` / `secret_file`). A config secret is used for decryption directly;
  encrypting with a config secret requires `--encrypt` (CLI secrets imply it).
- `data_bag_encrypt_version` is `1`, `2` or `3` (default `3`). `edit` always
  writes the configured version, so a v2 item becomes v3 unless you set `2`.
- `show` without a secret prints the raw encrypted item and warns on stderr.
- `edit` of an encrypted item requires the secret; it decrypts for the editor
  and re-encrypts the result.
- `from file` never downgrades: if the server item is encrypted and the file is
  plaintext, it encrypts before writing and fails without a secret. A fully
  encrypted file is uploaded unchanged; a mixed item is rejected. The target
  path uses the item's `id` field, falling back to the filename when it is
  absent.
- Format v0 (the legacy YAML envelope) is not detected and not written; migrate
  it once with Chef.

## Cookbooks require metadata.json

`mwc` never evaluates `metadata.rb`. A cookbook must ship `metadata.json`
(with `name` and `version`); `knife cookbook metadata` or the chef gem can
generate it once, and it belongs in the repository. Uploads honour
`.chefignore`/`chefignore`, use the sandbox API, verify dependencies, and can
freeze, force, and update an environment constraint. Top-level dot-directories
(`.git`, `.venv`, `.bundle`) and `.uploaded-cookbook-version.json` are skipped
like upstream. When a cookbook has no local ignore file, a `chefignore` in an
ancestor directory is used; patterns are matched against the full path and any
ancestor directory, `!` negates, and the last match wins. `metadata.json`
without a `name` falls back to the directory name.

## Bastion (SSH SOCKS tunnel)

For servers reachable only through a jump host, configure the bastion in
`knife.rb` (same keys as the `knife-bastion` plugin) or in
`.microwave/client.toml` under `[bastion]`:

```ruby
knife[:bastion_host] = "bastion.example.net"
knife[:bastion_user] = ENV["CHEF_USER"] || ENV["USER"]
knife[:bastion_local_port] = 4443   # optional, defaults to a free port
knife[:bastion_network] = "corp"    # optional, only a token reminder
```

`mwc bastion start` opens an OpenSSH ControlMaster
(`ssh -f -n -M -S /tmp/mwc-<uid>-<hash>/bastion-<target>.sock … sleep <timeout>`)
and adds the SOCKS listener to it with `ssh -O forward -D 127.0.0.1:<port>`;
the timeout defaults to 600 s, maximum 3600 s. Without `bastion_local_port` the
OS picks a free port; a configured port is used when it is free and skipped
(with a note) when something else already owns it — the fallback happens on the
same authenticated connection, so MFA is not repeated. The port actually in use
is recorded in `~/.chef/bastion-<target>.json`, so every `mwc` invocation —
including concurrent ones in other terminals — reuses that tunnel instead of
starting another. While `bastion_host` is configured, every request (API,
sandbox uploads/downs) is routed through `socks5h://127.0.0.1:<port>`
automatically.

API commands **auto-start** the tunnel when it is not running, so
`mwc node list` works without a separate `bastion start`. Auto-start uses
`knife[:bastion_timeout]` (default 600, maximum 3600). Disable it with
`knife[:bastion_auto_start] = false` or `MWC_BASTION_AUTO_START=0`; commands
then fail with a hint until `mwc bastion start` is run. `mwc bastion status` checks the control socket, the SOCKS
port and an unsigned `GET /_status` through the tunnel. `mwc bastion stop`
exits the master. The control socket lives in a private `/tmp/mwc-<uid>/`
directory (0700) because `$HOME/.chef` can exceed the Unix socket path limit.
The state file is `~/.chef/bastion-<target>.json` (0600), one per bastion
host/user; a tunnel from an older release is picked up through the legacy
`~/.chef/bastion.json`.

Existing `knife-bastion` configs work unchanged, including the
`require "knife-bastion/activate"` line. `MWC_SSH` overrides the `ssh` binary
(tests, non-standard installs). Explicit
`http_proxy`/`https_proxy` are ignored while bastion is enabled. No native SSH
implementation and no Windows support in v1.

## Signing

Requests use `X-Ops-Sign` protocol 1.3 only: SHA-256 with PKCS#1 v1.5
(DigestInfo), the standard variant. Knife's default is 1.1 for compatibility;
1.3 is supported by modern Chef Infra and Cinc servers. `mwc` accepts
`authentication_protocol_version` only as `"1.3"`.

## Behavior notes

- `from file` creates on a 404 and updates (PUT) when the object already exists.
- `status` sorts oldest check-in first; `--sort-reverse` puts the freshest first.
  `--hide-by-mins M` hides nodes that checked in during the last M minutes, as
  knife does.
- `search` and `status` page through results until `total` is reached; `-R` is
  the page size, not a hard cap.
- `-F pp` prints a Ruby-style `pp` representation (`{"key" => value}`, `nil`).
- `-V` logs method, URL and status to stderr; `-VV` adds signature metadata and
  `-VVV` a truncated request body.
- `--color/--no-color` are accepted, but v1 output is uncolored.
- `log_level`/`log_location` and `config list -i` are accepted for
  compatibility (the logger keys have no effect; `-i` shows raw profile data).
  `verify_api_cert` is applied: `ssl_verify_mode :verify_none` only disables
  verification when it is false.
- `cookbook download` refuses to guess when several versions exist and neither
  a version nor `--latest` was given (no interactive prompt yet).
- `config list` shows raw profile values instead of resolving each profile's
  `knife.rb`; `config show` reflects the active profile only.
- With `bastion_host` configured, `http_proxy`/`https_proxy` are ignored; the
  bastion SOCKS proxy is the only route.
- API commands auto-start a missing bastion tunnel (opt out with
  `knife[:bastion_auto_start] = false` or `MWC_BASTION_AUTO_START=0`).
- The bastion SOCKS port is ephemeral unless `bastion_local_port` is set;
  `~/.chef/bastion-<target>.json` records the port in use, so concurrent
  commands share one tunnel and a configured port that is already taken is
  skipped.

## Exit codes

- `0` success, `--help`, `--version`
- `1` runtime, API, and usage errors
- `30` `from file` with an unsupported extension

## Known gaps

- `metadata.rb`-only cookbooks are rejected (commit a `metadata.json`).
- `from file` accepts JSON only; `.rb` object files exit 30.
- Config files outside the documented Ruby subset fail hard.
- Signing is 1.3-only.
- No local mode/`serve`, ChefFS (`upload`, `download`, `diff`, `list`, `show`),
  policyfiles, Supermarket, or Vault.
- `mwc ssh` has no password/sudo-password handling, no PTY by default, and no
  interactive/screen/tmux modes.
- Encrypted data bags support v1/v2/v3; v0 (YAML) is not detected or written.
- `mwc node stream` is live-only: no stored history, disk replay, or client-side
  multi-node filtering beyond the server's single `?node=` filter.
- Bootstrap is Linux/Cinc only: no Windows/WinRM, no Chef Infra Client, no
  license activation, no password SSH, and no sudo password.
- No organization create/edit/delete/list/show; only `org user add/remove`.
- Key flags that collide with globals are long-only (see above).
- The docker-e2e workstation and seed still run Cinc Workstation; switching
  them to `mwc` is a follow-up milestone.

## Testing

```sh
cargo test
cargo clippy --workspace --all-targets -- -D warnings
```

Signing fixtures are generated once with `scripts/gen-signing-fixtures.rb`
(mixlib-authentication 3.0.10) and checked in; tests do not need Ruby.

The live suite is env-gated:

```sh
MW_KNIFE_IT_URL=http://127.0.0.1:8000/organizations/pivotal \
MW_KNIFE_IT_CLIENT=pivotal \
MW_KNIFE_IT_KEY=../microwave-server/data/pivotal.pem \
cargo test --test live -- --nocapture
```

Without those variables it prints a skip line and passes.

## License

AGPL-3.0-only. See `LICENSE`.
