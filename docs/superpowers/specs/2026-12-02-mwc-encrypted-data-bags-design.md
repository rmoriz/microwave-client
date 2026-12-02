# Encrypted data bags

- Date: 2026-12-02
- Status: draft, awaiting approval
- Scope decision: read Chef encrypted data bag formats v1, v2 and v3; write the
  configured version, default v3 (knife parity)
- Reference implementation: `../chef` (`lib/chef/encrypted_data_bag_item*`) and
  `../knife` (`lib/chef/knife/data_bag_*`)

## Intent

`mwc data bag` currently reads and writes plaintext items only. The microwave
Chef repository already stores encrypted items in format v2, so the tool cannot
show or edit them. This adds encrypted data bags to the existing data bag
commands without shelling out to Ruby or OpenSSL.

The server never sees a special object type: an encrypted item is a normal
JSON object whose `id` stays plaintext and whose other values are per-value
encryption envelopes. That is exactly what Chef writes and reads.

## Goals

- Read v1 (`aes-256-cbc`), v2 (`aes-256-cbc` + HMAC) and v3
  (`aes-256-gcm`) encrypted values.
- Detect an encrypted item the way Chef does: all values except `id` look like
  a complete v1/v2/v3 envelope; an item with only `id` is not encrypted.
- Write the configured encryption version (`data_bag_encrypt_version`, default
  3) for `create`, `edit` and `from file` when encryption is requested.
- `edit` decrypts the item for the editor and re-encrypts the result with the
  configured version, even when the item was v1/v2. This is knife parity.
- `show` decrypts when a secret is available; without a secret it prints the
  encrypted data and warns on stderr.
- Add `--secret`, `--secret-file` and `--encrypt` to `show`, `create`, `edit`
  and `from file`, plus the matching `knife[...]`/top-level config keys.
- Never print the secret, and never write it to a workstation file or a log.

## Non-goals

- Format v0 (the YAML envelope). Like Chef's `CheckEncrypted`, it is not
  auto-detected: a v0 value is a bare string, so it is treated as plaintext and
  never written. There is no v0 heuristic (it would misclassify legitimate
  strings); migrate old v0 items once with Chef.
- Chef Vault, key rotation, re-encrypting a whole bag in one command.
- Encrypted data bags in bootstrap beyond copying the configured secret (that
  already exists).
- `.rb` data bag files (`from file` remains JSON/JS only).
- Changing the server API or adding an encryption flag to the server.

## Anti-goals

- Shelling out to Ruby, `chef`, `knife` or `openssl` at runtime.
- Guessing a secret: `--encrypt` without a secret, `--secret` together with
  `--secret-file`, or a missing/empty secret file fails before an API write.
- Double encryption: a value that already looks like an envelope is never
  encrypted again. `encrypt_item` rejects such a value with a clear error
  ("decrypt it first"); `from file --encrypt` leaves a fully encrypted item
  unchanged and rejects a mixed item before the API write. `edit` decrypts
  first, so an envelope-shaped value that remains afterwards is an error.
- Downgrade: `from file` never replaces a server-side encrypted item with
  plaintext. If the existing item is encrypted and the file is plaintext, it is
  encrypted with the configured version (using the CLI or config secret) even
  without `--encrypt`; if no secret is available it fails before the write.
- Printing plaintext when the user asked for raw encrypted data, or vice versa
  without saying so.

## Constraints

- Rust 1.94, edition 2021, AGPL-3.0-only.
- RustCrypto (`aes`, `cbc`, `aes-gcm`, `hmac`, `sha2`) plus `base64`; no C
  crypto dependency beyond what Rust already builds.
- The AES key is `SHA-256(secret_bytes)` for v1/v2/v3, matching Chef.
- The v2 HMAC key is the **raw secret bytes**, not a SHA-256 digest. Its message
  is the **verbatim stored `encrypted_data` string**, including the line breaks
  Chef's `Base64.encode64` produces. Normalizing or decoding that string before
  the HMAC makes every real Chef v2 item unreadable.
- v1/v2 use AES-256-CBC with PKCS#7 and a random 16-byte IV; v2 adds the HMAC.
  v3 uses AES-256-GCM with a random 12-byte nonce, an empty AAD and a separate
  16-byte auth tag.
- The plaintext serialized for each value is `{"json_wrapper": <value>}`.
- Base64 whitespace tolerance applies only when decoding `encrypted_data`
  (ciphertext), `iv` and `auth_tag`. The HMAC input is the stored string as-is.
- New output may use base64 without line breaks; Chef accepts it.

## Approaches considered

1. **New `microwave-client-data-bag` crate (chosen).** It owns secret loading,
   envelope detection, encryption/decryption and item-level helpers; the CLI
   crate only resolves flags and messages. Testable without a server, mirrors
   the `microwave-client-bastion`/`bootstrap` split.
2. **Put the crypto in `microwave-client-cookbook` or the CLI crate.** Reuses
   existing crates but mixes domains or makes the crypto hard to test in
   isolation. Rejected.
3. **Shell out to Ruby/OpenSSL.** Rejected: defeats the single static binary
   and the project's anti-goal.

## Design

### CLI

| Command | New options | Behavior |
|---|---|---|
| `data bag show BAG ITEM` | `--secret`, `--secret-file` | decrypt if the item is encrypted and a secret is available; otherwise print raw and warn |
| `data bag create BAG [ITEM]` | `--secret`, `--secret-file`, `--encrypt` | create the bag; with ITEM, edit and optionally encrypt the item |
| `data bag edit BAG ITEM` | `--secret`, `--secret-file`, `--encrypt` | decrypt, edit, re-encrypt with the configured version |
| `data bag from file BAG PATH` | `--secret`, `--secret-file`, `--encrypt` | optionally encrypt each item before saving |
| `data bag list`, `delete` | — | unchanged |

`--secret` takes a literal secret string; `--secret-file` reads a file as raw
bytes and strips leading/trailing NUL and ASCII whitespace, exactly like Ruby's
`String#strip` (space, tab, LF, VT, FF, CR, NUL). Both together are an error.
An empty literal secret or an empty file is an error. `--encrypt` is only a
request to encrypt: with a CLI secret it is implied, with a config secret it is
required (knife's "config secret needs --encrypt" rule). Decrypting in
`show`/`edit` does not need `--encrypt`. `create BAG` without an item ignores
the encryption options entirely, including a missing config secret file, just
like knife.

Config sources, in order: CLI, `knife[:secret]` / `knife[:secret_file]`, then
top-level `secret` / `secret_file` in the config file. A config that sets both
`secret` and `secret_file` is an error, as are both CLI flags.

### Secret loading

- `--secret` is used as raw bytes exactly as given (no trim); an empty literal
  is an error. It is visible in the process list; document that
  `--secret-file` is preferred.
- `--secret-file` is read as raw bytes, leading/trailing NUL and ASCII
  whitespace are removed like Ruby's `strip`, and an empty value is an error.
  The content is **not** base64-decoded and does not have to be UTF-8. Chef
  uses the stripped bytes as the passphrase; the AES key is `SHA-256` of it and
  the v2 HMAC key is the bytes themselves.
- The secret is held only in memory for the command; no temp file, no log, no
  debug output.

### Item detection and transformation

- `looks_encrypted(value)` is true only for an object whose keys exactly match
  one of:
  - v1: `encrypted_data`, `iv`, `version`, `cipher`
  - v2: the v1 set plus `hmac`
  - v3: the v1 set plus `auth_tag`
- `is_encrypted_item(map)` is true when the map has at least one non-`id` key
  and every non-`id` value looks encrypted.
- `encrypt_item(map, secret, version)` copies `id` unchanged and replaces every
  other value with a fresh envelope. `decrypt_item` does the inverse. The
  result is a plain `serde_json::Map`.

### Crypto

- **v3 encrypt:** `nonce = 12 random bytes`, GCM with `key = SHA256(secret)`,
  empty AAD; plaintext `{"json_wrapper": value}`; envelope:
  `{"encrypted_data": b64(ciphertext), "iv": b64(nonce), "auth_tag": b64(tag),
  "version": 3, "cipher": "aes-256-gcm"}`.
- **v3 decrypt:** decode the three base64 fields, open GCM, parse the wrapper.
  A bad tag or bad JSON is a decryption error naming the item/value.
- **v2 encrypt (only when configured):** `iv = 16 random bytes`, AES-256-CBC
  with PKCS#7 (`key = SHA-256(secret)`); `encrypted_data = b64(ciphertext)`;
  `hmac = b64(HMAC-SHA256(raw_secret, encrypted_data_string))`; envelope v2.
- **v2 decrypt:** verify the HMAC over the exact stored base64 string with the
  raw secret in constant time, then CBC-decrypt and parse the wrapper.
- **v1 decrypt:** CBC-decrypt without HMAC. v1 encrypt is available when
  configured.
- **v0:** not detected and not written. A v0 value is a bare string, so it is
  displayed as plaintext (Chef's `CheckEncrypted` behaves the same). The spec
  does not invent a YAML heuristic.
- Randomness comes from the operating system CSPRNG (`getrandom`/`rand`); a
  fixed IV/nonce is exposed only to tests.

### Command behavior

- **show**: fetch the raw item. If encrypted and a secret is available,
  decrypt and print the plaintext; warn on stderr that it was decrypted. If
  encrypted and no secret, print the raw item and warn on stderr. If
  unencrypted and a secret was supplied, warn that it is ignored. The warnings
  go to stderr so `-F json` remains valid.
- **create**: `GET data/<bag>` first. If it exists, print
  `Data bag <bag> already exists`; if it returns 404, POST it. Then, with ITEM,
  start from `{"id": <item>}`, use the editor, encrypt when requested, and POST
  to `data/<bag>`. Without ITEM the encryption options are ignored and no
  secret is read. `--disable-editing` posts the base item unchanged (the
  existing editor semantics).
- **edit**: fetch, detect. Encrypted without a secret is an error. Encrypted
  with a secret is decrypted for the editor. After editing, encrypt when the
  item was encrypted or encryption was requested; otherwise save plaintext.
  Always PUT, matching the current data bag edit. `--print-after` prints the
  plaintext item that was saved.
- **from file**: for each file, add the `id` from the filename as today, then
  GET the existing server item (404 means new). Decide per item:
  - existing item encrypted, file item fully encrypted: do not re-encrypt it
    (even with `--encrypt`); still create/update it with exactly the file's
    payload.
  - existing item encrypted, file item plaintext: encrypt it with the
    configured version before the write, using the CLI or config secret. This
    happens even without `--encrypt`; if no secret is available, fail before
    the API write. A plaintext write over an encrypted server item is never
    allowed.
  - existing item encrypted, file item mixed (some envelopes, some plaintext):
    fail before the API write.
  - existing item unencrypted or absent: encrypt the plaintext file when
    encryption was requested (`--encrypt` or a CLI secret); otherwise save it
    plaintext as today.
  - file item already encrypted and the server item unencrypted or absent:
    save the file payload as-is; no double encryption.
  - file item mixed (some envelopes, some plaintext): always an error before
    the API write, regardless of the server item.
  A folder is processed in sorted order as today. "Unchanged" therefore means
  the payload, not skipping the upload.
- **messages**: `Encrypting data bag using provided secret.`,
  `Encrypted data bag detected, decrypting with provided secret.`,
  `Encrypted data bag detected, but no secret provided for decoding. Displaying
  encrypted data.`, `Unencrypted data bag detected, ignoring any provided
  secret options.` — stderr.

### Encryption version

- `data_bag_encrypt_version` is read from the top-level config or
  `knife[:data_bag_encrypt_version]`; default 3.
- Accept 1, 2 or 3 as number or string; anything else is a clear error before
  the API write.
- `edit` always writes the configured version, so editing a v2 item with the
  default converts it to v3. Set `data_bag_encrypt_version = 2` to keep v2.

### Failure behavior

- Secret/file/version/flag validation happens before the API request.
- `from file` over an encrypted server item without a usable secret is an
  error before the write; the server item stays encrypted and untouched.
- Decryption failures name the item and value but never include the secret or
  plaintext.
- A failed editor or API write leaves the server item untouched; the editor
  temp file is removed by the existing tempfile handling.
- `show` of an encrypted item without a secret is not an error.

### Security

- `--secret` is argv-visible; documented.
- `--secret-file` and config secrets are never printed, even with `-V`.
- The editor temp file contains plaintext for `edit`, as with knife; it is a
  0600 tempfile and is removed after the editor exits.
- The crate does not cache secrets globally; each command owns its secret for
  the duration of the call.

## Testing

- Crypto fixtures generated once with Ruby Chef, committed under
  `fixtures/encrypted-data-bags/`:
  - v1, v2 and v3 envelopes for a string, number, boolean, null, array and
    nested object, with a short secret and a long passphrase-like secret.
  - A v2 envelope with base64 line breaks, proving the HMAC still uses the
    verbatim stored string while the ciphertext decode tolerates whitespace.
  - A binary secret with NUL/whitespace edges for the `strip` semantics.
  - A tampered v2 HMAC and a tampered v3 tag for failure tests.
  - A v0 string value, proving it is treated as plaintext and not decrypted.
- Rust unit tests:
  - decrypt every fixture and compare the plaintext values;
  - round-trip encrypt/decrypt for v1/v2/v3;
  - v3 encryption with a fixed nonce matches the Ruby fixture's ciphertext and
    tag byte-for-byte;
  - v2 HMAC verification uses the raw secret and the verbatim stored string,
    is constant-time and rejects a tampered envelope;
  - `looks_encrypted`/`is_encrypted_item` match Chef's exact-key-set rules, and
    a v0 string value is not classified as encrypted;
  - the AES key uses SHA-256 of the stripped secret while the HMAC key uses
    the stripped bytes themselves;
  - empty/missing secrets and unsupported versions are clear errors;
  - `encrypt_item` rejects an already-encrypted value instead of double
    encrypting it.
- CLI integration tests with wiremock and a fake editor:
  - `show` with a secret decrypts; without a secret prints raw and warns on
    stderr; unencrypted with a secret warns;
  - `create BAG ITEM` encrypts when requested; without a secret stays plaintext;
  - `edit` of a v2 fixture decrypts, re-encrypts as v3 (default), and the PUT
    body is an encrypted v3 item;
  - `edit` with `data_bag_encrypt_version = 2` writes v2;
  - `from file` encrypts each item, leaves a fully encrypted item unchanged,
    rejects a mixed item, and works in sorted order for a folder;
  - `from file` over an existing encrypted item with a plaintext file encrypts
    before the write with a config secret and without `--encrypt`; without any
    secret it fails and the server item is untouched;
  - `from file` over an existing encrypted item with a fully encrypted file
    writes the file payload unchanged;
  - `create BAG` on an existing bag prints "already exists" and still creates
    the item; `create BAG --encrypt` without an item ignores the missing
    secret;
  - `--secret` + `--secret-file`, `--encrypt` without a secret on an item,
    missing/empty secret files and invalid versions fail before any API call;
  - the secret and plaintext never appear on stdout/stderr.
- Optional live test with the real server and a real secret file; not in CI.

## What is left to the builder

- Exact crate module split (`secret.rs`, `envelope.rs`, `crypto.rs`, `item.rs`)
  and error enum names.
- Whether to add `zeroize` for the in-memory secret and plaintext buffers.
- Exact wording of prompts/warnings and whether `show` uses the existing
  `emit` summary for plaintext.
- Whether `create BAG ITEM` should also accept `--disable-editing` as the
  documented non-interactive path (the existing editor already does).
- Fixture generation script details (the fixture files themselves are
  committed, CI does not need Ruby).
