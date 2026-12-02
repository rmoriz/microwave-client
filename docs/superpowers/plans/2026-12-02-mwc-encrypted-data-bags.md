# Encrypted Data Bags Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add Chef-compatible encrypted data bags to `mwc`: read v1/v2/v3, write the configured version (default v3), and add `--secret`/`--secret-file`/`--encrypt` to `show`, `create`, `edit` and `from file`, including a hard no-downgrade rule for `from file`.

**Architecture:** A new `microwave-client-data-bag` crate owns secret loading, envelope detection, v1/v2/v3 crypto and item-level encrypt/decrypt. The CLI resolves secret/version options, uses the crate, and keeps the existing API/editor flows. `from file` checks the existing server item before every write; an encrypted server item is never replaced by plaintext.

**Tech Stack:** Rust 1.94, RustCrypto (`aes`, `cbc`, `aes-gcm`, `hmac`, `sha2`), `base64`, `serde_json`, `rand`, clap, wiremock, assert_cmd.

**Spec:** `docs/superpowers/specs/2026-12-02-mwc-encrypted-data-bags-design.md`

## Global Constraints

- Read Chef formats v1 (`aes-256-cbc`), v2 (`aes-256-cbc` + HMAC) and v3 (`aes-256-gcm`); write the configured version, default 3.
- AES key = `SHA-256(secret_bytes)`. v2 HMAC key = **raw secret bytes**; HMAC message = the **verbatim stored base64 `encrypted_data` string** (including line breaks). Base64 whitespace tolerance applies only to decoding ciphertext/IV/tag.
- v0 is not detected and not written; a v0 string is treated as plaintext.
- Never double-encrypt: `encrypt_item` rejects an already-encrypted value; a mixed item (some envelopes, some plaintext) is an error before any API write.
- `from file` never replaces a server-side encrypted item with plaintext. If the existing item is encrypted and the file is plaintext, encrypt with the configured version even without `--encrypt`; if no secret is available, fail before the write.
- Secret material stays in memory; no logs, no argv for the file variant, no debug output. `--secret` is documented as argv-visible.
- `create BAG` without an item ignores encryption options and never reads a secret.
- `data_bag_encrypt_version` is 1, 2 or 3 (number or string), default 3; invalid values fail before the API write.

## Review Focus

- A v2 fixture with line-wrapped base64 must decrypt: the HMAC uses the raw secret and the stored string, while the ciphertext decode ignores whitespace. Test in Task 1.
- An existing encrypted server item plus a plaintext `from file` must be written encrypted, never plaintext. Test in Task 7.
- A plaintext `from file` with no secret over an encrypted server item must fail before PUT and leave the server item untouched. Test in Task 7.
- A fully encrypted file item must be uploaded/updated without re-encryption; a mixed item must fail before the API write. Test in Task 2/7.
- `create BAG` on an existing bag must still create the item; `create BAG --encrypt` without an item must not read a missing secret. Test in Task 5.

---

### Task 1: Crypto crate, secret loading, detection and v1/v2/v3 decryption

**Files:**
- Create: `crates/microwave-client-data-bag/Cargo.toml`
- Create: `crates/microwave-client-data-bag/src/lib.rs`
- Create: `crates/microwave-client-data-bag/src/error.rs`
- Create: `crates/microwave-client-data-bag/src/secret.rs`
- Create: `crates/microwave-client-data-bag/src/envelope.rs`
- Create: `crates/microwave-client-data-bag/src/crypto.rs`
- Create: `crates/microwave-client-data-bag/tests/decrypt.rs`
- Create: `scripts/gen-encrypted-data-bag-fixtures.rb`
- Create: `fixtures/encrypted-data-bags/*` (generated)
- Modify: `Cargo.toml` (workspace members and dependencies)

**Interfaces:**
- Consumes: nothing.
- Produces:
  - `microwave_client_data_bag::{DataBagError, Secret, EncryptVersion, ItemState, item_state, looks_encrypted, decrypt_item, decrypt_value}`
  - `Secret::from_literal(&str) -> Result<Secret, DataBagError>`
  - `Secret::from_file(&Path) -> Result<Secret, DataBagError>`
  - `item_state(&serde_json::Map<String, Value>) -> ItemState` with `ItemState::{Plain, Encrypted, Mixed}`
  - `decrypt_item(&Map<String, Value>, &Secret) -> Result<Map<String, Value>, DataBagError>`
  - `decrypt_value(&Value, &Secret) -> Result<Value, DataBagError>`
  - `EncryptVersion::{V1, V2, V3}` with `TryFrom<u64>`

- [ ] **Step 1: Write the fixture generator**

`scripts/gen-encrypted-data-bag-fixtures.rb`:

```ruby
#!/usr/bin/env ruby
require "base64"
require "json"
require "openssl"
require "chef/encrypted_data_bag_item"

root = File.expand_path("../fixtures/encrypted-data-bags", __dir__)
Dir.mkdir(root) unless Dir.exist?(root)

short = "supersekret_from_file"
long = "\x00 \t" + ("0123456789abcdef" * 8) + " \n\x00"
File.binwrite(File.join(root, "secret-short.txt"), short)
File.binwrite(File.join(root, "secret-long.txt"), long)

plain = {
  "id" => "sample",
  "string" => "hello world",
  "number" => 42,
  "boolean" => true,
  "nothing" => nil,
  "array" => [1, "two", false],
  "nested" => {"a" => 1, "b" => ["c"]},
}

def load_secret(path)
  Chef::EncryptedDataBagItem.load_secret(path)
end

short_secret = load_secret(File.join(root, "secret-short.txt"))
long_secret = load_secret(File.join(root, "secret-long.txt"))

[1, 2, 3].each do |version|
  Chef::Config[:data_bag_encrypt_version] = version
  item = Chef::EncryptedDataBagItem.encrypt_data_bag_item(plain, short_secret)
  File.write(File.join(root, "v#{version}.json"), JSON.pretty_generate(item) + "\n")
end

Chef::Config[:data_bag_encrypt_version] = 3
long_item = Chef::EncryptedDataBagItem.encrypt_data_bag_item(plain, long_secret)
File.write(File.join(root, "v3-long-secret.json"), JSON.pretty_generate(long_item) + "\n")

v2 = JSON.parse(File.read(File.join(root, "v2.json")))
v2["string"]["hmac"] = Base64.strict_encode64("bad hmac")
File.write(File.join(root, "tampered-v2.json"), JSON.pretty_generate(v2) + "\n")

v3 = JSON.parse(File.read(File.join(root, "v3.json")))
v3["string"]["auth_tag"] = Base64.strict_encode64("\x00" * 16)
File.write(File.join(root, "tampered-v3.json"), JSON.pretty_generate(v3) + "\n")

# Version 0: a YAML envelope in a bare string. Chef does not auto-detect it.
cipher = OpenSSL::Cipher.new("aes-256-cbc")
cipher.encrypt
cipher.pkcs5_keyivgen(short_secret)
yaml = {"foo" => "bar"}.to_yaml
encrypted = cipher.update(yaml) + cipher.final
File.write(
  File.join(root, "v0.json"),
  JSON.pretty_generate({"id" => "legacy", "value" => Base64.encode64(encrypted)}) + "\n",
)
```

Run it inside the Chef checkout so the gem is on the load path:

```bash
cd /Users/rmoriz/Sync/Projekte/chef
bundle exec ruby /Users/rmoriz/Sync/Projekte/mwc/mwk/scripts/gen-encrypted-data-bag-fixtures.rb
```

Expected: `fixtures/encrypted-data-bags/{v1,v2,v3,v3-long-secret,tampered-v2,tampered-v3,v0}.json` and both secret files exist.

- [ ] **Step 2: Write the failing decryption test**

`crates/microwave-client-data-bag/tests/decrypt.rs`:

```rust
use std::path::PathBuf;

use microwave_client_data_bag::{decrypt_item, item_state, ItemState, Secret};
use serde_json::{json, Value};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/encrypted-data-bags")
        .join(name)
}

fn load(name: &str) -> (serde_json::Map<String, Value>, Secret) {
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(fixture(name)).unwrap()).unwrap();
    let secret = Secret::from_file(&fixture("secret-short.txt")).unwrap();
    (raw.as_object().unwrap().clone(), secret)
}

#[test]
fn decrypts_v1_v2_and_v3_fixtures() {
    for name in ["v1.json", "v2.json", "v3.json"] {
        let (raw, secret) = load(name);
        assert_eq!(item_state(&raw), ItemState::Encrypted, "{name}");
        let plain = decrypt_item(&raw, &secret).unwrap();
        assert_eq!(plain["id"], json!("sample"), "{name}");
        assert_eq!(plain["string"], json!("hello world"), "{name}");
        assert_eq!(plain["number"], json!(42), "{name}");
        assert_eq!(plain["boolean"], json!(true), "{name}");
        assert_eq!(plain["nothing"], Value::Null, "{name}");
        assert_eq!(plain["array"], json!([1, "two", false]), "{name}");
        assert_eq!(plain["nested"], json!({"a": 1, "b": ["c"]}), "{name}");
    }
}

#[test]
fn decrypts_a_long_binary_secret() {
    let raw: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture("v3-long-secret.json")).unwrap(),
    )
    .unwrap();
    let secret = Secret::from_file(&fixture("secret-long.txt")).unwrap();
    let plain = decrypt_item(raw.as_object().unwrap(), &secret).unwrap();
    assert_eq!(plain["string"], json!("hello world"));
}

#[test]
fn detects_a_v0_string_as_plaintext() {
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(fixture("v0.json")).unwrap()).unwrap();
    assert_eq!(item_state(raw.as_object().unwrap()), ItemState::Plain);
}

#[test]
fn a_tampered_v2_hmac_and_v3_tag_fail() {
    for name in ["tampered-v2.json", "tampered-v3.json"] {
        let (raw, secret) = load(name);
        let error = decrypt_item(&raw, &secret).unwrap_err().to_string();
        assert!(error.contains("decrypt"), "{name}: {error}");
    }
}
```

- [ ] **Step 3: Run the test to verify it fails**

Run: `cargo test -p microwave-client-data-bag --test decrypt`

Expected: compile failure because the crate does not exist.

- [ ] **Step 4: Create the crate and implement**

`crates/microwave-client-data-bag/Cargo.toml`:

```toml
[package]
name = "microwave-client-data-bag"
version.workspace = true
edition.workspace = true
rust-version.workspace = true
license.workspace = true
description = "Chef-compatible encrypted data bag support for mwc"

[dependencies]
aes.workspace = true
aes-gcm.workspace = true
base64.workspace = true
cbc.workspace = true
hmac.workspace = true
rand.workspace = true
serde_json.workspace = true
sha2.workspace = true
thiserror.workspace = true

[dev-dependencies]
tempfile.workspace = true
```

Add to the root workspace:

```toml
aes = "0.8"
aes-gcm = "0.10"
cbc = "0.1"
hmac = "0.12"
rand = "0.8"
```

and `"crates/microwave-client-data-bag"` to the members.

`src/error.rs`:

```rust
#[derive(Debug, thiserror::Error)]
pub enum DataBagError {
    #[error("could not read secret {path}: {source}")]
    SecretIo { path: std::path::PathBuf, source: std::io::Error },
    #[error("the data bag secret is empty")]
    EmptySecret,
    #[error("invalid encrypted data bag value: {0}")]
    InvalidEnvelope(String),
    #[error("encrypted data bag format version {0} is not supported")]
    UnsupportedVersion(u64),
    #[error("could not decrypt the data bag value: {0}")]
    Decrypt(String),
    #[error("could not encrypt the data bag value: {0}")]
    Encrypt(String),
    #[error("the data bag item is already encrypted; decrypt it first")]
    AlreadyEncrypted,
    #[error("the data bag item mixes encrypted and plaintext values")]
    MixedItem,
    #[error("the data bag item is not encrypted")]
    NotEncrypted,
}
```

`src/secret.rs`:

```rust
pub struct Secret(Vec<u8>);

impl Secret {
    pub fn from_literal(value: &str) -> Result<Self, DataBagError> {
        if value.is_empty() { return Err(DataBagError::EmptySecret); }
        Ok(Self(value.as_bytes().to_vec()))
    }
    pub fn from_file(path: &Path) -> Result<Self, DataBagError> {
        let bytes = std::fs::read(path).map_err(|source| DataBagError::SecretIo { path: path.to_path_buf(), source })?;
        let stripped = strip_ruby(&bytes);
        if stripped.is_empty() { return Err(DataBagError::EmptySecret); }
        Ok(Self(stripped.to_vec()))
    }
    pub(crate) fn bytes(&self) -> &[u8] { &self.0 }
}
```

`strip_ruby` removes leading/trailing bytes in `{0x00, b' ', b'\t', b'\n', 0x0b, 0x0c, b'\r'}`. Implement a manual `Debug` that prints `<redacted>`.

`src/envelope.rs`: exact key-set detection for v1/v2/v3, `ItemState`, `looks_encrypted`, `item_state`.

`src/crypto.rs`: `EncryptVersion`, `TryFrom<u64>`, decrypt v1/v2/v3:
- v1/v2 CBC decrypt with `cbc::Decryptor<aes::Aes256>`, `Pkcs7`.
- v2 verify HMAC over the stored `encrypted_data` string with the raw secret before decrypting.
- v3 GCM decrypt with `aes_gcm`.
- Parse `{"json_wrapper": value}` with `serde_json`.
- Base64 decode with `base64::engine::general_purpose::STANDARD` after removing ASCII whitespace.

`src/lib.rs` exports the public names in the Interfaces block.

- [ ] **Step 5: Run the test to verify it passes**

Run: `cargo test -p microwave-client-data-bag --test decrypt`

Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add Cargo.toml Cargo.lock crates/microwave-client-data-bag fixtures/encrypted-data-bags scripts/gen-encrypted-data-bag-fixtures.rb
git commit -m "feat(data-bag): read Chef encrypted data bag v1/v2/v3"
```

---

### Task 2: Encryption, item transforms and double-encryption guard

**Files:**
- Modify: `crates/microwave-client-data-bag/src/crypto.rs`
- Modify: `crates/microwave-client-data-bag/src/lib.rs`
- Modify: `crates/microwave-client-data-bag/tests/decrypt.rs`
- Create: `crates/microwave-client-data-bag/tests/encrypt.rs`

**Interfaces:**
- Consumes: Task 1 types.
- Produces:
  - `encrypt_value(&Value, &Secret, EncryptVersion) -> Result<Value, DataBagError>`
  - `encrypt_item(&Map<String, Value>, &Secret, EncryptVersion) -> Result<Map<String, Value>, DataBagError>`
  - `has_envelope_values(&Map<String, Value>) -> bool`
  - the existing `decrypt_item`/`decrypt_value`

- [ ] **Step 1: Write the failing tests**

`tests/encrypt.rs`:

```rust
use microwave_client_data_bag::{
    decrypt_item, encrypt_item, item_state, DataBagError, EncryptVersion, ItemState, Secret,
};
use serde_json::{json, Map, Value};

fn plain() -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("id".into(), json!("sample"));
    map.insert("string".into(), json!("hello world"));
    map.insert("number".into(), json!(42));
    map.insert("array".into(), json!([1, "two", false]));
    map
}

fn secret() -> Secret {
    Secret::from_literal("supersekret_from_file").unwrap()
}

#[test]
fn round_trips_v1_v2_and_v3() {
    for version in [EncryptVersion::V1, EncryptVersion::V2, EncryptVersion::V3] {
        let encrypted = encrypt_item(&plain(), &secret(), version).unwrap();
        assert_eq!(item_state(&encrypted), ItemState::Encrypted);
        assert_eq!(decrypt_item(&encrypted, &secret()).unwrap(), plain());
    }
}

#[test]
fn refuses_to_double_encrypt() {
    let encrypted = encrypt_item(&plain(), &secret(), EncryptVersion::V3).unwrap();
    let error = encrypt_item(&encrypted, &secret(), EncryptVersion::V3).unwrap_err();
    assert!(matches!(error, DataBagError::AlreadyEncrypted));
}

#[test]
fn refuses_a_mixed_item() {
    let mut mixed = plain();
    mixed.insert(
        "encrypted".into(),
        encrypt_item(&plain(), &secret(), EncryptVersion::V3).unwrap()["string"].clone(),
    );
    let error = encrypt_item(&mixed, &secret(), EncryptVersion::V3).unwrap_err();
    assert!(matches!(error, DataBagError::MixedItem));
}

#[test]
fn v3_envelope_has_the_chef_shape() {
    let encrypted = encrypt_item(&plain(), &secret(), EncryptVersion::V3).unwrap();
    let value = encrypted["string"].as_object().unwrap();
    assert_eq!(value["version"], json!(3));
    assert_eq!(value["cipher"], json!("aes-256-gcm"));
    assert!(value.contains_key("encrypted_data"));
    assert!(value.contains_key("iv"));
    assert!(value.contains_key("auth_tag"));
    assert!(!value.contains_key("hmac"));
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p microwave-client-data-bag --test encrypt`

Expected: compile failure because `encrypt_item`/`EncryptVersion` are missing.

- [ ] **Step 3: Implement encryption**

- v3: 12-byte random nonce, AES-256-GCM with `SHA-256(secret)` key, empty AAD, `encrypt_in_place_detached`; envelope fields `encrypted_data`, `iv`, `auth_tag`, `version`, `cipher`.
- v2: 16-byte random IV, AES-256-CBC/PKCS#7, `hmac = HMAC-SHA256(raw_secret, base64_ciphertext)`; envelope v2.
- v1: CBC envelope without hmac.
- `encrypt_item`: if `item_state` is `Encrypted` → `AlreadyEncrypted`; `Mixed` → `MixedItem`; copy `id`, encrypt every other value.
- `has_envelope_values`: true when at least one non-`id` value looks encrypted.
- Add a `#[cfg(test)]` helper that encrypts with a supplied IV/nonce for the fixed-vector test.

- [ ] **Step 4: Add the fixed-nonce compatibility test**

Generate a v3 fixture with a fixed nonce (add to the Ruby script):

```ruby
Chef::Config[:data_bag_encrypt_version] = 3
iv = "0123456789ab" # 12 bytes, base64 below
value = Chef::EncryptedDataBagItem::Encryptor.new("hello", short_secret, Base64.strict_encode64(iv)).for_encrypted_item
File.write(File.join(root, "v3-fixed.json"), JSON.pretty_generate({"id" => "fixed", "value" => value}) + "\n")
```

Rust test (inside `src/crypto.rs` or an integration test that can access the helper): encrypt `"hello"` with the same 12-byte nonce and assert the decoded `encrypted_data` and `auth_tag` equal the fixture's fields.

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test -p microwave-client-data-bag`

Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/microwave-client-data-bag fixtures/encrypted-data-bags scripts/gen-encrypted-data-bag-fixtures.rb
git commit -m "feat(data-bag): encrypt v1/v2/v3 and guard double encryption"
```

---

### Task 3: CLI secret/version options and resolution

**Files:**
- Modify: `crates/microwave-client/Cargo.toml` (add the data-bag crate)
- Modify: `crates/microwave-client/src/commands/data_bag.rs`
- Test: unit tests in `data_bag.rs`

**Interfaces:**
- Consumes: `Secret`, `EncryptVersion`.
- Produces:
  - `SecretArgs { secret: Option<String>, secret_file: Option<PathBuf>, encrypt: bool }` (`clap::Args`, flattened into the data bag subcommands)
  - `SecretSource::{None, Literal(String), File(PathBuf)}`
  - `resolve_source(config: &Config, args: &SecretArgs) -> Result<SecretSource, CliError>`
  - `SecretSource::is_cli()`, `SecretSource::is_some()`, `SecretSource::load() -> Result<Option<Secret>, CliError>`
  - `encrypt_version(config: &Config) -> Result<EncryptVersion, CliError>`

- [ ] **Step 1: Write the failing unit tests**

Add to `data_bag.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use microwave_client_config::Config;

    fn config() -> Config {
        Config::default()
    }

    #[test]
    fn cli_secret_and_secret_file_conflict() {
        let args = SecretArgs { secret: Some("x".into()), secret_file: Some("y".into()), encrypt: false };
        assert!(resolve_source(&config(), &args).unwrap_err().to_string().contains("only one"));
    }

    #[test]
    fn config_secret_and_secret_file_conflict() {
        let mut config = config();
        config.knife.insert("secret".into(), serde_json::json!("x"));
        config.knife.insert("secret_file".into(), serde_json::json!("y"));
        let args = SecretArgs::default();
        assert!(resolve_source(&config, &args).unwrap_err().to_string().contains("only one"));
    }

    #[test]
    fn cli_wins_over_config() {
        let mut config = config();
        config.knife.insert("secret".into(), serde_json::json!("config"));
        let args = SecretArgs { secret: Some("cli".into()), secret_file: None, encrypt: false };
        assert!(resolve_source(&config, &args).unwrap().is_cli());
    }

    #[test]
    fn explicit_empty_literal_and_empty_file_fail() {
        assert!(Secret::from_literal("").is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty");
        std::fs::write(&path, b" \n\x00").unwrap();
        assert!(Secret::from_file(&path).is_err());
    }

    #[test]
    fn encrypt_version_defaults_to_three_and_rejects_other_values() {
        assert_eq!(encrypt_version(&config()).unwrap(), EncryptVersion::V3);
        let mut config = config();
        config.knife.insert("data_bag_encrypt_version".into(), serde_json::json!(2));
        assert_eq!(encrypt_version(&config).unwrap(), EncryptVersion::V2);
        config.knife.insert("data_bag_encrypt_version".into(), serde_json::json!(4));
        assert!(encrypt_version(&config).is_err());
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p microwave-client --lib commands::data_bag`

Expected: compile failure because the types do not exist.

- [ ] **Step 3: Implement the options and resolution**

- Add `microwave-client-data-bag` to the CLI crate.
- Define `SecretArgs` with `--secret`, `--secret-file`, `--encrypt`.
- `resolve_source`:
  - CLI both → error "Please specify only one of --secret, --secret-file".
  - CLI one → `Literal`/`File` (`is_cli = true`).
  - Else `knife[:secret]`/`knife[:secret_file]`; both → error "Please specify only one of secret or secret_file in your config file".
  - Else top-level `config.extra["secret"]`/`secret_file`; both → error.
  - Else `None`.
- `SecretSource::load`: `None` → `Ok(None)`, `Literal` → `Secret::from_literal`, `File` → `Secret::from_file`, mapping `DataBagError` into `CliError`.
- `encrypt_version`: check `config.extra` then `config.knife`; accept `Value::Number` 1/2/3 or `Value::String` `"1"`/`"2"`/`"3"`; default 3; anything else → error naming the key.
- Add `#[derive(Default)]` to `SecretArgs` for tests.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test -p microwave-client --lib commands::data_bag`

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock crates/microwave-client
git commit -m "feat(data-bag): resolve secret and encryption version options"
```

---

### Task 4: `data bag show` decrypts or displays raw

**Files:**
- Modify: `crates/microwave-client/src/commands/data_bag.rs`
- Create: `crates/microwave-client/tests/encrypted_data_bags.rs`

**Interfaces:**
- Consumes: `SecretArgs`, `SecretSource`, `item_state`, `decrypt_item`.
- Produces: `ShowArgs` gains `#[command(flatten)] pub secret: SecretArgs`.

- [ ] **Step 1: Write the failing integration test**

`tests/encrypted_data_bags.rs` (copy the `mwc`/setup helpers from `editors.rs`):

```rust
#[tokio::test(flavor = "multi_thread")]
async fn show_decrypts_with_a_secret_and_warns_without_one() {
    let server = MockServer::start().await;
    // GET data/secrets/passwords returns fixtures/encrypted-data-bags/v2.json
    // (use a helper that reads the committed fixture).
    // 1) with --secret-file -> stdout contains "hello world", not "encrypted_data"
    // 2) without secret -> stdout contains "encrypted_data"; stderr contains
    //    "no secret provided"
}
```

Use the existing `editors.rs` setup for `-s/-u/-k` and a wiremock GET. Assert the decrypted JSON with `predicate::str::contains("hello world")` and the raw case with `contains("encrypted_data")`.

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test -p microwave-client --test encrypted_data_bags show_decrypts`

Expected: FAIL because `--secret-file` is not accepted and no decryption happens.

- [ ] **Step 3: Implement `show`**

- Add `SecretArgs` to `ShowArgs`.
- Fetch the raw item.
- `match item_state(raw.as_object())`:
  - `Encrypted`: resolve source; if `source.is_some()` load and decrypt, `eprintln!("Encrypted data bag detected, decrypting with provided secret.")`, use plaintext; else `eprintln!("Encrypted data bag detected, but no secret provided for decoding. Displaying encrypted data.")` and use raw.
  - `Plain`: if `source.is_some()` warn "Unencrypted data bag detected, ignoring any provided secret options."; use raw.
  - `Mixed`: warn "Data bag item mixes encrypted and plaintext values; displaying raw data."; use raw.
- `emit` the display value; the summary remains pretty JSON.

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test -p microwave-client --test encrypted_data_bags show_decrypts`

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/microwave-client/src/commands/data_bag.rs crates/microwave-client/tests/encrypted_data_bags.rs
git commit -m "feat(data-bag): decrypt items on show"
```

---

### Task 5: `data bag create BAG [ITEM]`

**Files:**
- Modify: `crates/microwave-client/src/commands/data_bag.rs`
- Modify: `crates/microwave-client/tests/encrypted_data_bags.rs`

**Interfaces:**
- Consumes: `SecretArgs`, `SecretSource`, `encrypt_item`, `encrypt_version`.
- Produces: `CreateArgs { bag: String, item: Option<String>, #[command(flatten)] secret: SecretArgs }`.

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test(flavor = "multi_thread")]
async fn create_an_item_in_an_existing_bag_and_encrypt_it() {
    // GET data/secrets -> 200 (bag exists)
    // POST data/secrets with an item whose values are v3 envelopes
    // run: data bag create secrets passwords --secret-file <fixture>
    // assert stdout "Created data_bag_item[passwords]" and the POST body has version 3
}

#[tokio::test(flavor = "multi_thread")]
async fn create_bag_without_an_item_ignores_the_missing_secret() {
    // GET data/secrets -> 404; POST data {"name":"secrets"}; run --encrypt with a
    // config secret_file that does not exist; assert code 0 and only the bag POST.
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p microwave-client --test encrypted_data_bags create_`

Expected: FAIL because `create` takes no item/secret and always POSTs the bag.

- [ ] **Step 3: Implement `create`**

- `GET data/<bag>`: 200 → `println!("Data bag {bag} already exists")`; 404 → POST and print `Created data_bag[bag]`; other errors propagate.
- If `item` is `None`, return.
- `let base = json!({"id": item});` run `editor::edit` with the session editor options.
- If `args.secret.encrypt || args.secret.secret.is_some() || args.secret.secret_file.is_some()`: load the secret (required) and `encrypt_item(outcome.value.as_object(), secret, version)`.
- POST to `data/<bag>`; print `Created data_bag_item[item]`; `print_after` prints the saved value.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test -p microwave-client --test encrypted_data_bags create_`

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/microwave-client/src/commands/data_bag.rs crates/microwave-client/tests/encrypted_data_bags.rs
git commit -m "feat(data-bag): create and encrypt items"
```

---

### Task 6: `data bag edit` decrypts and re-encrypts

**Files:**
- Modify: `crates/microwave-client/src/commands/data_bag.rs`
- Modify: `crates/microwave-client/src/commands/edit.rs` (remove the old `edit_data_bag`)
- Modify: `crates/microwave-client/tests/encrypted_data_bags.rs`

**Interfaces:**
- Consumes: `SecretArgs`, `SecretSource`, `item_state`, `decrypt_item`, `encrypt_item`, `encrypt_version`.
- Produces: `EditArgs` gains `#[command(flatten)] pub secret: SecretArgs`; `edit` uses `Editor` directly.

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test(flavor = "multi_thread")]
async fn edit_decrypts_a_v2_item_and_writes_v3_by_default() {
    // GET data/secrets/passwords -> v2 fixture
    // EDITOR script rewrites the temp file with {"id":"passwords","string":"changed",...}
    // PUT data/secrets/passwords -> assert every non-id value is a v3 envelope
    // stdout contains "Saved data_bag_item[passwords]"
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_an_encrypted_item_without_a_secret_fails_before_put() {
    // GET -> v2 fixture; no secret; assert code 1, no PUT, stderr mentions secret
}

#[tokio::test(flavor = "multi_thread")]
async fn edit_respects_data_bag_encrypt_version_two() {
    // config knife[:data_bag_encrypt_version] = 2; PUT body has version 2 and hmac
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p microwave-client --test encrypted_data_bags edit_`

Expected: FAIL because the current edit saves the raw encrypted envelope into the editor and writes it back.

- [ ] **Step 3: Implement `edit`**

- Move the data bag edit logic from `edit.rs` into `data_bag.rs` (or pass the secret args into `edit_data_bag`). Remove the old `edit_data_bag` caller.
- Fetch the current item.
- `encrypted = item_state(raw) == Encrypted`.
- If encrypted: load the secret (must exist) or error "You cannot edit an encrypted data bag without providing the secret."; `editable = decrypt_item(raw, secret)`.
- Else `editable = raw`; if encryption requested, load secret.
- Run `editor::edit(&editable, ...)`.
- If `encrypted || encryption_requested`: `saved = encrypt_item(edited.as_object(), secret, version)`; else `saved = edited`.
- PUT; print `Saving data bag unencrypted...` or `Encrypting data bag using provided secret.` on stderr; `Saved data_bag_item[item]` on stdout; `print_after` prints the plaintext edited value.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test -p microwave-client --test encrypted_data_bags edit_`

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/microwave-client/src/commands/data_bag.rs crates/microwave-client/src/commands/edit.rs crates/microwave-client/tests/encrypted_data_bags.rs
git commit -m "feat(data-bag): edit encrypted items"
```

---

### Task 7: `data bag from file` with the no-downgrade guard

**Files:**
- Modify: `crates/microwave-client/src/commands/data_bag.rs`
- Modify: `crates/microwave-client/src/commands/object_file.rs`
- Modify: `crates/microwave-client/tests/encrypted_data_bags.rs`

**Interfaces:**
- Consumes: `SecretArgs`, `SecretSource`, `item_state`, `has_envelope_values`, `encrypt_item`, `encrypt_version`.
- Produces:
  - `object_file::get_existing(api, object_path) -> Result<Option<Value>, CliError>`
  - `object_file::save_existing(api, collection, object_path, value, exists) -> Result<SaveOutcome, CliError>`
  - `FromFileArgs` gains `#[command(flatten)] pub secret: SecretArgs`.

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test(flavor = "multi_thread")]
async fn from_file_never_downgrades_an_encrypted_item() {
    // GET data/secrets/passwords -> v2 fixture
    // file: plaintext {"id":"passwords","string":"new"}
    // run from file --secret-file <fixture>
    // assert PUT body is encrypted v3 and contains no plaintext "new"
}

#[tokio::test(flavor = "multi_thread")]
async fn from_file_without_a_secret_refuses_to_overwrite_encrypted_data() {
    // GET -> v2 fixture; file plaintext; no secret
    // assert code 1, no PUT, stderr mentions secret
}

#[tokio::test(flavor = "multi_thread")]
async fn from_file_uploads_a_fully_encrypted_file_unchanged() {
    // GET -> 404; file v2 fixture; run; assert POST body equals the fixture
}

#[tokio::test(flavor = "multi_thread")]
async fn from_file_rejects_a_mixed_item_before_the_api_write() {
    // file mixes a plaintext value and an envelope; assert code 1 and no POST
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test -p microwave-client --test encrypted_data_bags from_file`

Expected: FAIL because `from file` saves plaintext over the encrypted item.

- [ ] **Step 3: Implement the guard**

- Refactor `object_file::save` into `get_existing` + `save_existing` (keep `save` as a wrapper).
- For each file:
  - Load, add the `id`, require an object.
  - `let existing = object_file::get_existing(api, &object).await?;`
  - `let file_state = item_state(&file_object);`
  - If `file_state == Mixed` → error before the write.
  - `let existing_encrypted = existing.as_ref().and_then(Value::as_object).map(is_encrypted_item).unwrap_or(false);`
  - If `existing_encrypted && file_state != Encrypted`:
    - load the secret (CLI or config; error if none);
    - `value = encrypt_item(&file_object, &secret, version)`.
  - Else if `file_state == Plain && encryption_requested`:
    - load the secret; encrypt.
  - Else use the file value as-is (fully encrypted stays unchanged).
  - `save_existing(..., exists)`; print Created/Updated.
- Load the secret at most once per command (cache in an `Option<Secret>`), but only when a branch needs it.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test -p microwave-client --test encrypted_data_bags from_file`

Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/microwave-client/src/commands/data_bag.rs crates/microwave-client/src/commands/object_file.rs crates/microwave-client/tests/encrypted_data_bags.rs
git commit -m "feat(data-bag): encrypt from-file writes and forbid downgrades"
```

---

### Task 8: Documentation and full verification

**Files:**
- Modify: `README.md`

**Interfaces:**
- Consumes: the completed command surface.
- Produces: user-facing documentation; no production code.

- [ ] **Step 1: Update the README**

- Add encrypted data bags to the status/command table.
- Document:
  - `--secret`, `--secret-file`, `--encrypt`;
  - `data_bag_encrypt_version` (default 3);
  - v1/v2/v3 read, v3 write, v0 not detected;
  - `--secret` is argv-visible, prefer `--secret-file`;
  - `from file` never downgrades an encrypted item and needs a secret for a
    plaintext file over an encrypted item;
  - `edit` re-encrypts with the configured version (v2 becomes v3 by default).
- Remove encrypted data bags from Known gaps, keep Chef Vault out.

- [ ] **Step 2: Run the full verification**

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

Expected: all clean. If clippy reports pre-existing warnings outside the new
code, name them; do not silence new ones.

- [ ] **Step 3: Commit**

```bash
git add README.md
git commit -m "docs(data-bag): document encrypted data bags"
```

---

## Self-Review

- **Spec coverage:** secret/version resolution (Task 3), v1/v2/v3 read (Task 1), v1/v2/v3 write and double-encryption guard (Task 2), show (Task 4), create (Task 5), edit (Task 6), from-file no-downgrade (Task 7), docs (Task 8).
- **Type consistency:** `Secret`, `EncryptVersion`, `ItemState`, `SecretArgs`, `SecretSource`, `resolve_source`, `encrypt_version`, `item_state`, `encrypt_item`, `decrypt_item`, `get_existing`, `save_existing` are defined once and reused.
- **Review Focus:** the five failure modes each have a named test in Tasks 1, 2, 5 and 7.
- **Deliberate omissions:** v0 detection, Chef Vault, key rotation and `.rb` files are out of scope per the spec.
