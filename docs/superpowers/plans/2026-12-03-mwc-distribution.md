# Distribution Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add `mwc completions`, checked-in bash/zsh completions with a drift test, a rolling prerelease built from `main`, git-describe-stamped versions, and Dependabot.

**Architecture:** The completion generator lives in the binary crate next to the clap tree it describes, and is dispatched before config resolution. CI gains one workflow file and one Dependabot config; no product code outside `microwave-client` changes.

**Tech Stack:** Rust 2021, clap 4 + clap_complete 4, assert_cmd, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-03-mwc-distribution-design.md`

## Global Constraints

- No Ruby, no new runtime dependencies beyond `clap_complete`.
- `mwc completions` must not require configuration or credentials.
- Shell output goes to stdout, errors to stderr, exit 1 on failure.
- Workspace gate: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Workflows keep the existing target matrix and `permissions: contents: write`.

## Review Focus

- `completions` reaching `Config::resolve` and failing on a bare machine.
- Checked-in files silently diverging from the command tree.
- A rolling run publishing partial assets (three build jobs, one publish job).
- A tag release and a rolling run fighting over the same release tag.

---

### Task 1: `mwc completions`

**Files:**
- Modify: `Cargo.toml`, `crates/microwave-client/Cargo.toml`
- Modify: `crates/microwave-client/src/cli.rs`
- Add: `crates/microwave-client/src/commands/completions.rs`
- Modify: `crates/microwave-client/src/commands/mod.rs`
- Test: inline `#[cfg(test)]` in `completions.rs`, `crates/microwave-client/tests/cli.rs`

**Interfaces:**
- Produces: `pub fn run(args: &CompletionsArgs) -> Result<(), CliError>`; `CompletionsArgs { shell: Shell, output: Option<PathBuf> }`.

- [x] **Step 1: Write the failing test** — `mwc completions bash` exits 0 and prints `complete -F`; `mwc completions zsh --output DIR` writes `_mwc`; both run with an empty `HOME` and no config.
- [x] **Step 2: Implement** — add `clap_complete`, the args, `generate`/`generate_to`, and dispatch before `Config::resolve`.
- [x] **Step 3: Verify** — the CLI tests pass and `cargo clippy` is clean.

### Task 2: checked-in completions with a drift test

**Files:**
- Add: `completions/bash/mwc.bash`, `completions/zsh/_mwc`
- Add: `crates/microwave-client/tests/completions.rs`

- [x] **Step 1: Write the failing test** — compare `generate(Bash|Zsh)` output with `../../completions/...`, asserting equality with a "regenerate with `mwc completions`" message.
- [x] **Step 2: Generate the files** — `cargo run -p microwave-client -- completions bash --output completions/bash` (and zsh) until the test passes.
- [x] **Step 3: Verify** — the test passes and fails if a command is added without regenerating.

### Task 3: rolling release and version identity

**Files:**
- Add: `.github/workflows/rolling.yml`
- Modify: `.github/workflows/release.yml`
- Modify: `crates/microwave-client/src/cli.rs` (`version_line`)

- [x] **Step 1:** `version_line()` appends `option_env!("MWC_GIT_DESCRIBE")`; relax the `--version` test to a prefix assertion.
- [x] **Step 2:** `rolling.yml` builds the matrix on `push: main` + `workflow_dispatch`, uploads artifacts, and one publish job updates the `rolling` prerelease with a SHA/subject/run body; `concurrency` cancels superseded runs.
- [x] **Step 3:** both workflows stamp `MWC_GIT_DESCRIBE` and put `completions/` in the tarballs.
- [x] **Step 4:** verify the YAML parses (`ruby -ryaml -e` or `python3 -c "import yaml"`) and that `cargo build --release` with the variable set reports the describe string.

### Task 4: Dependabot

**Files:**
- Add: `.github/dependabot.yml`

- [x] **Step 1:** cargo + github-actions, weekly Monday, grouped, limit 5; validate with a YAML parse.

### Task 5: documentation and gate

**Files:**
- Modify: `README.md` (install/updates, command table, completions)
- Modify: `AGENTS.md` (release artifacts, completions, dependabot)

- [x] **Step 1:** document the rolling release, completion install, and the drift-test rule.
- [x] **Step 2:** run the full gate and commit.
