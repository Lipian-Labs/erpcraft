---
id: migrations
name: Database migrations
paths:
  - "**/migrations/**"
---

Migrations are append-only: never edit one already on `develop` or `main` (`.claude/skills/erpcraft-schema-changes/SKILL.md`). A migration never rewrites or deletes ledger rows and never disables the balance trigger or the closed-period guard. A new required column gets a value for every existing row in the same migration.
