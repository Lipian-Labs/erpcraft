# erpcraft-secrets

Secrets kept by reference (#92): the database holds a secret's name, and a file of that name in the folder `ERPCRAFT_SECRETS_DIR` holds the secret. A client secret of an OpenID Connect provider (#102) and the password of a directory's service account (#103) are kept this way, and so are the CA certificates a directory's connection is to trust. Moved out of `erpcraft-server` so that `erpcraft-directory` and `erpcraft-admin` read secrets by the same rules.

## How it works

- **`read_secret(folder, name)`** gives the file's text without the line break at its end, as a `Secret`: at most 4 KiB, UTF-8, not blank.
- **`read_certificates(folder, name)`** gives the file's bytes: at most 256 KiB, UTF-8, with at least one `-----BEGIN CERTIFICATE-----` block. The certificates themselves are read by the TLS library that takes them.
- **The file is read each time it is needed,** on tokio's blocking threads, so a secret that was changed is used at once, without a restart.
- **The name is checked whatever the database holds:** 1 to 128 ASCII letters, digits, dots, hyphens and underscores, not starting with a dot. No other name can lead out of the folder, on Linux or on Windows (no `/`, `\`, `:` or `..`).
- **`Secret`** is wiped from memory when dropped and its `Debug` shows nothing. `expose` gives the text, to send where it belongs.
- **`SecretError`** names the secret but never the folder, and never holds the file's contents.

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | The public names |
| `src/secret.rs` | `Secret` |
| `src/read.rs` | `read_secret`, `read_certificates`, and which names are taken |
| `src/error.rs` | `SecretError` |

## Running the tests

`cargo test -p erpcraft-secrets`. They write a few files under the system's temporary folder and remove them.
