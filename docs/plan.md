# ERPCraft: an ERP suite in Rust, with a proven ledger

> This copy is the one kept up to date.
>
> Issue and pull request numbers up to #108 in this plan and in code comments refer to the project's earlier private tracker, kept as an archive; the open ones were filed again in this repository, and [`issue-map.md`](issue-map.md) lists their new numbers.

Written 2026-12-09. Supersedes the "adopt ERPNext" part of the Dashboard repository's `.claude/plans/2026-12-04-erp-integration.md` (its CAD, help-desk and Dashboard-link sections still hold). **Phase 0 done (2026-12-09); Phase 1 started (2026-12-09, issue #9).**

## Decisions already made (the user, 2026-12-09)

- **A complete ERP suite, ported from ERPNext to Rust** (changed 2026-12-09, see rule 1): accounting, buying, selling, inventory, manufacturing, HR and time, projects, quality, assets. We are not running ERPNext itself; we translate its logic into our own architecture.
- **Stack:** Rust, PostgreSQL, GPUI with GPUI Kit for every UI: the desktop (the Dashboard) and, compiled to WebAssembly, the browser. One UI library (the user, 2026-12-12).
- **Used first in a sheet-metal shop, built from day one for other companies.** It is open source and no licences are sold. **Public from 2026-12-11** (the user), earlier than first planned, as a fresh repository with no earlier history.
- **Long and slow is fine.** Correctness comes before speed of delivery.
- **The books are backed by machine-checked proofs**, not only by tests.
- **Records are keyed by numeric id** (the user, 2026-12-09). Every record's primary key is a `bigint` id within its tenant, and links between records store that id. Its `name` stays a unique, renamable field per tenant, and the API, the UI and the differential tests against ERPNext keep using names, which are turned into ids at the edge. *Why:* the ledger is insert-only, so anything it points at needs a key that never changes; ERPNext's text `name` keys with `ON UPDATE CASCADE` would have to rewrite ledger rows on a rename. *Replaces:* the record-type engine prototype's text `name` keys (#32), which followed ERPNext; #52 moved the tables, links and child rows to ids and #49 adds routes by id; the ledger's `company_id` and `account_id` become foreign keys to those ids with the tables they point at (#58, and the chart of accounts in Phase 2).

## Rules that follow from those decisions

1. **ERPNext is ported, under its licence** (the user, 2026-12-09). We read ERPNext's source (`../erpnext`, develop branch, 2026-12-09; stable branches version-15 and version-16) and translate its logic to Rust. ERPNext is GPL-3.0, so every ported file stays GPL-3.0-only and carries Frappe's copyright notice and a note that we modified it; files we write new are AGPL-3.0-only (header formats in `CLAUDE.md`). ERPNext also runs as a black box for differential tests. *Replaced:* the clean room (behaviour only, never the source), chosen earlier the same day so a closed commercial licence could be sold. The user does not plan to sell it, so the clean room's cost bought nothing.
2. **No CLA.** With no commercial licence, nobody needs to own all the copyright. Contributors keep theirs and license it under the project's licence (inbound = outbound); a DCO sign-off on each commit can be added at release.
3. **Every dependency must have a licence compatible with AGPL-3.0.** `cargo deny` runs in CI with a list of allowed licences (MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0, LGPL-3.0, GPL-3.0, AGPL-3.0). GPL-2.0-only is not compatible and is refused.
4. **Multi-company, multi-currency and multi-tenant from the first table.** These are the hard things to add later, and outside customers need them.
5. **Nothing specific to one shop in the core.** A shop's own rules (gauges, bend tables, machine software, time clocks) live in modules or plugins on top, as SolidFab plugins do.

## Licence: AGPL-3.0, with GPL-3.0 ported files (decided by the user, 2026-12-09)

- **ERPCraft as a whole: AGPL-3.0-only.** Anyone who runs a modified copy, including as a hosted service, must publish their changes. GPLv3 section 13 allows ERPNext's GPL-3.0 code to be combined with it; the network clause then covers the combined work.
- **Ported files: GPL-3.0-only,** with Frappe's copyright notice, the ERPNext files they came from, and a dated "modified by the ERPCraft contributors" note (GPLv3 section 5a).
- **Files ported from an AGPL-3.0 app** (Frappe Helpdesk, CRM, Print Designer) are AGPL-3.0-only like the rest of ERPCraft, and carry that app's copyright notice, the files they came from and the same dated note (AGPLv3 section 5a). Files ported from an MIT one (the Frappe framework, Payments) keep its copyright line and say MIT.
- **No commercial licence and no CLA.** Nobody earns from licences; other companies may use, host and change ERPCraft under the AGPL.
- **The sheet-metal modules are open source too,** so other shops can use them.
- **Day-one repository files:** `LICENSE` (AGPL-3.0 text), `LICENSES/GPL-3.0-only.txt`, an SPDX header in every source file, `NOTICE` (ERPCraft contains code ported from ERPNext, Copyright Frappe Technologies Pvt. Ltd. and contributors, GPL-3.0), `CONTRIBUTING.md` (the header rules), and `cargo deny`.
- **Trademark:** ERPNext's name and logo belong to Frappe. ERPCraft may describe itself as a port of ERPNext but never uses the name or logo in its own branding.

Rejected: GPL-3.0 for the whole (hosting a modified copy would not oblige anyone to share); the earlier clean room with a commercial licence (see rule 1).

**Name: ERPCraft** (the user, 2026-12-10; the working name until then was Keelson, chosen 2026-12-09). It follows the owner's "…Craft" family of names. Repository `erpcraft`, crates `erpcraft-*` (e.g. `erpcraft-ledger-kernel`), Lean namespace `ERPCraft`, Postgres roles `erpcraft_owner` and `erpcraft_app`. A check on 2026-12-10 found other projects with the name (two open-source Rust ERPs on GitHub named `erpcraft`, one of them active; `erpcraft.com` for sale; no crate, npm or PyPI package); the owner accepts the collision. Before release: USPTO search in classes 9 and 42.

**Home: Lipian Labs** (the user, 2026-12-10), an LLC the owner is forming, which owns the GitHub organization (`lipian-labs`), the name and the donation accounts. The copyright stays with the ERPCraft contributors (no CLA). The public repository is created under that organization at release.

**Hosting: GitHub (the user, 2026-12-09),** because more users and contributors are there. Public since 2026-12-11 as `github.com/lipian-labs/erpcraft`, a fresh repository; the earlier private repository is kept as an archive.
- CI: GitHub Actions with Linux and Windows runners. Private repositories have limited free minutes; public ones are free. A self-hosted runner on a pve1 VM can take the long proof and proptest runs.
- At release: GitHub Issues and Discussions for the community, a DCO check on pull requests, releases with SBOMs and signed artifacts, Dependabot and code scanning.
- The Dashboard's `erpcraft-client` dependency is a git dependency on the GitHub repository (SSH while it is private), as the Dashboard already does with other git dependencies.

## Architecture

A separate private repository on GitHub (a Cargo workspace), not part of the Dashboard repository. The Dashboard uses its client crate, the way it uses its own `crates/action1` today.

| Crate | What it holds | Builds for |
|---|---|---|
| `erpcraft-ledger-kernel` | Pure posting rules: money, journals, balances, allocation, period close. No I/O, no allocation-heavy code. **The verified part** | native, wasm32 |
| `erpcraft-spec` (Lean 4, not Rust) | The mathematical model of the books and the theorems about it | Lean |
| `erpcraft-core` | Record types, validation, numbering, permissions logic, built on the kernel | native, wasm32 |
| `erpcraft-meta` | Record-type definitions → Postgres migrations, API routes, generic list/form descriptions | native |
| `erpcraft-db` | `sqlx` queries (checked against the schema at compile time), migrations, constraints | native |
| `erpcraft-server` | Axum HTTP + WebSocket API, auth, audit, background jobs | native (Linux and Windows) |
| `erpcraft-client` | Typed API client used by the Dashboard, station exes, phone | native, wasm32 |
| `erpcraft-web` | Browser UI: the same GPUI screens as the desktop, compiled to WebAssembly (see "The browser UI" below) | wasm32 |
| modules (`erpcraft-accounts`, `erpcraft-stock`, `erpcraft-mfg`, …) | One crate per module, feature folders inside | native, wasm32 where useful |

Desktop UI: GPUI with GPUI Kit (the user, 2026-12-09), its licence checked by `cargo deny` like any dependency. GPUI pages in the Dashboard (an "ERP" environment), generic list/form screens drawn from `erpcraft-meta` descriptions, hand-built screens where it matters (job entry, nest view, bank reconciliation).

**Link ids in the typed client** (2026-12-18, #93): a typed struct has no field for its links' ids, so `erpcraft-client` remembers them by record type and version and puts them back on a typed write that states that version. When two typed reads of one record at one version disagree on a link's id (linked records exchanged names in between), the client cannot tell which read a body came from, so the typed write that would send that link is refused before anything is sent (`ClientError::AmbiguousLink`, naming the field) rather than linking by name, which could silently change the target; the desktop treats it as a stale record and reads it again. A typed read handing back a handle with its own ids would remove the case altogether, but changes the typed API; it stays open for when the typed layer is next reworked. An untyped `Record` carries its own ids and is not affected.

### The browser UI (the user, 2026-12-12)

The browser UI is GPUI too, so there is one UI library and one set of screens. This replaces the earlier line, which had Leptos or Dioxus in the browser because GPUI did not run there.

What was checked on 2026-12-12, by reading and not by building:

- GPUI has a web platform for `wasm32-unknown-unknown`: Zed's pull request 50228, "GPUI on the web", merged into Zed's `main` on 2026-02-26. It describes itself as "a basic web platform".
- GPUI Kit builds for it and documents how (its WebAssembly guide, version 0.13.0): a nightly Rust toolchain, the `wasm32-unknown-unknown` target, `wasm-bindgen-cli` at the locked version, and Bun with Vite to serve. It draws with WebGPU and falls back to WebGL2.
- GPUI Kit calls its own web build "showcase only", not yet validated as a way to ship full applications.

What that means for ERPCraft, to be settled by a spike before phase 10 starts and not assumed:

- **Accessibility.** The page is painted into a canvas, so a screen reader sees nothing unless GPUI's web platform exposes an accessibility tree. WCAG 2.2 is in "Standards to design for"; if the canvas cannot meet it by phase 10, the customer and supplier portal needs an answer (GPUI's own accessibility work, or plain HTML for the portal's few pages) and the user decides which.
- **Text entry.** Keyboard and composition go through a hidden HTML input; input methods and on-screen keyboards have to be tested per browser and on phones.
- **Fonts.** The browser has no installed font database: fonts are embedded as subsets, and CJK coverage is partial.
- **Toolchain.** The web build needs nightly Rust today. ERPCraft's other crates stay on stable; only `erpcraft-web`'s build may use nightly, pinned by date, until GPUI's web platform builds on stable.
- **One window.** The web platform has one top-level window; dialogs are drawn inside it.
- **Files, clipboard, printing.** Each goes behind a small capability trait with a native and a browser implementation, so screens do not name the platform.
- **Browsers.** Which versions of Chrome, Firefox and Safari work, on desktop and phone, is not stated upstream and has to be measured.

Rules from now on, so the browser stays possible: screens depend on `erpcraft-client` and `erpcraft-core`, never on a native-only crate; anything that touches the file system, the clipboard, printing or windows goes through the capability traits; and the UI crates are built for `wasm32-unknown-unknown` in CI as soon as the first screen exists (today CI builds only the kernel for that target; `erpcraft-client` is checked for it by hand).

Where the page is served decides whether the API needs CORS: served by the API server itself it is same-origin and needs none; served from another origin, the server allows exactly that origin.

CORS (decided 2026-12-18, #48): off by default, so a server sends no CORS header until someone names an origin. `ERPCRAFT_CORS_ORIGINS` lists the exact origins allowed, each as a browser writes it, checked when the server starts; never a wildcard and never `null`. For a listed origin the server answers preflights and allows exactly the methods and request headers `erpcraft-client` sends (`authorization`, `content-type`, `if-match`, `x-tenant`, `idempotency-key`, `x-request-id`) and exposes exactly the headers it reads (`etag`, `location`, `x-request-id`, `idempotency-replayed`, `retry-after`, the rate-limit counters, and `content-disposition` for a download's file name, added with the client's attachment calls). No credentials mode: the client signs with a bearer token, never a cookie. CORS only decides what a browser lets a page read; who may call the API is still decided by the token. `erpcraft-client` runs in headless Chrome and Firefox in CI against a server set up this way (the `browser` job), which also shows that a browser drops `Authorization` when a redirect leads to another origin.

### Platforms (the user, 2026-12-09)

| Platform | Server | Desktop app | When |
|---|---|---|---|
| **Linux** | **The main server platform**: container image (LXC or Docker) + systemd unit; Postgres on Linux in its own VM | GPUI on Wayland and X11 (Zed's GPUI already runs there) | From phase 0 |
| **Windows** | Supported (service) for small shops | GPUI, the Dashboard's ERP environment | From phase 0 |
| **macOS / iOS** | — | GPUI runs on macOS; the phone app on iOS | Later: no Apple device yet. Keep the code free of anything that would block it |
| Browser | — | GPUI compiled to WebAssembly (`erpcraft-web`) | Phase 10 |

Rules so Linux works from the first commit:
- **CI builds and tests on Linux and Windows** for every pull request. Linux is also where Kani runs and where the server's integration tests run against a real Postgres.
- **No Windows-only APIs in ERPCraft crates.** COM, DPAPI and the registry stay in the Dashboard. Secrets go through one small trait: Windows Credential Manager on Windows, Secret Service (GNOME Keyring / KWallet) on Linux, Keychain later on macOS.
- **Paths through `directories`** (XDG folders on Linux, Roaming/Local on Windows), never hard-coded `C:\`. File names are case-sensitive on Linux, so tests run there.
- **Packages:** server as an OCI container image and `.deb`/`.rpm`; desktop as AppImage or Flatpak plus `.deb`/`.rpm` on Linux, MSI/bundle on Windows.
- **Hardware on Linux:** Zebra scanners as HID/serial, label printers over the network (ZPL), so station exes work on cheap Linux PCs.

### Deployment and high availability (the user, 2026-12-10)

The installation manual, when it is written (phase 12), describes one recommended architecture, which follows 3-2-1: **three servers, two on site and one off site.**

| Server | Where | What it runs |
|---|---|---|
| 1 | On site | The Postgres VM (the primary database) and the ERPCraft server in an LXC or Docker container |
| 2 | On site | The same again, ready to take over: a second Postgres VM that follows the first by replication, and a second ERPCraft server container |
| 3 | Off site | The last resort: a copy of the database and the backups, able to run ERPCraft if both on-site servers are lost |

- **Postgres runs in a virtual machine,** not in a container: the database has its own kernel, disk and memory, and is backed up and moved as a VM. The ERPCraft server runs in an LXC or Docker container (the OCI image) or as the systemd unit.
- **Two databases for redundancy.** The documentation tells every installation to keep a second database that follows the first, so the loss of one machine loses no posted record.
- **The three servers check each other's status** and decide together when to switch. A server takes over only when two of the three agree that the active one is gone, so a broken network link between two of them cannot leave two primaries (split brain).
- **One server is allowed, not recommended.** Everything can run on a single machine (small shops, trials); the manual says plainly what that gives up: no failover, and backups must still leave the machine.

What the code must keep so this stays possible, checked as each piece lands (#93):
- The ERPCraft server holds no state between requests: sessions, rate limits, locks and numbering counters are in Postgres, so any server container can answer any request.
- Attachments go to storage every server can reach (shared or object storage), never to a container's own disk.
- The change feed reaches users connected to any server.
- Migrations run once, as their own step, not from every server when it starts.
- The server has health and readiness endpoints for whatever switches traffic, and reconnects to the database after a failover without losing or repeating a posting.

Which tools do the replication, the status checks and the switch is decided when the manual is written, and tested by stopping each server in turn while users post.

### Agents through MCP (the user, 2026-12-15)

An agent (an AI assistant a user runs) reaches ERPCraft's records through the Model Context Protocol (#98), served by the ERPCraft server itself.

- **The endpoint is `/mcp` in `erpcraft-server`,** streamable HTTP, and off unless `ERPCRAFT_MCP=on`. Off, the path does not exist.
- **It keeps no state,** like the rest of the server: no protocol sessions and plain JSON answers, so any server may answer any request.
- **An agent has a credential of its own, the agent key** (`kag_…`). It belongs to a user and carries that user's rights, is made and revoked with `erpcraft-admin`, and is read-only unless it was made with leave to write. `/mcp` accepts nothing else, and nothing else accepts it.
- **No second set of rules.** Every tool call becomes one request to the HTTP API's own routes, run inside the server, so permissions, versions, idempotency, rate limits and the audit log are the same code for a person and an agent. An agent shares its user's rate limits.
- **The tools are a fixed set of nine** that work on any record type, instead of some for each record type: a new record type needs no new tool.
- **The server asks for no extra confirmation of a write.** The agent's own program asks its user; the tools say which of them only read and which destroy something, so it can.
- **The history says which key made a change,** beside the user it acted as.
- **No password passes through an agent:** users are not created and passwords not set through `/mcp`, and no tool takes or returns a credential.

### Signing in through an organisation's directory (the user, 2026-12-15)

An organisation that already has a directory should not hand out a second set of passwords. A tenant may name its directory, and its users then sign in with the account they have there (#92). Three kinds, in this order: OpenID Connect (#102: Microsoft Entra ID first, and any provider that follows the standard), LDAP (#103), and SAML 2.0 when someone needs it (#104).

What holds for all three:

- **One provider per tenant,** optional. A tenant that names none keeps email and password as before.
- **A user must already exist in ERPCraft,** added by an administrator. Creating one on first sign-in is a tenant setting added later.
- **Users are matched by the directory's own stable id,** never by email alone: an email can be renamed or given to someone else. The first sign-in stores that id on the user, and only while an administrator has opened linking for that user (7 days unless told otherwise) and the directory's verified email is the user's.
- **Secrets are kept by reference:** the database holds a secret's name, and the server reads the secret from a file of that name.
- **ERPCraft still issues its own session,** the same one a password gives, so the rest of the API is unchanged. A session started through a provider ends after 12 hours at most, so someone removed from the directory is not signed in for long.
- **A tenant may turn password sign-in off** for everyone but its local administrators. There is always at least one of those then, for the day the directory is misconfigured or out of reach.
- **Roles stay in ERPCraft.** Mapping the directory's groups to roles and adding users from it (SCIM) are later issues.
- **Signing out of ERPCraft does not sign out at the provider,** which would end the person's email and other programs too.

With OpenID Connect the person signs in on the provider's own page, in their own browser, and ERPCraft never sees their password:

```mermaid
sequenceDiagram
    autonumber
    participant C as ERPCraft on the person's machine
    participant B as Their browser
    participant S as ERPCraft server
    participant P as Provider
    Note over C: makes a state and a code verifier,<br/>listens on 127.0.0.1
    C->>S: start: tenant, port, state, challenge
    S->>P: published document (kept for an hour)
    Note over S: stores a state, a nonce and<br/>a verifier of its own, for minutes
    S-->>C: address at the provider
    C->>B: opens it
    B->>P: signs in, by the organisation's own rules
    P-->>B: back to the server, with a code
    B->>S: callback: server's state, provider's code
    Note over S: the state is spent, whatever follows
    S->>P: code, client secret, server's verifier
    P-->>S: id token
    Note over S: checks the token in full,<br/>finds the linked user
    S-->>B: on to 127.0.0.1, with a one-time code
    B->>C: client's state, one-time code
    C->>S: finish: one-time code, client's verifier
    S-->>C: ERPCraft's own session
```

- **The provider sends the browser to the server, not to the client.** One address is registered at the provider for everybody, `<public URL>/api/v1/auth/provider/callback`, and the client secret stays on the server.
- **Two proofs of possession (PKCE), one inside the other.** The server proves to the provider that it began the sign-in, and the client proves the same to the server, so a code seen on the way is of no use to anybody else. Every state and code works once.
- **The id token is checked in full, whatever the connection it came over:** signature against the provider's published keys, with four algorithms allowed (RS256, PS256, ES256, ES384) and never `none` or one with a shared secret; issuer, audience, times, nonce.
- **With Microsoft Entra ID the person's id is `oid`,** their id in the directory, and the token must come from the very directory the issuer names. Entra ID never sends `email_verified`. Its optional claim `xms_edov` says whether the email's domain is one its owner has verified, and the email counts only when that claim says yes. A token without the claim links nobody: for an application of one directory, which ERPCraft's is, Entra ID leaves emails of unverified domains in the token, and a guest's email is set in their own organisation. The email counts only for a first sign-in, while an administrator has opened linking for that user; afterwards only `oid` counts.
- **What goes wrong is one word for the client** (refused, not linked, expired, unavailable) and a cause in the server's log, with the request id. The provider's own text is never passed on.
- **The signature checks are `ring`'s,** which the server already links, behind a small back end of our own for the `jsonwebtoken` library. Its ready-made back ends bring either the `rsa` crate, which has an open advisory, or a C build.
- **The provider's signatures rest on RSA or elliptic curves,** which the next section counts as exposed to a large quantum computer; providers offer nothing else yet. A recorded token is of no use later (it is good for minutes, for one sign-in), so what is at stake is a forgery made on the day, not today's traffic.
- **Only programs that can listen on the person's own machine can sign in this way now;** a client that runs in a browser comes later.

With LDAP (#103: Active Directory first, then OpenLDAP, FreeIPA and 389 Directory Server) the person types their directory user name and password into ERPCraft's own sign-in screen, and the server checks them at the directory:

```mermaid
sequenceDiagram
    autonumber
    participant C as ERPCraft on the person's machine
    participant S as ERPCraft server
    participant D as Postgres
    participant L as Directory
    C->>S: tenant, user name, password
    Note over S: the password is a secret from here on,<br/>never logged
    S->>D: begin: the name's lock, the limits,<br/>a row under way, commit
    S->>L: service account finds the entry (LDAPS or StartTLS)
    S->>L: binds as the entry with the password,<br/>on a connection of its own
    L-->>S: yes, with the stable id and the mail
    S->>D: finish: the row taken; the user found by the id,<br/>the settings compared under the locks; session
    S-->>C: ERPCraft's own session
    Note over C,S: at each refresh
    C->>S: refresh token
    S->>D: the token checked; a directory session?
    S->>L: is the account still open?
    S-->>C: a new pair, or refused when it closed
```

- **One provider per tenant still:** either OpenID Connect or a directory. A directory's issuer is `ldap:` and its base DN in lower case; it ties the account links to that directory as an OpenID Connect issuer does, so another base or another kind removes the links and ends their sessions, while other servers, another service account or another CA keep them.
- **Encrypted only:** LDAPS, or StartTLS before anything else is sent. There is no setting for a plain connection or for skipping the certificate check; a directory's own CA can be given as a file, and is then the only one trusted for it.
- **The person is matched by the directory's stable id** (`objectGUID`, `entryUUID`, `ipaUniqueID`, `nsUniqueId`), and their email counts only for the first link, under the same rules as OpenID Connect's. An entry with exactly one mail has an email; with none or several, none.
- **The directory is asked between two short transactions, never inside one.** The first takes the name's lock, checks the limits and writes a row that counts as a failure while the directory is asked; the second takes that row and records what the directory said. Parallel guesses therefore can't all pass the limit before the first is recorded, and no lock is held for the seconds a directory may take. Whatever was true before the directory was asked is looked at again under the user's and the provider's locks in the second: the user is enabled, and the directory's settings are the ones it was asked with. A change of the directory also takes the rows under way, so one that was changed and changed back refuses them too.
- **A password is guessed here, so the limits apply,** under the name typed (trimmed, lower case, `DOMAIN\name` read as `name`), which shares the key of the same email typed at the password form. A refusal by the directory counts as a failure; so does a right password whose account goes with no ERPCraft user, so it can't be tried without end. A directory that is down counts nothing and locks nobody out.
- **Every refusal reads like a wrong password:** a wrong or empty password, an unknown or ambiguous name, a closed account, a disabled ERPCraft user, an unknown tenant. The reason is in the log, never the name.
- **A refresh asks the directory first** whether the account is still open, since there is no password to check: a person disabled, expired, locked or removed there loses their session within an access token's lifetime. What a directory tells only the person signing in (FreeIPA's lock-out after wrong passwords, 389 DS's expiry by policy) is not seen at a refresh; disabling the account is. While the directory can't be asked, refreshes go on and the server logs a warning; the session still ends at its 12 hours.
- **At most 32 sign-ins and 32 refreshes ask directories at a time per server.** One more sign-in is refused at once as unavailable, so a flood of guesses ties up neither the server nor the directory; one more refresh is refused as too many requests, to be tried again in a second, and never goes on unchecked. Each has its own places, so guesses, which anybody may send, can't keep an open session from being checked.
- **No referral is ever followed,** and a search that finds two entries refuses the sign-in.

Money is **never** floating point. In the kernel: integers in the currency's smallest unit (`i128`, a scale table per currency: USD 2, JPY 0, rates with their own scale). In Postgres: `NUMERIC` or `BIGINT` minor units. Every rounding is explicit and named.

### Tenant isolation in Postgres (2026-12-16)

Every query already names its tenant, but one query that forgets is enough to show one tenant's books to another. Postgres now keeps tenants apart too (#21), so a missing `WHERE tenant_id = …` returns nothing instead of every tenant's rows.

- **What it is:** row-level security on `tenants` and on every table with a `tenant_id`, with one policy, `tenant_isolation`: a row is visible and writable only when its tenant is the transaction's, `current_tenant_id()`, read from the setting `erpcraft.tenant_id`. The server sets it at the start of every transaction, for that transaction only, so a pooled connection carries nothing into the next request. With no tenant set, the application sees no row and can write none.
- **What it protects from:** a query in the server that leaves out its tenant or names the wrong one, in reads and in writes (an insert or a move into another tenant is refused, an update or delete of another tenant's row touches nothing), and a `SECURITY DEFINER` function called for another tenant: each one the application may call checks the tenant first (`require_tenant`).
- **What it does not protect from:** a server that sets the wrong tenant for a request, since the database trusts the setting the server gives it (who the caller is stays the server's job, checked from the token); anyone who can run any SQL they like as the application role, since they could set the tenant themselves (what to do about it: [Setting up ERPCraft](setup.md), step 12); anyone who runs as the owner or a superuser (a server connected as one is never ready: `/readyz` refuses it); and rows that refer to each other across tenants, which the composite foreign keys already prevent.
- **The owner is exempt** (security is enabled, not forced): migrations, triggers and the set-up program work across tenants by design, and forcing the policy on the owner would mean setting a tenant inside every trigger and migration for no protection, as the owner can turn security off anyway.
- **Work that spans tenants goes through a few named functions,** each refusing while a tenant is set, so a request's transaction can never use them: the change feed's reads, the attachment sweep's queue and the clean-up of directory sign-ins left unfinished. Three more work across tenants and do not refuse: finding a tenant's id by its name, before the tenant is known, which answers a name with its id and nothing else, and the two older clean-up functions (`api_delete_expired_idempotency_keys` and `api_delete_old_rate_limit_windows`), which delete only what has expired, of every tenant. A new `SECURITY DEFINER` function the application may call must take the guard or be added to that list; the migration's closing check and the tests fail otherwise.
- **The cost:** a request that was a single statement now begins a transaction and sets the tenant first, a few extra round trips to Postgres (measured on 2026-12-16: 23 instead of 19 to read one record, 22 instead of 19 for a list; about 0.3 to 0.4 ms more at the median with Postgres on the same machine; with Postgres on another machine, three or four network round trips more), and each policy adds a tenant comparison to every query, mostly one the query already made.

### Two-factor sign-in (2026-12-16)

A stolen or guessed password should not be enough. A user may turn on two-factor sign-in with an authenticator app (TOTP, RFC 6238); from then on a password, or a directory's password, starts no session without a code (part of #23).

- **What it protects from:** a stolen, guessed or reused password, at the password form and at the directory sign-in. **What it does not:** someone with the server's database login ([Setting up ERPCraft](setup.md), step 12), API keys and agent keys (they are no password), and sign-in through an OpenID Connect provider, where the provider's own rules apply.
- **No half-signed-in state.** A right password and no code is refused with `SECOND_FACTOR_REQUIRED`, and the client sends the whole sign-in again with the code, so a sign-in stays one transaction and there is no challenge token to steal or expire. A wrong password answers exactly as before: nothing about the factor is read until the password is right.
- **The secret is never stored.** The database keeps a random 32-byte salt; the secret is derived from it, the tenant and the user under a 32-byte key the servers keep in a file (`two-factor-key` in `ERPCRAFT_SECRETS_DIR`, the same on every server). A copy of the database alone gives no secret. The row keeps the key's id too, so a server with another key, or none, answers that codes can't be checked now (and records nothing against the person) instead of calling every code wrong; recovery codes still work then.
- **Codes:** HMAC-SHA1 (what authenticator apps take; SHA-1's collisions do not weaken HMAC), six digits, 30 seconds, the step before and the one after taken too, compared in constant time. A step works once: the last step taken only goes up, so one code starts at most one session, even from two sign-ins at once. Ten recovery codes of 80 random bits each, shown once, stored as their SHA-256, each working once.
- **Limits:** a wrong code counts as a failure for the account and address limits, as a wrong password does; on top, 10 wrong codes for one user within 24 hours refuse further codes from the app until the oldest leaves the window, and no success clears them, so slow guessing can't go on for ever. Recovery codes are still taken then. An attempt that stopped for want of a code is neither a failure nor a success.
- **Postgres is the last line:** every session says which factor started it, and a trigger refuses a password or directory session without one for a user whose factor is on, so an old server left running, or a path that forgot to ask, fails instead of skipping the code.
- **Turning it on** needs the password the user signs in with and a code from the app, so a stolen session alone can't lock them out, and ends the user's other sessions. The password is ERPCraft's own, or, for someone who signs in through the directory, the one of the directory account they are linked to, which the directory checks under a sign-in's limits. Someone who signs in only through an OpenID Connect provider gives none: no code is ever asked for there. A set-up must be confirmed within 15 minutes, and wrong codes there are recorded and limited as at sign-in. New recovery codes and turning it off need a valid code. A password reset leaves the factor on. **Someone who lost everything** is reset by an operator with `erpcraft-admin user reset-two-factor`, which also ends their sessions; there is no route for it, since whoever may write users may set passwords already.
- **The desktop asks for the code at sign-in** (2026-12-18): after `SECOND_FACTOR_REQUIRED` the sign-in form shows one field for the code from the app or a recovery code and sends the whole sign-in again with it, keeping a copy of the password only while it asks; a wrong code stays on that step, Cancel goes back to the password. An OpenID Connect sign-in never gets there.
- **The desktop has a screen for it** (2026-12-18): opened from the home screen, it shows whether the factor is on, sets it up (asking for the current password, none for someone who signs in through a provider), shows the secret and its `otpauth://` address read-only to copy into the app, turns the factor on with the app's first code and shows the recovery codes once, makes new recovery codes and turns the factor off, each with a code. The server's `/api/v1/two-factor` routes remain for other clients. A change whose answer was lost is never sent again, since a code works once: its outcome is reported as not known. Since 2026-12-18 the set-up also draws the `otpauth://` address as a QR code (level M, black on white in both themes) for the app to scan; the secret and the address stay shown as text to type or paste. The snapshot marks the field `scannable` and the views draw the code with the `qrcode` crate, so the screen model stays free of drawing.
- **A tenant may require it** (2026-12-18): of nobody (the default), its administrators (users with the System Manager role) or everyone, stored on the tenant's own row (`tenants.require_two_factor`) and set only with `erpcraft-admin two-factor-sign-in require`, with a security event; there is no route to change it. A person it covers whose factor is off still signs in with their password, but their session is good for the five `/api/v1/two-factor` routes alone: every other route behind the record gate answers `403 SECOND_FACTOR_SETUP_REQUIRED`, and the change feed refuses them too; signing out and refreshing are not behind that gate. It is read with the access token on every request, so sessions older than the rule are held to it. While covered they can't turn the factor off (`409`), checked under the tenant's row lock that the operator's change of the rule waits for. Someone who signs in only through an OpenID Connect provider is not covered (no code is asked there), nor are API keys and agent keys. The status says `is_required`.
- **The desktop takes people there** (2026-12-18): when the server answers `SECOND_FACTOR_SETUP_REQUIRED`, the desktop opens the two-factor screen by itself on top of the screen that asked (right after sign-in, in place of an empty home), which says the organisation requires it, holds Back until the factor is on, and then sends the person back to a screen that loads again. While required and on, it offers no Turn off. The desktop runs no change feed yet, so there is no feed to bring back. WebAuthn and passkeys are not planned yet.
- **The client is told which proof and which set-up** (2026-12-18, #119): the status names the proof a set-up needs (`setup_proof`: `password` for ERPCraft's own, `directory` for the directory's with its user name, `none`), by the same rule as the set-up and read in the status's transaction, so the desktop labels and limits the password field by what the server will check rather than guessing from the way the person signed in; a status from an older server leaves the field out of `setup_proof` and the desktop guesses as before. Someone the status asks for the directory's password who did not sign in through the directory is told to sign in that way first, since the screen has no directory user name to send. Each set-up gets a random id (`two_factor_secrets.setup_id`, a `uuid` made by Postgres, so no new dependency); the set-up answer carries it and the confirm may send it back. A confirm naming a set-up that is not the one waiting (replaced by a set-up begun in another window or on another device, which may since have been finished) is refused with `CONFLICT` and a detail on `setup_id` before the code is checked, so no code step or limit is spent and the newer set-up still confirms with the same code; a confirm naming a set-up that is already on is a plain `CONFLICT` with no such detail; the desktop then reads the status and says whether the factor is now on (the other set-up was finished) or still off. A confirm without an id, from an older client, confirms the waiting set-up as before; a set-up begun before the column existed has no id and confirms only without one.

## Post-quantum authentication (proposed 2026-12-11, at the user's request)

An ERP's books are kept for seven years and more, and a recording of today's network traffic can be decrypted later by whoever gets a large quantum computer ("harvest now, decrypt later"). So sign-in and everything that carries a credential must not rest on RSA or elliptic curves alone. This section says what is already safe, what is exposed, and the order to close it in. It is a proposal until the user confirms it; nothing here is built yet.

### What is already safe

Quantum computers break public-key cryptography (RSA, Diffie-Hellman, elliptic curves) with Shor's algorithm. Against symmetric ciphers and hashes they only halve the security level (Grover's algorithm), so 256-bit secrets and hashes stay strong. `erpcraft-auth` uses no public-key cryptography of its own:

| Part | What it uses | Post-quantum standing |
|---|---|---|
| Passwords | argon2id, 16-byte salt | Safe: a memory-hard hash; a quantum computer gains little on a guessing attack |
| Access tokens, refresh tokens, API keys | 32 random bytes from the operating system, stored as SHA-256 | Safe: 256-bit secrets, and no signature to forge. This is one more reason tokens stay opaque and are not JWTs |
| Attachments' content key | SHA-256 | Safe. The HTTP API's idempotency request hash ([#13](https://github.com/lipian-labs/erpcraft/issues/13), not merged yet) is proposed as SHA-256 too |

### What is exposed

| Part | Why it is exposed | When it matters |
|---|---|---|
| TLS key exchange between clients and the server, between servers, and to Postgres and object storage | Classical key exchange (X25519, P-256) can be recorded today and broken later, which reveals every password and token that crossed the wire, and the data | Now: this is the harvest-now-decrypt-later case |
| TLS certificates (the server's identity) | RSA and ECDSA signatures can be forged once such a computer exists, but not retroactively | Later: only from the day a quantum computer can attack a live connection |
| Passkeys (WebAuthn), when added | Authenticators sign with ECDSA or Ed25519 today | Later, and it follows the authenticators: the standard has to carry a post-quantum algorithm first |
| Single sign-on (OIDC, SAML), when added | The identity provider signs its tokens with RSA or ECDSA | Later, and it follows the provider |
| Anything ERPCraft signs itself: release artifacts and update feeds, the ledger's hash chain if it is ever signed, signed exports, e-invoices | A forged signature on a release or on the books | Before the first thing is signed: choose the algorithm then, not after |
| Backups and replication to the off-site server | The same recording risk as TLS when a public-key step wraps the data key | Now, for any backup that leaves the building |

### Decisions proposed

- **Hybrid key exchange offered on every TLS connection ERPCraft makes or accepts, and used wherever the other end supports it.** The server offers `X25519MLKEM768` (X25519 together with ML-KEM-768, FIPS 203) first and still accepts classical groups, so an old client keeps working and a new one is safe against recording. What is left: a connection from a client that only knows classical groups can still be recorded and broken later. ERPCraft's own clients always offer the hybrid group, the server logs which group each connection negotiated so an administrator can see who is left, and a setting refuses classical-only connections once nobody is. Hybrid, not ML-KEM alone: if either half holds, the session holds. Checked in a test that reads the negotiated group, and stated in the installation manual for the reverse proxy if one terminates TLS.
- **The same for the database and storage links.** Postgres, replication between the three servers, and object storage connections use TLS 1.3 with a hybrid group where both ends support it; the manual names the minimum versions, and the readiness check can report the negotiated group.
- **One TLS stack that can do it.** The workspace's HTTP clients use the operating system's TLS today (`native-tls`; the choice is still open in [#27](https://github.com/lipian-labs/erpcraft/issues/27)), whose post-quantum support differs by platform. Decide in the issue for this work whether the server and the client crate move to `rustls` with a provider that has ML-KEM, or stay native and document each platform's minimum. No hand-written cryptography either way, and nothing that `cargo deny` refuses.
- **Tokens stay opaque, 256 bits, hashed with SHA-256.** No signed tokens, so there is no signing key to migrate. If a signed token is ever needed (a station working offline), it is signed with ML-DSA (FIPS 204), alone or in a hybrid with Ed25519.
- **Whatever ERPCraft signs is signed with a post-quantum signature from its first release:** ML-DSA (FIPS 204) by default, SLH-DSA (FIPS 205) where a hash-based scheme with larger signatures is worth its conservative assumptions (release signing), each alongside a classical signature while tools still expect one.
- **Passkeys and single sign-on are added through the standards and follow them.** They are a second factor or a convenience on top of a session that runs over hybrid TLS wherever the client supports it; a classical-only client's passkey or single sign-on session carries the same recording risk as the rest of its traffic, until the setting above refuses such clients. The plan for each names the day its standard carries a post-quantum algorithm as the day to switch it on.
- **Crypto agility is a rule:** every stored secret, hash and signature records which algorithm made it (passwords already do, as PHC strings; tokens do not yet: their prefix names the kind of token, not the hash, and the stored digest is a bare SHA-256, so token hashes get an algorithm marker before a second hash is ever introduced), algorithms are named in one place per crate, and raising one is a migration that reads both for a while, never a rewrite.
- **Parameters:** ML-KEM-768 and ML-DSA-65 by default (NIST category 3), the 1024 and 87 sets where a customer's rules ask for category 5 (CNSA 2.0).

### Order of work

| Step | What | When |
|---|---|---|
| 1 | Write down the inventory above as a test list: every place a key is exchanged or a signature made, with its algorithm | With the server's TLS set-up, in Phase 1 |
| 2 | Hybrid key exchange on the API (server and `erpcraft-client`), with the test that reads the negotiated group | Phase 1, after the HTTP API ([#13](https://github.com/lipian-labs/erpcraft/issues/13)) |
| 3 | Hybrid TLS to Postgres, between servers and to object storage; encrypted backups whose key wrapping is hybrid | With the three-server deployment ([#22](https://github.com/lipian-labs/erpcraft/issues/22)) |
| 4 | Post-quantum signatures on release artifacts and the software bill of materials | Phase 12, with the first release |
| 5 | Passkeys and single sign-on, each switched to a post-quantum algorithm when its standard has one | When those features are built |
| 6 | Post-quantum certificates for the server's identity | When public certificate authorities issue them |

Standards followed: NIST FIPS 203 (ML-KEM), FIPS 204 (ML-DSA), FIPS 205 (SLH-DSA), NIST IR 8547 (the transition away from RSA and elliptic curves), and the IETF's hybrid key exchange for TLS 1.3. Versions of libraries, Postgres and OpenSSL that carry these are checked when each step is built, not assumed here.

## How we prove the books are right

Five layers. Each catches what the one above it cannot. Proofs cover the **kernel and the model**. They do not prove that the UI is right, that a tax rate matches the law or that the user entered the right numbers, and we never claim they do.

### 1. The model, proven in Lean 4 (`erpcraft-spec`)

A small mathematical model of the books: accounts, postings, journals, the ledger as a sequence of journals, balances as sums. Theorems proven in Lean (machine-checked, no `sorry` allowed in CI):

| Theorem | In plain words |
|---|---|
| Journal balance | Every posted journal's debits equal its credits, per currency |
| Trial balance | The sum of all account balances is always zero |
| Accounting equation | Assets = Liabilities + Equity (+ Income − Expenses before close) after any sequence of postings |
| Order independence | Balances don't depend on the order journals were posted in |
| Reversal | A journal plus its reversal changes no balance |
| Period close | Closing moves income and expense into retained earnings and keeps the trial balance at zero; a closed period's balances never change afterwards |
| Allocation | Splitting an amount by weights (freight across lines, tax across items, cost across jobs) gives parts that add up to exactly the total, each within one smallest unit of its exact share |
| Currency revaluation | Revaluation entries balance; realised + unrealised gain matches the rate change |
| Stock conservation (FIFO and moving average) | Quantity in − quantity out = quantity on hand; opening value + receipts = cost of goods sold + closing value, to the cent |
| Back-dated repost | Reposting after a back-dated stock entry gives the same result as if it had been entered in order |

### 2. The Rust kernel, proven with Verus (`erpcraft-ledger-kernel`)

Verus checks proofs written beside real Rust code (pre- and post-conditions, loop invariants) with an SMT solver. Each Lean theorem that applies to a kernel function becomes that function's `ensures` clause, with the same name, so the two stay aligned. For example: `post(journal) -> Result<Posted, Unbalanced>` ensures a `Posted` value balances. `allocate(total, weights)` ensures the parts sum to `total`. Every arithmetic step is proven not to overflow.

The kernel is kept small and pure so the proofs stay affordable. Everything else calls it, and nothing writes to the ledger except through it.

### 3. Bounded checking and property tests (Kani, proptest)

- **Kani** (model checker, runs in WSL or CI; no Windows build) for code too fiddly for Verus but with small inputs: money parsing and formatting, currency conversion, numbering series.
- **proptest** across the whole stack: random sequences of real operations (invoices, payments, returns, receipts, back-dated entries, closes) through the server and database. After each, it checks the theorems' statements against the database (trial balance zero, stock conserved).
- **Differential testing against ERPNext:** the same transactions go into a test ERPNext through its API and into ours; the trial balance, stock valuation and aged receivables must match, or the difference is explained in the module's spec. This uses ERPNext as a black-box oracle, which is within rule 1.

### 4. Concurrency, proven with TLA+ (or Quint)

Proofs about one function don't cover two users at once. Models checked with TLC/Apalache: concurrent posting to the same accounts, a period close racing a posting, back-dated stock reposts while new entries arrive, retried and duplicated API calls (every write carries an idempotency key), the Dashboard and station exes working offline and syncing later.

### 5. The database as the last line

Even if application code is wrong, Postgres refuses bad books:
- A deferred constraint trigger: each journal's debits − credits = 0 at commit.
- Ledger tables are insert-only: `UPDATE`/`DELETE` revoked from the app role and blocked by a trigger. Corrections are reversing journals.
- Postings into a closed period are refused.
- Posting runs at `SERIALIZABLE` isolation, with retry.
- Tenants are kept apart by row-level security (2026-12-16, "Tenant isolation in Postgres" above): the application role sees and writes only the rows of the tenant its transaction acts for.
- Numbering series are gap-free (#63): the next number is taken in the same transaction that inserts the record, by a row lock on the counter row (`INSERT ... ON CONFLICT ... DO UPDATE SET current = current + 1 RETURNING current`, keyed by tenant, series and prefix), so a rolled-back transaction gives its number back; some tax authorities require gap-free invoice numbers. The cost, accepted, is that concurrent posters to the same series and prefix wait for each other (or, at `SERIALIZABLE`, one retries). ERPNext's Series table works the same way. The one way to skip numbers is on purpose: an administrator may set a counter forward with `erpcraft-admin series set` (#25), for example to carry on from another system's numbers, with an audit row; no counter is ever set back to a number already given out.
- A hash chain over ledger entries (each entry includes the previous entry's hash) makes tampering visible; auditors can verify it.
- A nightly invariant job recomputes the trial balance and stock values from scratch and raises an alert on any difference.

### CI gates

Any pull request touching `erpcraft-ledger-kernel`, `erpcraft-spec` or a module's posting code must pass: Lean build (no `sorry`), Verus verify, Kani, proptest (longer run nightly), TLC on the concurrency models, `cargo deny`. A failing proof blocks the merge like a failing test.

### Proof reports (the user, 2026-12-09)

The math and the results are written up as documents, so the accountant, auditors and outside users can check what is proven without reading Lean or Rust. Two kinds:

**1. The blueprint: the math, in LaTeX** (`docs/blueprint/`, built with `leanblueprint`, Apache-2.0).
- Each theorem from the table above is stated in mathematical notation, explained in plain words, with the idea of its proof.
- Each statement names the Lean declaration that proves it (`\lean{ERPCraft.journal_balance}`) and the kernel function whose Verus `ensures` clause carries it. A statement is shown as proven only once Lean has checked it.
- A dependency graph shows which theorems rest on which, and which are proven or still open.
- Output: a PDF (for the accountant and auditors) and an HTML site linked to the Lean code.
- CI builds it on every pull request that touches `erpcraft-spec` or `erpcraft-ledger-kernel`, and fails if it names a Lean declaration or kernel function that does not exist. That check catches a renamed or deleted declaration or kernel function, but only proves the names exist: it does not compare a Lean statement with a Verus `ensures` clause, so a changed clause can pass it while saying something different. What keeps the meaning in step is review on every kernel pull request, reading the run report's side-by-side Lean and Verus statements. A stronger check could come later, for example Aeneas extraction of the kernel into Lean, as the "Spec drift" risk below says.

**2. Run reports: the outputs, in Quarto** (`reports/`; Quarto renders notebooks and LaTeX math to PDF and HTML, and keeps sources as plain-text `.qmd` that diffs cleanly in git; Jupyter `.ipynb` notebooks also run in it).
- Every CI and nightly run writes its results as JSON: Lean (theorems checked, no `sorry`), Verus (functions verified), Kani (harnesses run), proptest (cases run, any failures with their shrunk inputs), TLC (states explored per model), and the differential tests against ERPNext (trial balance, stock valuation and aged receivables, ours beside ERPNext's, with every difference and the spec note that explains it).
- Quarto turns those files into a dated report with tables and charts, plus worked examples: an invoice traced to its ledger entries, freight allocated across lines with every cent accounted for, a FIFO valuation step by step.
- Each report is kept as a CI artifact, and the report for a release is attached to the release, so there is a history of what was proven and tested for every version.

## Standards to design for

Outside customers, auditors and banks expect these. The ones in the first table cost almost nothing on day one and a lot to add later.

### Built into the data model from the first table

| Standard | Used for |
|---|---|
| ISO 4217 | Currency codes **and their minor units**: this is the kernel's scale table |
| ISO 8601 + IANA time zones | All dates and times; timestamps stored in UTC, fiscal dates as plain dates in the company's zone |
| ISO 3166-1 / 3166-2 | Countries, and states and provinces (US sales tax is by state and county) |
| ISO 639 + Unicode CLDR | Languages, and number, date and currency formatting per locale; every UI string translatable from the start |
| UN/ECE Recommendation 20 (units) + ISO 80000 | Unit-of-measure codes and conversions (sheet in lb, ft², each; bar in ft) |
| ISO 13616 IBAN, ISO 9362 BIC | Bank accounts outside the US (US: ABA routing numbers) |
| ISO 17442 LEI | Optional legal-entity ID on companies and parties |
| GS1 + barcode ISO/IEC 15417 (Code 128), 16022 (Data Matrix), 18004 (QR) | Item, lot, serial and location labels the Zebra scanners read |

### Exchanged with other systems

| Standard | Used for |
|---|---|
| ISO 20022 (camt.053/054 statements, pain.001 payments) | Bank feeds and payment files. US banks also need NACHA (ACH) and BAI2 statements |
| UBL 2.1 (ISO/IEC 19845), EN 16931, Peppol | E-invoicing: required in the EU and spreading; design the invoice model so it maps one-to-one |
| ISA-95 / IEC 62264 | The split between ERP and shop floor (MES): work orders down, job times and quantities up. Shapes the manufacturing module and station exes |
| ISO 10303 STEP (AP242) | Product and BOM data from CAD other than SolidFab |
| XBRL, OECD SAF-T | Financial statements for filing, and the standard audit file some countries require |

### Supported for customers who are certified

The ERP doesn't make a customer certified, but it must hold the records their auditor asks for.

| Standard | What the suite needs |
|---|---|
| ISO 9001 (quality) | Document control, nonconformance reports, corrective actions (CAPA), supplier ratings, lot and serial traceability from receipt to shipment, gauge calibration records |
| ISO 22400 | Manufacturing KPIs: OEE, utilisation, scrap rate, computed the standard way |
| ISO 55000 (asset management) | The maintenance module: asset register, preventive maintenance, history |
| ISO 45001 (safety), ISO 14001 (environment) | Incident log, inspections, material and waste tracking. Later modules |
| ISO 15489 (records management) | Retention rules per record type: keep ledgers 7+ years, delete personal data when due |
| Accounting rules (not ISO): US GAAP, IFRS, ASC 606 (revenue), ASC 842 (leases) | The accountant's spec for each module names which rule it follows |

### How we build and ship it

| Standard | Why |
|---|---|
| ISO/IEC 27001 + 27701 (security, privacy), SOC 2 | Customers that buy hosted ERP ask for these. Design for them now: roles, audit log, encryption, backups, access reviews. Certify later |
| OWASP ASVS, NIST SSDF | Security checklist for the server and the secure-development process |
| NIST FIPS 203, 204, 205 and NIST IR 8547 (post-quantum cryptography) | Key exchange and signatures that stay safe against a quantum computer: see "Post-quantum authentication" |
| ISO/IEC 5230 (OpenChain) | Licence-compliance process for an open-source release: fits rules 1–3 above |
| ISO/IEC 5962 (SPDX) | A software bill of materials with every release (`cargo cyclonedx` or `cargo sbom`) |
| ISO/IEC 25010 | Quality model for the release checklist (reliability, security, maintainability) |
| WCAG 2.2 (WCAG 2.0 is ISO/IEC 40500) | Accessibility of the web UI; often required in public-sector sales |
| GDPR, CCPA | Personal data in HR and CRM: export, correction and deletion on request, never in logs |

## Modules and order

Each module's "done" includes its spec (what the ported ERPNext code does, in our words, with the accountant's review), its proof obligations from the table above, and a differential test against ERPNext where ERPNext has the same feature.

| Phase | Modules | Proof obligations |
|---|---|---|
| **0. Foundations spike** | Lean + Verus spike: journal balance and allocation proven in both; their blueprint pages and a first run report; Postgres balance trigger; record-type engine prototype; licence, name, repo | Journal balance, allocation |
| **1. Platform** | Record-type engine (`erpcraft-meta`), users, roles, permissions (checked on the server), audit log, numbering series, companies, currencies, attachments, API + WebSocket, Dashboard ERP environment shell | Kani: money parsing and formatting, numbering series |
| **2. Ledger and accounting** | Chart of accounts, journals, general ledger, fiscal years and periods, period close, trial balance, P&L, balance sheet, cash flow | Trial balance, accounting equation, order independence, reversal, period close |
| **3. Payables and receivables** | Suppliers, customers, invoices, payments, credit notes, aging, bank accounts, bank reconciliation, US sales tax | Allocation (tax, discounts), payment matching sums |
| **4. Inventory** | Items, units, warehouses, stock ledger, FIFO and moving-average valuation, serial and batch numbers, stock counts | Stock conservation, back-dated repost |
| **5. Buying and selling** | Quotes, sales orders, purchase orders, receipts, deliveries, price lists, light CRM | Order → invoice → ledger totals match |
| **6. Manufacturing** | Part revisions and engineering changes (PLM, below), BOMs (from SolidFab and Solid Edge parts), routings, workstations, work orders, job cards, nesting results, MRP, job costing | Cost roll-up = sum of material + labour + overhead; WIP clears to finished goods |
| **7. HR and time** | Employees, attendance (time clocks), timesheets, leave, payroll export to a provider | Hours → labour cost allocation sums |
| **8. Multi-currency and assets** | Currency revaluation, fixed assets and depreciation, budgets | Revaluation, depreciation schedule sums to cost − salvage |
| **9. Projects, quality, maintenance, help desk** | As in the 2026-12-04 plan's help-desk section, now our own module | — |
| **10. Web and phone** | Customer/supplier portal, approvals, the phone app on the same API | — |
| **11. First-site cut-over** | Data migration from the old ERP (items, BOMs, open orders), opening balances with the accountant, one parallel period, cut-over | Opening balances = the old system's closing trial balance |
| **12. Release** | Public repository, licence files, DCO, docs site, installers and hosting, the installation manual with the three-server architecture, security review, trademark | — |

Payroll calculation (US tax tables and filings) stays with a provider; we export approved hours. Building it ourselves comes after release, if at all.

### Product lifecycle management, Solid Edge first (the user, 2026-12-16)

ERPNext can build a BOM from a STEP or CSV file, which we port, but it has no part revisions, engineering changes or controlled store for CAD files. ERPCraft gets a PLM module of its own for those. It is designed with Solid Edge first; SolidFab, and other programs through STEP, come later on the same records. The modelling stays in the CAD program. Not started: the work is [#114](https://github.com/lipian-labs/erpcraft/issues/114), for later.

- **Revisions come first.** Their records are designed before the BOMs and work orders of phase 6, because each job records the revision it was built to, and that is hard to add afterwards. Change approvals and file check-out can follow.
- **The Solid Edge link is a separate Windows program or add-in** that uses the API. Solid Edge is automated through COM, which is Windows only, and ERPCraft's crates use no Windows-only APIs.

### Sources beyond ERPNext (the user, 2026-12-10)

ERPNext no longer holds everything a complete suite needs: Frappe moved HR, payment gateways and the web shop into their own repositories, and the help desk, CRM and print designer are separate apps. These are part of the suite and are ported the same way, each under its own licence (header formats in `CLAUDE.md`). Each is checked out next to ERPNext, shallow, at the branch that matches the reference ERPNext (version 16) where the app has one.

| Repository | Checked out at | Licence | What we port | Phase |
|---|---|---|---|---|
| `frappe/hrms` | `../hrms`, `version-16` | GPL-3.0 | Employees' leave, attendance, shifts, expense claims; payroll calculation stays with a provider | 7 |
| `frappe/payments` | `../payments`, `version-16` | MIT | Payment gateway integrations and payment requests | 3 |
| `frappe/crm` | `../crm`, `main` | AGPL-3.0 | Leads, deals and the pipeline, on top of ERPNext's own CRM records | 5 |
| `frappe/helpdesk` | `../helpdesk`, `main` | AGPL-3.0 | Tickets, service levels, the agent and customer views | 9 |
| `frappe/print_designer` | `../print_designer`, `main` | AGPL-3.0 | Print formats laid out visually; needed from the first printed document (invoices, phase 3) | 3 onwards |
| `frappe/webshop` | `../webshop`, `version-16` | GPL-3.0 | Possible: ordering for established customers through the portal | 10, if wanted |

Later, not scheduled: a file drive and a wiki (Frappe Drive and Frappe Wiki as the references), to hold the help documents and to fit the 3-2-1 backup server design. They are separate products on the same platform, after release or when a phase needs them.

Not ported: `bench`, `press` and `frappe_docker` (deployment of the Python stack), `frappe-ui` (their Vue components), the industry apps (education, health, hospitality, non-profit, agriculture), `lending`, `insights`, `lms`, `builder`, and India Compliance.

## What changes in the 2026-12-04 plan

- "We do not write a general ledger" is reversed: we write it, and prove it.
- ERPNext becomes the source we port from and a differential-test oracle. Phase 0 there ("stand up ERPNext, load one real job") is still useful: it shows what a complete suite covers.
- The first site's old ERP is replaced at phase 11. Until then it stays the system of record.
- The help desk becomes our own module (phase 9), ported from Frappe Helpdesk (2026-12-10) instead of adopting it or Zammad, unless we need one sooner.

## Risks

- **Scope.** A complete ERP is years of work. Each phase must be usable on its own (internal use from phase 2–3 onwards) so the project never goes years without paying back.
- **Proof cost.** Proofs slow development. Keep the kernel small; prove the kernel, test the rest. The spike (phase 0) measures the real cost before we commit to the layers above: measured in [What the proofs cost](phase0-proof-cost.md) (about two lines of Verus proof per line of verified code, 2.6 counting the Lean proofs too, and about five minutes per CI run).
- **Spec drift between Lean and Rust.** The Lean model and the Verus `ensures` clauses can drift apart. Same theorem names, and the blueprint names both the Lean declaration and the kernel function for each theorem, checked in CI and reviewed on every kernel pull request. Later, Aeneas (Rust → Lean extraction) could close this gap, once it is mature enough.
- **Accounting knowledge.** Proofs show the rules are applied consistently, not that the rules are right. The accountant reviews each module's spec before it is built.
- **Licence bookkeeping.** A ported file without its GPL-3.0 header and Frappe notice breaks ERPNext's licence. The header rules go in `CONTRIBUTING.md` from day one, and CI checks that every source file has an SPDX header.
- **Porting the architecture.** ERPNext is built on Frappe's dynamic, metadata-driven Python. Translating it line by line would carry that into Rust; port the logic and the rules, and fit them to ERPCraft's typed crates and the proven kernel.
- **Recorded traffic.** Sign-in traffic recorded today can be decrypted once a large quantum computer exists. Hybrid key exchange comes with the HTTP API, before any outside user signs in ("Post-quantum authentication").
- **GPUI in the browser.** GPUI's web platform is young: nightly Rust, a canvas with no accessibility tree yet, upstream calls it showcase only. A spike before phase 10 measures it, and the capability traits keep screens portable meanwhile ("The browser UI").
- **Compliance for outside customers.** Sales tax, e-invoicing and audit trails differ by country and state. Release first for the US, design the tax engine for more.

## Next action

Phase 0, the foundations spike, finished on 2026-12-09 (issue #1); [What the proofs cost](phase0-proof-cost.md) holds its measurements. Phase 1, the platform, started the same day: its tracking issue #9 lists one sub-issue per item (#44, #49, #58–#67) and the order to take them in. First: numeric ids (#49), then tenants and companies (#58) and currencies (#59).
