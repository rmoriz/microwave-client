# mwc bootstrap over SSH

- Date: 2026-12-02
- Status: draft, awaiting approval
- Scope decision: approach 1 from the brainstorming session — client key created
  through the API, configuration delivered over OpenSSH, Cinc only
- Reference implementation: `../knife` (upstream knife 19.0.153), especially
  `lib/chef/knife/bootstrap.rb`, `bootstrap/client_builder.rb`,
  `core/bootstrap_context.rb` and `bootstrap/templates/chef-full.erb`

## Intent

`mwc` can manage the Chef/Cinc Infra Server, but a fresh Linux host still needs
upstream `knife` (and therefore Ruby) to receive a client key, configuration
and a first run list. This closes that gap for the microwave stack: one command
installs Cinc, registers the node, writes the client configuration and runs
`cinc-client` — with the same workstation configuration `mwc` already reads.

Cinc only. The tool does not install Chef Infra Client, does not implement Chef
license activation, and never calls a Chef product by name. The default install
script is the Cinc omnitruck script, the binary is `cinc-client`, and the
configuration directory is `/etc/cinc`.

## Goals

- `mwc bootstrap [USER@]HOST` works over OpenSSH against a Linux host.
- The server side uses the secure registration flow: create a client (the
  server generates the key pair), create the node with that client's key, then
  ship the client key to the host. No validator secret is copied to the node.
- Install Cinc through an install script, default
  `https://omnitruck.cinc.sh/install.sh`, honoring `knife[:bootstrap_url]`,
  `knife[:bootstrap_version]`, `knife[:bootstrap_preinstall_command]` and
  `knife[:bootstrap_install_command]`.
- Write `client.pem`, `client.rb`, `first-boot.json` and the configured data bag
  secret; copy `trusted_certs_dir` certificates when configured.
- Run `cinc-client -j …` once and pass its output and exit status through.
- Honor the workstation configuration already supported by `mwc`
  (`knife.rb`, `~/.microwave/client.toml`, ancestor TOMLs, credentials) and the
  existing bastion proxy for API calls.
- Key/agent SSH authentication, passwordless sudo, and an optional SSH jump
  host (`-J`), matching the `chef.moriz.net` workflow in the Chef repo.

## Non-goals

- Windows, WinRM, MSI installs.
- Chef Infra Client, `chef-ice`, Chef license keys or license activation.
- The legacy validator flow (`validation.pem` on the node).
- Password SSH authentication, password-protected sudo (`--use-sudo-password`),
  `su` support. The user is expected to have an ssh-agent/key and passwordless
  sudo.
- Policyfiles (`--policy-name`, `--policy-group`), Chef Vault, encrypted data
  bags beyond copying the configured secret.
- Custom ERB bootstrap templates (`-t/--bootstrap-template`). Passing one is a
  clear error, not a silent fallback.
- `knife ssh` (the separate remote-exec command), ChefFS, local mode.
- Ohai hints (`--hint`), `client.d` mirroring, proxy options for the install
  script, `--bootstrap-wget-options`, `--bootstrap-curl-options`.
- Windows/macOS targets and non-POSIX shells.

## Anti-goals

- Shelling out to Ruby, `knife`, `chef`, `cinc` or `berks` on the workstation.
  Shelling out to `ssh` is the transport, exactly like the existing bastion
  code.
- Writing the client private key or the data bag secret to a workstation file,
  argv, log line or temporary path. They travel in memory over ssh stdin.
- Guessing: a missing node name, missing secret file, missing SSH user, or an
  unsupported template/flag fails with an actionable error before the first
  remote change.
- Touching the remote host when the API step failed; the remote script starts
  only after the client and node exist.

## Constraints

- Rust 1.94, edition 2021, AGPL-3.0-only, workspace conventions.
- Target host: Linux with `/bin/sh`, `sudo`, and either `curl` or `wget` for the
  install script; `base64` (coreutils or busybox) for file delivery. `bash` is
  not required: the remote script is strictly POSIX and runs as `sh -s`.
- Transport: the system `ssh` binary (override with `MWC_SSH` for tests),
  because OpenSSH already provides agent, known_hosts, `-J`, `-i` and `-p`.
  When `TARGET` has no `user@`, it is passed to ssh unchanged so `~/.ssh/config`
  can supply `User`, `Port`, `IdentityFile` and `ProxyJump`.
- Cinc paths: `/etc/cinc` for configuration, `cinc-client` for the first run.
  The existing `bootstrap_preinstall_command` may create `/etc/chef` and link
  `/etc/cinc` to it; the script must not depend on that link existing.
- No new runtime dependency if the workspace already has it; `base64` is only
  needed on the target, not in `mwc`.

## Approaches considered

1. **Client key + SSH (chosen).** Create the client and node through the API,
   render a shell script, stream it to `sudo -n sh -s`. No validator secret on
   the node, ACLs are set up because the node is created with the new client's
   key, and the existing API layer (including the bastion proxy) is reused.
2. **Validator flow.** Copy the validator PEM and `client.rb`; the node
   registers itself. Simpler in the workstation, but ships a long-lived
   organization-wide secret to every node, depends on `validation_key`
   discovery, and is the legacy path knife 19 warns about. Rejected.
3. **Config-only.** Write `client.rb`/`first-boot.json` to an already
   installed host. Useful, but not a bootstrap; covered later by
   `--bootstrap-install-command` without becoming the default. Rejected as the
   main design.

## Design

### CLI

```
mwc bootstrap [OPTIONS] <TARGET>
```

`TARGET` is `[USER@]HOST`, optionally prefixed with `ssh://`.

| Option | Meaning | Default / config |
|---|---|---|
| `-N, --node-name NAME` | Chef node and client name | required; error without it |
| `-x, --ssh-user USER` | SSH login user (alias `-U/--connection-user`) | `knife[:ssh_user]`, `knife[:connection_user]`, else leave it to `ssh`/`ssh_config` |
| `-p, --ssh-port PORT` | SSH port (alias `--connection-port`) | `knife[:ssh_port]`, 22 |
| `-i, --ssh-identity-file PATH` | Identity file | `knife[:ssh_identity_file]` |
| `-A, --ssh-forward-agent` | Forward the ssh-agent | `knife[:ssh_forward_agent]`, `knife[:forward_agent]` |
| `-G, --ssh-gateway GATEWAY` | OpenSSH jump host (`-J`) | `knife[:ssh_gateway]` |
| `--ssh-verify-host-key MODE` | `always`, `accept-new`, `never` | `knife[:ssh_verify_host_key]`, `always` |
| `--[no-]sudo` | Run the remote script through `sudo -n` | on; `knife[:use_sudo]` |
| `-r, --run-list LIST` | Comma/space separated run list | empty |
| `-j, --json-attributes JSON` | First-boot/node attributes | `{}` |
| `--json-attribute-file FILE` | Attributes from a JSON file | — |
| `--tags TAGS` | Comma/space separated node tags | empty |
| `--bootstrap-version VERSION` | Cinc version | `knife[:bootstrap_version]`, `latest` |
| `--bootstrap-url URL` | Cinc install script | `knife[:bootstrap_url]`, `https://omnitruck.cinc.sh/install.sh` |
| `--channel CHANNEL` | `stable`, `current`, `unstable` | `knife[:channel]`, `stable` |
| `--bootstrap-install-command CMD` | Replace the install step | `knife[:bootstrap_install_command]` |
| `--bootstrap-preinstall-command CMD` | Run before the install step | `knife[:bootstrap_preinstall_command]` |
| `--secret-file FILE` | Data bag secret to copy | `knife[:secret_file]` |
| `--node-ssl-verify-mode MODE` | `peer` or `none` for the node's `client.rb` | config `ssl_verify_mode` |
| `--[no-]node-verify-api-cert` | Node's `verify_api_cert` | config `verify_api_cert` |

`-E/--environment`, `-y/--yes`, `-V/--verbose`, `-F/--format` stay global.
`-t/--bootstrap-template`, `--policy-name`, `--policy-group` are rejected with
an explicit "not supported" message if passed.

### Resolution order

CLI flag → `knife[...]` from the resolved config → `ssh`/`ssh_config` → OpenSSH
default. The Chef API credentials and `chef_server_url` come from the normal
`Config`; `mwc` must not confuse the Chef API user with the SSH user, and it
must not invent an SSH user from `$USER` when the target and ssh_config already
answer that.

### Flow

1. Parse the target and SSH settings. Require `-N`. An SSH user is optional:
   `user@host` wins, else `knife[:ssh_user]`, else ssh_config.
2. Resolve the API client (`Session::api()`, which may start the bastion SOCKS
   tunnel). Fail before any remote contact if `chef_server_url` or the
   workstation key is missing.
3. Read and validate the first-boot attributes (`-j` or file), run list, tags,
   environment and data bag secret file.
4. Pre-check both `GET nodes/<name>` and `GET clients/<name>`, ask the
   overwrite questions, and only then delete the confirmed objects. `-y`
   answers yes; a "no" aborts with a non-zero exit and changes nothing.
5. `POST clients` with `{"name": "<name>", "create_key": true}`. The server
   returns `private_key`; keep it in memory and fail if it is absent.
6. Build a temporary API client from the node's name and that private key.
   `POST nodes` with `name`, `run_list`, optional `environment`, and
   `normal: { …attributes, "tags": [ … ] }`. Run list and tags are not copied
   into `normal` as foreign keys: upstream sets the run list explicitly and
   appends tags to the node's normal `tags` attribute. Creating the node with
   the node's own key gives it the ACLs it needs for the first run. If node
   creation fails, best-effort delete the just-created client and return the
   error.
7. Render the remote script and stream it to
   `ssh [-J …] [-p …] [-i …] [-A] [-o StrictHostKeyChecking=…] [user@]host
   'sudo -n sh -s'` (or `'sh -s'` with `--no-sudo`). Stdin is the script; there
   is no remote temp script. Stdout/stderr are inherited so the install and
   converge output is visible.
8. If ssh exits non-zero, exit with the remote status and a one-line message
   that points at the streamed output (nothing is captured). The client and node
   stay on the server for inspection.
9. On success, print `Bootstrapped <name>` (and the node name) and exit 0.

### Remote script

The script is strictly POSIX `sh`, run directly with `sh -s` on the target; no
bash-only syntax (`pipefail`, arrays, `[[ … ]]`). Every embedded file is written
by decoding a base64 blob, so no heredoc delimiter, quoting or binary content
can break the script.

1. `set -eu`, `umask 077`, a temporary directory with `mktemp -d` falling back
   to `/tmp/mwc-install.$$`, and a cleanup trap.
2. Identity guard, before preinstall or install: if `/etc/cinc/client.rb`
   exists and its `node_name` is not the requested name (or is absent), print
   which identity was found and exit 1. The guard is omitted when `-y` was
   passed, so `-y` deliberately overwrites a different identity, matching the
   server-side overwrite prompts.
3. Optional preinstall command, run before the install. A failure prints a
   warning and continues (the command may be a non-idempotent convenience like
   the existing `ln -s /etc/chef /etc/cinc`).
4. Install step:
   - `--bootstrap-install-command` replaces the download and always runs, even
     when `cinc-client` is already installed (it may be an upgrade or a
     version-pinning command).
   - Otherwise, if `command -v cinc-client` succeeds, skip the install.
   - Otherwise download the install script with `curl -fsSL` and fall back to
     `wget -qO-`, then run `sh install.sh -P cinc -c <channel> -v <version>`.
     `-P cinc` is always passed; no Chef product or license option exists.
5. `mkdir -p /etc/cinc`, mode 0755.
6. Write files (base64, explicit modes):
   - `/etc/cinc/client.pem` 0600
   - `/etc/cinc/client.rb` 0600
   - `/etc/cinc/first-boot.json` 0600
   - `/etc/cinc/encrypted_data_bag_secret` 0600 when a secret is configured
   - `/etc/cinc/trusted_certs/<basename>` 0644 for each `*.crt`/`*.pem`
7. Run `cinc-client -j /etc/cinc/first-boot.json [-E <environment>]`. The exit
   status is the script's exit status.

### `client.rb`

```ruby
chef_server_url "https://chef.example/organizations/acme"
node_name "web1"
ssl_verify_mode :verify_peer        # only when configured
verify_api_cert true                # only when configured
log_level :warn                     # from config, optional
log_location STDOUT
encrypted_data_bag_secret "/etc/cinc/encrypted_data_bag_secret"  # when present
trusted_certs_dir "/etc/cinc/trusted_certs"                      # when non-empty
```

No `validation_client_name`, no `validation.pem`, no `chef_license`. Cinc does
not need license acceptance.

### `first-boot.json`

```json
{"run_list": ["role[base]", "recipe[nginx]"], "tags": ["web"], "…": "attributes"}
```

`-j`/`--json-attribute-file` values are merged at the top level; `run_list` and
`tags` are set from their flags unless already present in the attributes
(flags win). The node object gets the attributes plus `tags` under `normal`,
and the run list as its own field, matching upstream knife. `run_list` never
appears inside `normal`.

### Data bag secret

Source: `--secret-file` → `knife[:secret_file]` → none. The file is read as
bytes, must be non-empty, and is copied to
`/etc/cinc/encrypted_data_bag_secret` with mode 0600; `client.rb` gets the
matching `encrypted_data_bag_secret` line. A configured but unreadable/missing
path is a hard error before SSH. The secret never appears in plaintext in logs,
argv or a workstation temp file; the base64 form exists only in the in-memory
script.

### Trusted certificates

When `config.trusted_certs_dir` is set, every `*.crt`/`*.pem` file is embedded
and written to `/etc/cinc/trusted_certs/`, and `client.rb` points
`trusted_certs_dir` there. Unreadable entries fail the bootstrap before SSH.

### SSH details

- Target: `user@host`; `-J <gateway>` when configured; `-p`, `-i`, `-A` map
  directly. The gateway identity is the same agent/key; `ssh_gateway_identity`
  is out of scope for this cut.
- Host-key policy maps `always` → `StrictHostKeyChecking=yes`, `accept-new` →
  `accept-new`, `never` → `no` plus `UserKnownHostsFile=/dev/null`.
- Key/agent authentication only. OpenSSH may still prompt for a key passphrase
  on the controlling terminal; there is no password handling in `mwc`.
- `sudo -n` makes a missing passwordless-sudo setup fail fast instead of
  hanging on a password prompt.

### Failure and exit behavior

- Configuration, validation, API and SSH-spawn errors: exit 1 with a message.
- Remote script failure: exit with the remote status (as knife does).
- Existing node/client declined: exit 1, nothing changed.
- Target already carries a different node identity and `-y` was not passed:
  the remote script exits 1 before changing the host, naming the identity that
  was found. The client and node created for this attempt stay on the server,
  like any other remote failure, and a rerun offers to overwrite them.
- Node created but remote bootstrap failed: client and node stay; the operator
  can inspect and rerun, which prompts to overwrite them again.

### Security

- Secrets only in memory and in the ssh stdin stream; no local temp file.
- Remote files 0600 for key/secret/client.rb/first-boot.json, 0644 for certs,
  `umask 077` during the writes.
- `mwc -V` must never print the script, the private key or the secret. Debug
  output may name paths and the commands, never contents.
- The install URL is user-configured; `mwc` assumes it is a Cinc-compatible
  install script and does not attempt to detect Chef packages.

## Testing

- Unit tests for script rendering:
  - Cinc commands only (`cinc-client`, `/etc/cinc`), never `chef-client` or
    `/etc/chef` (except inside a user-provided preinstall command).
  - install skip when `cinc-client` exists; a custom install command always
    runs and replaces the download; version/channel/URL are passed correctly.
  - run list, environment, tags, attributes, ssl mode, trusted certs; the node
    body keeps `run_list` separate and puts tags under `normal.tags`.
  - data bag secret is present, 0600, and referenced from `client.rb`; missing
    secret file fails before rendering.
  - base64 payloads decode to the exact input bytes (including a binary
    secret).
  - the identity guard is present without `-y` and absent with `-y`; it
    accepts the same node name in an existing `client.rb` and rejects a
    different or missing one.
- Integration tests with wiremock and a fake `ssh` (`MWC_SSH`), following the
  existing bastion tests:
  - 404 for node/client, then `POST /clients` (create_key) and `POST /nodes`;
    assert the node request is signed as the new client (`X-Ops-Userid`).
  - Existing node/client are deleted after confirmation; `-y` skips the prompt.
  - Fake ssh records argv and stdin: `[user@]host`, `-J`, `-p`, `-i`, `-A`,
    `sudo -n sh -s`, and the script contains the expected files.
  - A target without `user@` is passed through so ssh_config can resolve it;
    `--no-sudo` uses `sh -s`; remote exit status is propagated; missing `-N`,
    missing secret and missing `chef_server_url` fail before ssh.
  - No secret or private key ever appears in stdout/stderr.
- Optional live test, env-gated (`MWC_IT_BOOTSTRAP_HOST` etc.), not part of CI.

## What is left to the builder

- Exact clap flag spellings and aliases, and whether `-U`/`--connection-user`
  is an alias or the primary name; keep `-x`/`-i`/`-p` working.
- Exact wording of prompts, progress lines and the final summary, following
  the existing UI style.
- Whether to add `--hint` and `client.d` mirroring now or in a follow-up.
- The precise shell helper functions and base64 invocation (`base64 -d` vs
  `openssl base64 -d`); `base64 -d` is assumed.
- Where the SSH command builder lives: a new `microwave-client-bootstrap`
  crate or a module in the CLI crate. A crate is preferred, mirroring
  `microwave-client-bastion`.
