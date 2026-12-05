# AGENTS.md

Notes for AI coding agents working on `mwc`. Read this before changing code.

## What this project is

`mwc` is a Rust implementation of the `knife` command-line client for the Chef
Infra Server API. It targets the microwave stack and works against any
conforming Chef Infra / Cinc server. The installed binary is `mwc` only; it
never installs a `knife` alias and never shadows a Ruby knife.

The project is deliberately Cinc-first:

- Cinc clients are installed and run (`cinc-client`, `/etc/cinc`, `-P cinc`).
- Chef Infra Client, `chef-ice`, Chef license activation and the legacy
  validator flow are out of scope.
- No Ruby is evaluated at runtime and no Ruby tool is spawned. The only
  external process the tool may start is `ssh` (and the configured editor).

License: AGPL-3.0-only. Rust 1.94, edition 2021.

## Golden rules

1. **Stay Cinc-only.** Do not add Chef product names, license handling or
   validator bootstrap paths.
2. **No Ruby at runtime.** `metadata.rb`, ERB templates and arbitrary Ruby
   config are rejected with actionable errors. `knife.rb` is evaluated by a
   strict in-repo subset evaluator.
3. **Shell out only to `ssh` (and the user's editor).** The bastion tunnel,
   bootstrap and `mwc ssh` use OpenSSH so `~/.ssh/config`, agents, hardware
   keys, known_hosts and `-J` keep working. Do not add a second SSH
   implementation.
4. **Never leak secrets.** Client private keys, data bag secrets and plaintext
   data bag values must not appear in logs, argv (except the documented
   `--secret`), temp files or `Debug` output. Secret types have redacted
   `Debug` impls; keep it that way.
5. **Do not silently downgrade or double-encrypt encrypted data.** A `from
   file` over an encrypted server item must be encrypted or fail before the
   write. A value that already looks like a Chef envelope is never encrypted
   again.
6. **Leave the workspace green.** Run the full checks before claiming success.
7. **Do not push unless the user asks.** Commit locally with a useful message.

## Repository map

| Path | Contents |
|---|---|
| `crates/microwave-client` | CLI, subcommands, models, editor, output, binary `mwc` |
| `crates/microwave-client-config` | config model, `~/.chef/credentials`, `knife.rb` subset, discovery |
| `crates/microwave-client-auth` | RSA keys, X-Ops-Sign 1.3, fingerprints |
| `crates/microwave-client-api` | signed HTTP client, URL encoding, API errors |
| `crates/microwave-client-cookbook` | `metadata.json`, chefignore, manifest, upload/download |
| `crates/microwave-client-bastion` | OpenSSH ControlMaster tunnel, state, `/_status` probe |
| `crates/microwave-client-bootstrap` | Cinc bootstrap script rendering and OpenSSH runner |
| `crates/microwave-client-data-bag` | encrypted data bag detection and v1/v2/v3 crypto |
| `crates/microwave-client-admin` | users, groups, ACLs, user keys, organization membership rules |
| `crates/microwave-client-ssh` | node SSH target selection, OpenSSH argv and runner |
| `docs/superpowers/specs` | design documents |
| `docs/superpowers/plans` | implementation plans |
| `fixtures/` | signing keys, cookbook fixtures, encrypted data bag fixtures |
| `completions/` | checked-in bash/zsh completion scripts (regenerate, do not hand-edit) |
| `.github/workflows/` | `ci.yml`, tag `release.yml`, `rolling.yml` (Linux prerelease from `main`) and `rolling-macos.yml` |
| `.github/actions/build-mwc/` | composite build+package step shared by both release workflows |
| `.github/dependabot.yml` | weekly cargo (RustCrypto group, other majors grouped, rest minor/patch) and GitHub Actions updates |
| `scripts/` | one-time fixture generators (Ruby/Chef; not needed by CI) |

## Build, test and lint

```sh
cargo build --workspace
cargo test --workspace
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
```

`cargo test --workspace` is the gate; a single test binary passing is not
enough. CI runs these commands on Linux only. Release artifacts are built for
Linux x86_64/aarch64 and macOS aarch64: on `v*` tags, and as a `rolling`
prerelease. `rolling.yml` runs on every push to `main` and replaces the Linux
tarballs; `rolling-macos.yml` runs when it completes, retries the macOS build
once (GitHub cancels a job that waits about fifteen minutes for an arm64 macOS
runner) and replaces only that tarball, so a busy macOS pool never fails a
release run. Both stamp `MWC_GIT_DESCRIBE` into `mwc --version` and put
`completions/` in the tarball.

The checked-in completions are behavioral contracts like the fixtures: after
changing the clap tree, regenerate them with
`cargo run -p microwave-client -- completions bash --output completions/bash`
(and `zsh --output completions/zsh`). `completions::tests` fails otherwise.

Coverage is measured with `cargo-llvm-cov`:

```sh
cargo llvm-cov --workspace --summary-only
```

Current line coverage is roughly 78%. Do not regress it without a reason.
Tables are also useful per crate; the high-value crates are `auth`, `config`,
`api`, `cookbook`, `bastion`, `bootstrap`, `data-bag`, `admin` and `ssh`.

### Test layout

- Unit tests live next to the code in `src/**` (`#[cfg(test)]`).
- Integration tests live in each crate's `tests/` directory.
- CLI integration tests use `assert_cmd` plus `wiremock`; they assert on exit
  codes, stdout/stderr and the exact request bodies.
- SSH is testable without a network: set `MWC_SSH` to a fake script. The bastion
  and bootstrap suites use scripts that record argv and stdin.
- Integration tests carry a crate-level
  `#![expect(clippy::unwrap_used, reason = "...")]`: clippy's
  `allow-unwrap-in-tests` only covers `#[test]` bodies, not shared helpers, and
  a panic is the assertion in a test target.
- Editor flows use a fake `EDITOR` script that rewrites the temp file.
- Encrypted data bag fixtures and signing fixtures are committed, so CI does
  not need Ruby. Regenerate them only with `scripts/gen-*.rb` in a Chef checkout.
- The live suite is env-gated (`MW_KNIFE_IT_URL`, `MW_KNIFE_IT_CLIENT`,
  `MW_KNIFE_IT_KEY`); it skips and passes when unset.

The fixtures are behavioral contracts. If you change crypto, envelope rounds or
signing, add a fixture that a real Chef install produced and pin it.

## Architecture and conventions

### CLI

- `src/cli.rs` owns clap parsing and dispatch. Global flags live in
  `GlobalOpts`; the binary is `mwc`.
- Every command is a module under `src/commands/`. A command gets a `Session`
  (resolved `Config`, UI state, lazily created `ApiClient`) and returns
  `Result<(), CliError>`.
- `Session::api()` signs requests and can auto-start the bastion tunnel.
  `Session::api_with_credentials()` creates a second client with a different
  client name/key (used by bootstrap to create the node with its own key).
- `CliError` variants carry the user-facing message and the exit code. Use
  `CliError::Exit(code, msg)` only when a specific process status matters.

### Configuration

Resolution order is documented in `README.md`; do not reorder it casually:

1. CLI flags
2. `~/.chef/credentials` profile
3. `config.rb`/`knife.rb` discovery (`KNIFE_HOME`, cwd, ancestor `.chef`, home)
4. `config_d_dir`
5. `~/.microwave/client.toml`
6. every ancestor `.microwave/client.toml`, outermost first, nearest wins
7. defaults (login name, `<name>.pem`/`user.pem`)

`knife.rb` is a strict Ruby subset; unsupported constructs fail with
`file:line`, never guess. `knife[:key]` lands in `Config::knife`; unknown
top-level assignments land in `Config::extra`.

### API and output

- Signing is X-Ops-Sign 1.3 only. Do not add 1.0/1.1.
- Preserve query strings in URLs but do not include them in the signed path.
- Use the existing `emit`/`print_value`/`render` helpers so `-F
  summary|text|json|yaml|pp` stays consistent.
- Warnings and progress go to stderr; machine-readable output stays on stdout.
- Exit codes: `0` success, `1` runtime/API/usage, `30` unsupported `from file`
  extension.

## Feature notes

### Bootstrap (`mwc bootstrap`)

- Cinc only: install script `-P cinc`, `cinc-client`, `/etc/cinc`, no license.
- Client key flow: create a client with `create_key`, create the node **with
  that client's key** (ACL correctness), then stream a POSIX `sh -s` script.
- `-y` answers overwrite prompts and permits replacing a different identity in
  `/etc/cinc/client.rb`.
- The remote script must remain POSIX and must not write secrets to disk on the
  workstation.

### Encrypted data bags (`mwc data bag`)

- Read v1/v2/v3; write `data_bag_encrypt_version` (default 3).
- AES key = `SHA-256(secret)`; v2 HMAC key = **raw secret**, message = the
  **verbatim stored base64 string**. Base64 whitespace tolerance applies only
  when decoding ciphertext/IV/tag.
- `edit` always writes the configured version (v2 becomes v3 by default).
- `from file` never downgrades an encrypted server item; mixed items fail
  before the write; already encrypted files are uploaded unchanged.
- Format v0 (YAML) is not detected and not written.
- `--secret` is argv-visible; prefer `--secret-file`.

### SSH (`mwc ssh`)

- Search the `node` index, choose `cloud.public_hostname`/`fqdn` by default,
  or a strict `-a` attribute; a missing explicit attribute is skipped.
- One system `ssh` process per host, bounded by `-C`; stdout/stderr lines are
  prefixed with the host. The exit status is the highest remote status; no
  nodes or no target exits 10.
- Do not force `-p 22`: omit `-p` when no port is configured so ssh_config can
  decide. No PTY by default; `--pty` opts in.
- `--exit-on-error` is long-only because `-e` is the global `--editor`.

### Users, groups and ACLs (`mwc user`, `org user`, `group`, `acl`)

- Global users and user keys use `Session::root_api()` (`/users`,
  `/users/NAME/keys`). `user list`, `user dissociate`, invitations, groups and
  ACLs use the configured organization. `org user add|remove` names its own
  organization and uses `org_api(ORG)` for the group and membership calls.
- `Config::chef_server_root()` takes an explicit `chef_server_root` (top-level
  or `knife[...]`); otherwise it strips a trailing `/organizations/<org>` from
  `chef_server_url` and preserves any other path prefix.
- `user create` uses API v1 and retries v0 when the server rejects the version;
  `user reregister` is v0 only; `edit` and `password` use the configured
  version. The version header is signed, so each version needs its own client.
- Private keys go only to `--file` (0600) or stdout. Passwords are argv-visible
  for knife parity but never echoed; `--print-after` and the `-VVV` body log
  redact `password`, `private_key` and `chef_key`.
- Destructive and bulk actions confirm unless `-y`: `user delete`,
  `user dissociate`, `invite rescind`, `org user remove`, `group destroy`,
  `group remove`, `user key delete` and `acl bulk`.

### Bastion

- One ControlMaster per host/user/home, keyed in a short `/tmp` socket path.
- The SOCKS port is ephemeral unless `bastion_local_port` is configured; the
  state file records the actual port so concurrent commands share the tunnel.
- `MWC_SSH` overrides the ssh binary; `MWC_BASTION_AUTO_START=0` disables
  auto-start.

## Development workflow

1. **Design first for non-trivial work.** Put designs in
   `docs/superpowers/specs/` and plans in `docs/superpowers/plans/`. Read the
   existing design and plan before changing behavior.
2. **TDD.** Write the failing test, watch it fail for the right reason, then
   implement. Each task should end with a small, independently testable commit.
3. **Review the whole change.** For larger features, run the full workspace
   tests, fmt and clippy, and get a fresh-context review before merging.
4. **Commit messages** use `type(scope): summary` (`feat`, `fix`, `docs`,
   `test`, `refactor`, `style`, `ci`) and explain *why* in the body. Do not add
   AI co-author trailers.
5. **Push only when asked.** Release notes and user-visible behavior changes
   belong in the README and in the commit history.

## Known gaps / non-goals

- No local mode/`serve`, ChefFS tree commands, policyfiles, Supermarket or
  Vault.
- `mwc ssh` has no password/sudo-password handling, no PTY by default, and no
  interactive/screen/tmux modes.
- No organization create/edit/delete/list/show; only `org user add/remove`.
- No `metadata.rb` evaluation; cookbooks must ship `metadata.json`.
- `.rb` object files are rejected; `from file` accepts JSON/JS-JSON only.
- Windows is out of scope.
- Bootstrap is Linux/Cinc only: no WinRM, password SSH or sudo password.
- Encrypted data bags: no v0, no remote secret URLs, no key rotation.
- `--color` is accepted but output is uncolored in v1.
- Test CI is Linux-only; release still builds a macOS binary.

## Before you finish

- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] New behavior has a test that failed before the change
- [ ] Secrets cannot leak through `Debug`, logs or error messages
- [ ] Docs/README updated when user-facing behavior changed
- [ ] Commit created; not pushed unless requested
