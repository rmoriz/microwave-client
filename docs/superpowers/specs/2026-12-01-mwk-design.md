# mwc — a Rust `knife` client for the Chef Infra Server API

- Date: 2026-12-01
- Status: draft, awaiting approval
- Scope decision: option A ("workstation minimum") from the brainstorming session
- Reference implementation: `knife/` (upstream Ruby knife 19.0.153, Apache-2.0)
- Target server: `../microwave-server` (Chef Infra Server API reimplementation), but the client must work against any conforming server

## Intent

The microwave stack has a Rust Chef Infra Server and a Rust client is missing. Today the
docker-e2e workstation installs the whole Cinc Workstation package only to get `knife` (and
`berks`), and `docs/claims.toml` records the gap: there is no knife E2E harness. A self-contained
Rust `knife` closes the toolchain: one static binary, no Ruby, usable in the e2e workstation, in
operator workstations, and in CI.

The metadata.rb question is settled: **`metadata.json` is required.** The CLI never evaluates
Ruby. Cookbooks that ship only `metadata.rb` are rejected with an actionable error: commit a
`metadata.json` (generated once with upstream `knife cookbook metadata` or the chef gem). The
docker-e2e `e2e_*` cookbooks get one checked in as part of this work. This matches upstream
behaviour whenever `metadata.json` is present: `CookbookVersion#compile_metadata` (chef) is a
no-op then, and the file is uploaded as a root file.

## Goals

- A `mwc` binary that is a drop-in replacement for the v1 command set: same subcommands, same
  flags, same config discovery, same signed requests, same output formats, same exit codes. The
  tool is named `mwc` only: no second `knife` binary and no alias installation, so an existing
  Ruby knife is never shadowed.
- Works against `microwave-server` and against upstream Chef Infra Server / Cinc Server (verified
  against the microwave HTTP parity and pedant suites, later against a real server).
- Same workstation configuration model as knife 19: `~/.chef/credentials` TOML profiles,
  `~/.chef/context`, `CHEF_PROFILE`, `CHEF_CREDENTIALS_FILE`, `KNIFE_HOME`, `knife.rb`/`config.rb`
  discovery, default key discovery.
- Full cookbook upload/download pipeline with `chefignore`, manifest generation, sandbox checksum
  upload, dependency checks, freeze/force, environment constraint updates.
- Single binary for Linux (x86_64, aarch64) and macOS (aarch64; Intel build optional and untested).
  Windows is out of scope for v1 (revisit with a real runner). No Ruby, no C toolchain beyond what
  Rust already needs.

## Non-goals (v1)

- `knife bootstrap`, `knife ssh`, `knife serve`, `knife exec`, `knife tidy`, local mode (`-z`).
- Policyfiles (`node policy set`, policy groups, `cookbook artifact`), `knife deps`.
- ChefFS commands: `upload`, `download`, `diff`, `show`, `list`, `delete`, `rehash`.
- Supermarket (`knife supermarket *`), vault (`knife vault *`).
- Users, groups, organizations, ACLs, invitations, user keys, `configure --initial` (option B).
- Parsing `metadata.rb`; all Ruby evaluation in config files beyond the documented subset.
- Encrypted data bags (`--secret`, secret files), encrypted private keys, ssh-agent signing,
  Windows certificate store, FIPS mode, hashicorp-vault credential secrets.
- `knife status` parity for fields that need Ohai on the workstation (server-side node data only).

## Anti-goals

- Shelling out to Ruby, `knife`, `chef`, or `berks` at runtime.
- Linking `microwave-server` crates or otherwise coupling releases and CI. The CLI is independent
  so it can be installed against non-microwave servers.
- Silent best-effort: an unsupported config construct, a missing `metadata.json`, or unparseable
  JSON must produce a clear error, never a guess.
- Mutating the user's cookbook repository. Nothing is written outside `~/.chef`, the object being
  edited (after confirmation), the download directory, and the requested output file.
- Copying code from `microwave-crypto` is allowed under the shared AGPL-3.0-only license, but the
  CLI remains a separate crate tree. Signing is validated against independently generated fixtures
  regardless of provenance.

## Constraints

- Rust 1.94 minimum (matches the server workspace), edition 2021.
- Crate names carry the `microwave-` prefix (`microwave-client`; any crate split out later,
  `microwave-client-*`). The installed binary is `mwc`.
- `knife` CLI surface is the contract; help text may differ but flags must not. Behavioural
  baseline is the vendored 19.0.153 source; the docker-e2e workstation ships 19.3.4, so parity
  harness differences from that gap are triaged, not treated as bugs in mwc by default.
- Chef API quirks to respect: organization-scoped URLs (`/organizations/<org>`), URL-encoded
  object names, data bag item wrappers (`Chef::DataBagItem`), v0/v1 cookbook manifest segments vs
  v2 `all_files`, `X-Ops-Server-API-Version`, `X-Chef-Version`.
- Signed requests: **protocol 1.3 only** (SHA-256, standard PKCS#1 v1.5). Upstream defaults to
  `"1.1"` (SHA-1) and only picks 1.3 for FIPS/ssh-agent; mwc sends 1.3 because the target server
  verifies it and it is the modern, standard-signature variant. `authentication_protocol_version`
  is accepted only as `"1.3"`; any other value is a clear error.
- TLS: system roots by default, `trusted_certs_dir` adds PEM roots, `ssl_verify_mode :verify_none`
  disables verification. Proxy support via the standard environment (reqwest defaults), SOCKS
  later.
- Upstream knife 19.0.153 is vendored under `../knife/` and is the behavioural reference for each
  command; `../microwave-server/chef` is the reference for client-side semantics.
- License: AGPL-3.0-only, matching microwave-server. Upstream knife is Apache-2.0; the reference
  source is consulted for behaviour, not copied. Signing logic may be adapted from
  `microwave-crypto` (same license) to reduce protocol risk.

## Approaches considered

**Build approach**

1. **Standalone repository with its own config and signing (chosen).** `../mwc/mwc`, crate
   `microwave-client`, binary `mwc`, AGPL-3.0-only. The only duplicated logic is request signing
   (~250 lines) and the credential/config loader; both are small and get golden-vector tests.
   Independent releases, independent CI, usable against any server, no cross-repo path deps.
2. **Crate inside the microwave-server workspace** (`crates/microwave-client-cli`), reusing
   `microwave-crypto` and the workspace dependency set. Saves the duplication and keeps one
   version, but couples the client's release train, CI and license to the server, and the binary
   cannot be built without the server workspace.
3. **Ruby bridge/wrapper** around the upstream gem. Rejected: defeats the entire purpose.

**Scope** (already decided in conversation): A — workstation minimum. B adds server-admin and
ChefFS surfaces, C adds bootstrap/SSH and local mode. The module layout below leaves B additive.

## Acceptance for v1

v1 is done when all of this is true:

- The repo builds on Linux and macOS and `cargo test` is green, including the 1.3 signing
  fixtures, config discovery tests, cookbook manifest tests and the mock-server command tests.
- The env-gated live integration suite passes against a running `microwave-server`
  (`MW_KNIFE_IT_*`): create/read/update/delete a node, a role, an environment, a client, a data
  bag item and a tag; upload and download a fixture cookbook; run a search; `raw /_status`.
- `cargo clippy --workspace --all-targets` is clean and `cargo fmt --all --check` passes.
- README documents the command set, the config subset, the `metadata.json` requirement, the
  converter script, and every known gap.
- The parity comparison and the docker-e2e switch are explicitly **not** part of v1; they are the
  next milestone.

## Design

### Project layout

```
mwc/
  Cargo.toml                 # crate microwave-client, [[bin]] name = "mwc"
  rust-toolchain.toml        # 1.94
  src/main.rs                # tokio::main, panic hook, exit code mapping
  src/cli.rs                 # clap command tree, global options, dispatch
  src/config/
    discovery.rs             # config file / credentials / context resolution
    knife_rb.rs              # Ruby-subset config evaluator
    credentials.rs           # TOML profiles
    mod.rs                   # effective Config, overrides, defaults
  src/auth/
    key.rs                   # PEM PEM parse, public key, fingerprint
    sign.rs                  # canonical request (1.3), headers
  src/api/
    mod.rs                   # signed reqwest client, URL building, streaming
    error.rs                 # server error shape, status -> error
    api_version.rs           # X-Ops-Server-API-Version negotiation (v2 default)
  src/model/                 # typed views + raw JSON preservation
  src/render/                # summary/text/json/yaml/pp tables and output
  src/cookbook/
    metadata.rs              # metadata.json load/validate
    chefignore.rs            # .chefignore / chefignore patterns
    manifest.rs              # all_files records, checksums, specificity
    upload.rs                # sandbox, concurrent upload, PUT, dependency check
    download.rs              # manifest -> files on disk
  src/commands/              # one module per group, thin over api+model+render
  src/editor.rs              # $EDITOR flow, diff, retry
  tests/                     # mock-server command tests, live integration (gated)
  scripts/gen-signing-fixtures.rb   # dev-only fixture generator (mixlib-authentication)
  docs/superpowers/          # this spec, the implementation plan
```

Dependencies: `clap` 4 (derive), `tokio` (rt-multi-thread, macros), `reqwest` 0.13
(json, rustls, stream), `serde`/`serde_json`, `serde_yaml_ng` (YAML output and editing),
`toml`, `thiserror`/`anyhow`, `rsa` 0.9 + `sha1`/`sha2`/`base64`/`pkcs8`/`pem-rfc7468`, `md-5`,
`hex`, `tempfile`, `dirs`, `similar` (edit diffs), `comfy-table`, `inquire` (prompts), `indicatif`
or a small progress counter for uploads.

### Configuration

Resolution order, matching `ChefConfig::WorkstationConfigLoader` and `Mixin::Credentials`:

1. CLI overrides: `-c/--config`, `--profile`, `-s/--server-url`, `-u/--user`, `-k/--key`,
   `--config-option OPTION=VALUE` (repeatable).
2. Active profile name: `--profile` → `CHEF_PROFILE` → contents of `~/.chef/context` → `default`.
3. Credentials TOML: `--config-option credentials=…`? No — path from `Chef::Config[:credentials]`
   is not available before load; support `CHEF_CREDENTIALS_FILE` (must exist), else
   `~/.chef/credentials`. Unknown non-default profile is an error, missing `[default]` is ignored.
   Profile keys map to config keys; `client_name` maps to `node_name`; `client_key` and
   `validation_key` values are inlined PEM or paths relative to `~/.chef`; `knife` sub-table maps
   to `knife[...]`.
4. Config file discovery: explicit `-c` (must exist) → `$KNIFE_HOME/config.rb` then `knife.rb` →
   `$PWD/config.rb` then `knife.rb` → nearest ancestor `.chef/config.rb` then `knife.rb` →
   `~/.chef/config.rb` then `knife.rb`. The first existing file is applied over the credentials.
5. `config_d_dir` from the effective config: read every `*.rb` in it, sorted, through the same
   evaluator.
6. Defaults: `node_name` = OS login; if no key is configured, look for `<node_name>.pem` then
   `user.pem` next to the config file, then in `~/.chef`; same for validation keys.

**`knife.rb` subset evaluator.** The file is Ruby and is evaluated with `instance_eval` upstream.
We support a strict, documented subset and fail with file:line on anything else:

- comments and blank lines;
- local variable assignment (`current_dir = File.dirname(__FILE__)`, `home = ENV["HOME"]`);
- method-call assignments `key value` and `key = value`? (upstream is `key value`), for every
  config key we support: `node_name`, `client_key`, `chef_server_url`, `cookbook_path` (string,
  array, `File.join`, `File.dirname(__FILE__)`), `ssl_verify_mode` (`:verify_none`,
  `:verify_peer`), `verify_api_cert`, `trusted_certs_dir`, `log_level`, `log_location`,
  `editor`, `knife[:...]`, `encrypted_data_bag_secret`, `authentication_protocol_version`,
  `profile`, `config_d_dir`, `user`, `file_cache_path`, `http_proxy`/`https_proxy`/`no_proxy`;
- string literals in all common forms (`'…'`, `"…"`, `%q`, `%Q`, `%w`) with `#{…}`
  interpolation of local variables and `ENV[...]` (heredocs are rejected);
- arrays of literals and variables, `File.dirname(__FILE__)`, `File.join(...)`, `ENV[...]`,
  `File.expand_path(...)`.
- `STDOUT`/`STDERR` as `log_location`.

Anything else (conditionals, method definitions, `require`, arbitrary calls) is a hard error
naming the file and line. This is stricter than upstream, deliberately.

Plain assignments to keys the CLI does not know are **not** an error: like `Chef::Config`, the
loader keeps them in a generic string-keyed map so real operator configs (`chef_repo_path`,
`cache_options`, `cookbook_email`, `client_d_dir`, …) load and `config show`/`config get` can
print them. Only unsupported syntax fails. Typed accessors exist for the keys the CLI uses.

### HTTP and signing

One `api::Client` owns a `reqwest::Client`, effective config, the parsed RSA private key, and the
protocol version.

- URL: `chef_server_url` already contains `/organizations/<org>`; object paths are appended and
  every name segment is percent-encoded like upstream (`URI.encode_www_form_component` semantics,
  spaces become `%20`). Query strings for search use the API's `q`/`start`/`rows` parameters.
- Headers: `X-Chef-Version` (compatibility version, default matching knife 19.0.153; configurable),
  `X-Ops-Server-API-Version` (default `2`, overridable), `Accept: application/json`,
  `Content-Type: application/json` for bodies, `User-Agent: mwc/<version>` (`X-Chef-Version` still
  carries the knife compatibility version the server checks).
- Signing, protocol 1.3 only, verified against mixlib-authentication 3.0.10 and its fixtures:
  - Canonical path collapses duplicate slashes and strips a trailing slash (except `/`); the query
    string is not signed.
  - Canonical string, joined with `\n` and no trailing newline:
    `Method:<VERB>`, `Path:<canonical_path>`, `X-Ops-Content-Hash:<b64 sha256(body)>`,
    `X-Ops-Sign:version=1.3`, `X-Ops-Timestamp:<iso8601 UTC>`, `X-Ops-UserId:<client>`,
    `X-Ops-Server-API-Version:<n>`. The body hash is computed on the exact bytes sent and is
    present for empty bodies too (base64 SHA-256 of the empty string).
  - Signature: RSA PKCS#1 v1.5 with SHA-256 and DigestInfo (standard, `openssl dgst -verify`
    compatible), base64-encoded, split into 60-character lines for `X-Ops-Authorization-1..N`.
  - Headers: `X-Ops-Sign: algorithm=sha256;version=1.3;`, `X-Ops-Userid`, `X-Ops-Timestamp`,
    `X-Ops-Content-Hash`, `X-Ops-Authorization-1..N`. The signed `X-Ops-Server-API-Version` must
    equal the header value sent (default `2`).
  - The server looks up the public key by user id, rebuilds the canonical string, verifies the
    signature and content hash, and rejects timestamps outside a 15-minute window.
- Errors: non-2xx responses become `ApiError { status, code, message, response }`. The CLI prints
  `ERROR: <message>` to stderr and exits 1; 401/403 add a hint about `client_name`/`client_key`.
  Transport/TLS errors are reported with the URL.
- Retries: none by default (matching knife); sandbox commit is retried up to 5 times on HTTP 400,
  as upstream does.

### Models and rendering

Models are typed where the CLI needs behaviour (node run list, environment, role, client, cookbook
manifest, sandbox, search page) and always keep the original `serde_json::Value` so edits and
`--print-after` round-trip unknown fields untouched. This is required for compatibility with
servers that add fields.

Rendering matches `Chef::Knife::Core::TextFormatter` and the per-command presenters:

- `--format summary` (default), `text`, `json`, `yaml`, `pp`.
- Summary tables align columns and use knife's field sets (e.g. `node list` prints one name per
  line; `node show` prints Node Name/Environment/FQDN/IPv4/Platform/Run List/Tags; `cookbook list`
  prints cookbook + versions; `search` prints id and a per-index summary).
- `-F json` prints a JSON document; `-F yaml` a YAML document; `-F pp` Ruby-style `pp`.
- Colour only when stdout is a TTY and `--color` is on; `--no-color` wins.
- `--with-uri` adds the object URI where the upstream command supports it.

### Command set (v1)

Global options from `lib/chef/application/knife.rb`: `-c/--config`, `--config-option`, `-V`
(repeat), `--[no-]color`, `-E/--environment`, `-e/--editor`, `-d/--disable-editing`, `-h` at the
tail, `-u/--user`, `-k/--key`, `-s/--server-url`, `-y/--yes`, `--defaults`, `--print-after`,
`-F/--format`, `--profile`, `-v/--version`. `-z/--local-mode` is parsed and rejected with a clear
"not supported in this build" error.

| Group | Commands | Notes |
|---|---|---|
| `configure` | interactive write of `~/.chef/credentials` `[default]` | no `--initial`; server URL guess from hostname |
| `config` | `show`, `list`, `use`, `get`; deprecated aliases `use-profile`, `list-profiles`, `get-profile` with the upstream warning | `-a/--all`, `-r/--raw`, `-i/--ignore-knife-rb` |
| `node` | `list`, `show`, `edit`, `from file`, `delete`, `run_list add/remove/set`, `environment set` | `--with-uri`, `-r/--run-list`, `-E`, `-a/--attribute`, `-S/--field-separator` |
| `role` | `list`, `show`, `edit`, `from file`, `delete`, `create`, `run_list add/remove/set/clear` | environment-specific run lists deferred |
| `environment` | `list`, `show`, `edit`, `from file`, `delete`, `create` | `compare` deferred |
| `client` | `list`, `show`, `create`, `edit`, `delete`; `key list/show/create/delete/edit` | create writes the server-generated private key with `-f`; `--validator`, `-p/--public-key`, `--prevent-keygen` |
| `data bag` | `list`, `show`, `create`, `edit`, `from file`, `delete` | unencrypted only; items keep the `Chef::DataBagItem` wrapper on read, bare item on write |
| `cookbook` | `list`, `show`, `upload`, `download`, `delete` | see pipeline; `-a/--all`, `--with-uri`, `-o/--cookbook-path`, `--freeze`, `--force`, `-d/--include-dependencies`, `--[no-]check-dependencies`, `-E`, `--concurrency`, `--latest`, `--download-directory` |
| `search` | `search INDEX QUERY` | `-q/--query`, `-i/--id-only`, `-s/--start`, `-r/--rows`, `--filter_result`, `--run_list` |
| `status` | `status [QUERY]` | derives elapsed time from `ohai_time`; `--run-list`, `--sort-reverse`, `--hide-by-mins` |
| `raw` | `raw REQUEST_PATH` | `-m/--method`, `-p/--pretty`, `-i/--input` |
| `tag` | `list`, `create`, `delete` | node tags via node GET/edit/PUT |
| `ssl` | `check`, `fetch` | chain check and PEM fetch for `trusted_certs_dir` |
| `recipe` | `list` | `GET /cookbooks/_recipes` |
| `version` | `--version`, `version` | prints the knife compatibility version |

`from file` accepts `.json` and `.js` (JSON content). Any other extension, including `.rb`, exits
with status 30 and a message that JSON is required (see gaps).

### Cookbook pipeline

`upload`:

1. Resolve cookbook paths (`-o`, else `cookbook_path` from config, default `cookbooks`).
2. Load each cookbook: directory must contain `metadata.json`; parse and validate it (name,
   version, dependencies). Name defaults from the directory only when metadata has none, as
   upstream does; otherwise a mismatch is an error. `metadata.json` is the file that gets uploaded.
3. Enumerate files with `chefignore` (`.chefignore` preferred, else `chefignore`; last matching
   pattern wins, `!` negation, `**` and basename semantics as `Chef::Cookbook::Chefignore`), skip
   symlinked directories and detect broken links, build `all_files` records with
   `name`/`path`/`specificity`/`checksum` (MD5 hex). Root files use `root_files/<path>` as
   `name`; `files/`/`templates/` use segment specificity (`root_default`, `<segment>`), everything
   else `default`.
4. `POST /sandboxes` with the checksum set; upload only files whose `needs_upload` is true, with
   `Content-Type: application/x-binary` and base64 `Content-MD5`, concurrency default 10; commit
   with `PUT <sandbox uri> {"is_completed": true}` (retry 400 up to 5 times).
5. Dependency check: every dependency must exist on the server within the constraint or be part
   of the upload set; `--no-check-dependencies` skips. `-d/--include-dependencies` pulls
   dependencies from the local cookbook path into the upload set.
6. `PUT /cookbooks/<name>/<version>` with the v2 manifest (`all_files`, `metadata`, `version`,
   `cookbook_name`, `json_class`, `chef_type`, `frozen?`). `--force` uses the force URL;
   `--freeze` sets `frozen?`; a 409 reports the frozen version.
7. `-E/--environment`: update the environment's cookbook version constraint to the uploaded
   version, matching knife's behaviour and warning when the cookbook is frozen.

`download`: list versions, pick the requested one (or `--latest`, or prompt when interactive),
refuse an existing directory unless `--force`, then stream each `all_files` URL to
`<download_directory>/<name>-<version>/<path>`.

### Editor flow

`node edit`, `role edit`, `environment edit`, `client edit`, `data bag edit`, and the key edit
commands:

1. GET the object and render pretty JSON into a `.json` temp file, exactly as
   `Chef::Knife::Core::UI#edit_data` does (data bags too; no YAML, no comment header).
2. Open `--editor`/`$EDITOR`, error if unset. With `-d/--disable-editing`, `node edit` aborts
   ("nothing to edit") and the other edit commands continue with the unchanged data.
3. Parse the result as JSON; a parse error fails the command with the parser message (no retry
   loop, matching upstream).
4. Save only when the content changed (`Object unchanged, not saving` otherwise); data bag edit
   always PUTs. `--print-after` prints the server response.
5. No diff and no confirmation prompt; `-y/--yes` does not affect edit flows.

### Error handling and exit codes

- Exit codes match upstream: success and help/version `0`; runtime, API, and usage errors `1`
  (clap parse errors are intercepted and remapped from clap's default 2); a `from file` path with
  a wrong extension `30`.
- `ERROR: …` on stderr, `WARN` for degraded but successful operations (e.g. frozen environment
  constraint not updated), `INFO` for progress that upstream prints to stdout.
- `-V` adds request logging (method, URL, status, signing version); `-VV` also headers with
  signature redaction; `-VVV` bodies with truncation.

### Testing

- **Signing fixtures:** `scripts/gen-signing-fixtures.rb` runs mixlib-authentication 3.0.10 and
  emits JSON cases (key, method, path, body, timestamp, expected headers) for 1.3 and
  GET/POST/PUT/empty body. Checked in; Rust tests assert byte equality.
- **Config:** tempdir tests for every discovery step and precedence, the `knife.rb` subset
  (accept and reject cases with file:line), credentials profiles, `~/.chef/context`,
  `CHEF_PROFILE`, `CHEF_CREDENTIALS_FILE`, `--config-option`.
- **Cookbook:** metadata validation, chefignore edge cases, manifest specificity, sandbox
  payloads, dependency check, freeze/force, download paths. Fixture cookbook under
  `tests/fixtures/`.
- **Commands:** `wiremock` server asserting method/path/body/headers and returning Chef-shaped
  JSON, one test per command covering success, 404, 403, malformed JSON, and `--format`.
- **Live integration (gated):** `MW_KNIFE_IT_URL`, `MW_KNIFE_IT_CLIENT`, `MW_KNIFE_IT_KEY`; creates
  and deletes a node, a data bag item and a role, uploads and downloads a fixture cookbook, runs a
  search, and checks `raw /_status`. Skipped when unset.
- **Parity (later):** run upstream `knife` and `mwc` side by side in the docker-e2e
  workstation against the same server, compare `-F json` output for the v1 commands, and add the
  knife harness the claims file currently says is missing.

### Packaging and distribution

- `cargo build --release` produces one binary. Add a `justfile`/`Makefile` target and a GitHub
  release workflow for the three targets later; v1 ships a buildable repo and `cargo install
  --path .`.
- `docs/` holds this spec and the plan; README documents the metadata.json requirement, supported
  command set, config compatibility, and the gap list.

## Known gaps (documented in README)

- `metadata.rb`-only cookbooks are rejected; there is no converter in the binary. Generate a
  `metadata.json` with upstream `knife cookbook metadata` (Ruby) and commit it. The docker-e2e
  `e2e_*` cookbooks in `../microwave-server` get their `metadata.json` checked in.
- `from file` accepts `.json` and `.js` (JSON content) only. `.rb` object files (Ruby DSL roles,
  environments, nodes, data bags) are rejected with exit 30; converting to JSON is the documented
  workaround.
- The docker-e2e workstation and seed still run Cinc Workstation. Moving them to `mwc` is a
  follow-up milestone (needs option B for `org`/`user`/`group`, a ChefFS `list`, and a `berks`
  replacement in the seed), not part of v1.
- Config files outside the documented Ruby subset fail hard (upstream would evaluate them).
- Signing is 1.3-only; requests to servers that only support 1.0/1.1 cannot be signed.
- Encrypted data bags, encrypted keys, ssh-agent signing, FIPS, Windows cert store, vault
  credential secrets.
- Local mode/serve, bootstrap/SSH, ChefFS tree commands, policyfiles, supermarket, vault,
  users/groups/orgs/ACLs (option B/C surfaces).
- `knife status` cannot compute fields that require local Ohai; it uses node attributes only.
- `--color` is accepted but v1 prints uncolored; `log_level`/`log_location` are
  accepted and ignored; `config list` shows raw profile values; `cookbook
  download` does not prompt when several versions exist.
- `--sort-reverse` on `status` is long-only because `-s` is the global server URL.

## What is left to the builder

- Exact flag lists and summary field sets per command: copy from the corresponding file in
  `../knife/lib/chef/knife/` and cover with tests.
- Prompt wording for `configure` and the data bag save info lines.
- Progress display for sandbox uploads (line per file vs. counter).
- Crate choices where equivalents exist (`serde_yaml_ng`, progress crate), as long as the
  behaviour above holds.
- CI wiring and release targets, once the first command set is green.
