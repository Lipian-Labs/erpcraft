---
id: licence-headers
name: Licence headers
---

ERPCraft is AGPL-3.0-only as a whole and ports ERPNext (GPL-3.0). Every source file starts with an SPDX header (CONTRIBUTING.md, "Licence headers"):

- `GPL-3.0-only`, Frappe's copyright line, the ERPNext files it came from and a dated "Modified by the ERPCraft contributors" line, when any code is ported, translated or closely adapted from ERPNext.
- `AGPL-3.0-only` when the file is written new.

Flag a file that looks ported (ERPNext's structure, names or logic in close translation) but carries the AGPL-3.0-only header, and a ported header that does not list its source files. The ERPNext name or logo must never appear in crate names, binaries, UI strings or branding.
