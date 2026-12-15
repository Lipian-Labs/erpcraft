# crates

ERPCraft's Rust crates, one folder per crate, named `erpcraft-*` (see `docs/plan.md`, "Architecture").

| Crate | What it holds |
|---|---|
| `erpcraft-auth` | Users and sign-in: argon2id passwords, opaque revocable tokens, API keys and the limits on failed sign-ins |
| `erpcraft-core` | The platform's record types (Company, Currency, User, Role, User Permission, Permission Rule, Attachment), the permission decision, and later validation and numbering |
| `erpcraft-db` | The Postgres schema: migrations and the constraints that guard the books |
| `erpcraft-ledger-kernel` | The pure, verified posting rules |
| `erpcraft-meta` | Record-type definitions turned into Postgres DDL, API routes and list/form views (prototype) |
| `erpcraft-permissions` | Permission checks over Postgres: loads what the decision reads, and filters lists in SQL |
| `erpcraft-audit` | The audit log over Postgres: one row per operation on a record in the change's own transaction, and a record's history read with the permission to read the record |
| `erpcraft-files` | Attachments: upload checks (names, sizes, kinds by content), content storage on a shared folder or S3 keyed by tenant and SHA-256, and the attachment service |
| `erpcraft-api` | The shapes the HTTP API puts on the wire: the response envelope, error codes, pagination and the sign-in bodies, shared by the server and the client |
| `erpcraft-records` | Create, read, change, list and delete for any record type over Postgres, from its definition: names and links turned into ids, child rows, permissions and the audit row on every operation |
| `erpcraft-oidc` | Sign-in through an organisation's OpenID Connect provider: its published document and keys, the code exchange, and the id token checked in full; no database and no web framework |
| `erpcraft-secrets` | Secrets kept by reference: a file of the given name in `ERPCRAFT_SECRETS_DIR`, read each time it is needed, and the CA certificates a directory's connection trusts |
| `erpcraft-directory` | Sign-in through an organisation's LDAP directory (Active Directory, OpenLDAP, FreeIPA, 389 DS) over LDAPS or StartTLS: the person found with a read-only service account, the password checked by a bind, the account's state read, and a check for administrators; with a fake directory for tests; no database |
| `erpcraft-server` | The HTTP API (Axum): every record type's routes, sign-in (with a password or through a provider), request ids, idempotent writes, rate limits, health and readiness |
| `erpcraft-admin` | The set-up program: runs the migrations, creates tenants and their first users |
| `erpcraft-client` | The typed client of the HTTP API, for the Dashboard, station programs and the phone; native and wasm32 |
| `erpcraft-ui-model` | The screens as data: what each screen shows, the commands it takes and the requests it makes, with no drawing and no I/O; native and wasm32 |
| `erpcraft-ui` | The screens drawn with GPUI: views that paint the screen model's snapshot and send its commands, with requests run through a backend the program supplies |
| `erpcraft-desktop` | The desktop program for Linux and Windows: one window with the screens, their requests made by `erpcraft-client` on a tokio runtime |
