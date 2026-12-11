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
