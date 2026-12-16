# erpcraft-directory

Signing in through an organisation's LDAP directory (#103): Active Directory first, then OpenLDAP, FreeIPA and 389 Directory Server. The person types their directory user name and password in ERPCraft's own sign-in screen; this crate finds their entry with a read-only service account and checks the password by binding as that entry. No database and no web framework: `erpcraft-server` has the route, `erpcraft-auth` decides who may sign in, and `erpcraft-admin sign-in-directory check` calls `DirectoryClient::check`. The whole flow is in `docs/plan.md`, "Signing in through an organisation's directory".

## How it works

Make one `DirectoryClient` (cheap to clone; it keeps no connection between calls). `sign_in(directory, access, credentials)` gives a `DirectoryAccount`: the entry's stable id and its email. `account_state(directory, access, id)` says at a refresh whether the account is still active. `Directory` is the tenant's settings, `Access` the service account's password and the CA certificates, read from the folder of secrets (`erpcraft-secrets`) each time.

**A sign-in, at one server:**

1. Refused before any connection: an empty password (many directories take a bind with no password as anonymous, and succeed), one with a NUL or over 1 KiB, a user name that is empty or longer than 256 characters.
2. A connection, encrypted before anything is sent, bound as the service account.
3. A search below the base for the person: the name is escaped (RFC 4515, `ldap3::ldap_escape`), so `*`, `(`, `)`, `\` and NUL match themselves. At most two entries are read, and a search the server cut short counts as several, since one entry of it may not be the only one; referrals are passed over and never followed. Nobody or two entries refuse the sign-in, after a bind as a DN that cannot exist below the base with the password typed, so an unknown name takes as long as a wrong password.
4. The entry's stable id; an entry without one is refused as misconfigured, before its password is checked.
5. A second connection, never the service account's, bound as the entry with the password typed. The bind decides.
6. After a bind that succeeded, the service account's connection reads the entry again by its stable id, and it must still have the DN that was bound: a DN given to somebody else between the search and the bind would otherwise sign them in as the person found. The email comes from this second read, and so do disabled and expired; "locked" is not, since the attribute can be left over and the bind already said. A value that cannot be read counts as closed.

| Kind | Looks the name up by | Stable id |
|---|---|---|
| `active-directory` | `sAMAccountName` or `userPrincipalName`, `objectCategory=person`, `objectClass=user`; `DOMAIN\name` is taken as `name` | `objectGUID`, 16 bytes written as Microsoft writes a GUID (the first three groups little-endian) |
| `openldap` | `uid`, `objectClass=person` | `entryUUID` |
| `freeipa` | `uid`, `objectClass=person` | `ipaUniqueID` |
| `389ds` | `uid`, `objectClass=person` | `nsUniqueId` |

| Kind | Disabled | Expired | Locked |
|---|---|---|---|
| Active Directory | `userAccountControl` bit 0x2 | `accountExpires` in the past (100 ns since 1601; 0 and the largest value are never) | `msDS-User-Account-Control-Computed` bit 0x10, asked for by name |
| OpenLDAP | `pwdAccountLockedTime` = `000001010000Z` | `pwdEndTime` in the past | any other `pwdAccountLockedTime` |
| FreeIPA | `nsAccountLock` true | `krbPrincipalExpiration` in the past | not said: only the bind knows |
| 389 DS | `nsAccountLock` true | not said: only the bind knows | `accountUnlockTime` in the future, or `19700101000000Z` (locked until an administrator unlocks it) |

An absent attribute says "no", except `userAccountControl` and the computed one, which Active Directory always has: without them the service account may not read them, and the account counts as closed. Several values, or one that cannot be read, count as closed too.

What a kind does not say (`StateAnswer::NotSaid`) closes nothing at a refresh, so a FreeIPA account locked out by wrong passwords, or a 389 DS one expired by policy, keeps an open session until it ends by itself: the counters and policies behind them are not for an ordinary service account to read (tried against FreeIPA 4.13.4 and 389 DS in containers on 2026-12-15: neither the failure counter nor the account policy plug-in's settings are sent to one). Disabling the account is seen. `check` says so for each.

An attribute the service account may not read looks absent, and so like a "no". 389 DS and FreeIPA say which those are when asked with their "get effective rights" control (`src/rights.rs`), and `check` then says the answer could not be read instead of "no". A sign-in or a refresh does not ask: the bind refuses a closed account anyway, and a directory that hides only the lock-out would otherwise let nobody refresh.

FreeIPA accepts the bind of a person who must change their password, unless its policy limits such logins, so they can sign in to ERPCraft before they have changed it.

The email is the entry's one `mail` value; with none or several it has none.

**Servers are tried in order.** A connection or TLS failure, a time limit, a missing base, `busy` (51) or `unavailable` (52) go on to the next server. An answer about the person's credentials is final, and so is a refusal of the service account or an entry without a stable id: every server of the directory would say the same, and each bind that fails counts towards a lock-out. When every server failed, the error is `Misconfigured` only if none was merely out of reach, slow or busy; otherwise `Unavailable`.

**Errors** are typed. `DirectoryError::Refused` is anything the person did or cannot know (the server answers "wrong user name or password" to all of it; `Refusal` says which, for the log). `Unavailable` and `Misconfigured` carry each server's `Problem`. No text holds a password, the name typed, a person's DN or an id, nor any text the directory sent: Active Directory's diagnostic text is read for its reason code (`data 775` is locked) and dropped. `DirectoryAccount`, `Access` and `UserLookup` hide what is personal or secret in `Debug`.

**The time** comes from a `Clock`: the system's, or a fixed `UnixTime` a test sets (`DirectoryClient::with_clock`). Without a readable clock every time counts as unreadable, so the account counts as closed.

## What ldap3 does, read from its source (0.12.1)

The crate is `ldap3` without its default features, with `tls-native`: the platform's TLS (`native-tls`: SChannel on Windows, OpenSSL on Linux), as the rest of the workspace has it.

- **Our certificates only.** `LdapConnSettings::set_connector` takes a `native_tls::TlsConnector`, and ldap3 uses it as it is. `src/tls.rs` builds it: each PEM certificate of the directory's CA (`Certificate::stack_from_pem`) added with `add_root_certificate`, then `disable_built_in_roots(true)`, so the system's roots are not trusted for this directory; TLS 1.2 at least. Without CA certificates the system's roots are used. Nothing here calls `danger_accept_invalid_certs` or `set_no_tls_verify`, and no setting can.
- **The host name is checked.** ldap3 passes the URL's host to `TlsConnector::connect`, and native-tls checks the certificate against it (we never call `danger_accept_invalid_hostnames`). Servers are DNS names or IPv4 addresses (`src/server.rs`); a test connects to the fake by `127.0.0.1` with a certificate for `localhost` and is refused.
- **StartTLS** is the first request on an `ldap://` connection when `set_starttls(true)`: ldap3 sends the extended operation, returns its result as an error unless it is a success, and only then starts TLS on the same socket. Nothing else is sent in plain. A server that says yes and stays plain fails the handshake (tested).
- **Time limits.** `set_conn_timeout` wraps the whole of connecting: TCP, StartTLS and the TLS handshake. `Ldap::with_timeout` limits the next operation only, and for a search the limit starts again with each entry the server sends, so a server that trickles entries could keep a search going for ever. So each server's try is also wrapped in tokio's `timeout_at` against the call's deadline (15 s in all). Search options also carry a server-side time limit (5 s) and a size limit (2), which a server may ignore; at most two entries are read whatever it sends.
- **The connection task.** `LdapConnAsync::drive` must run as a task of its own. It ends when every `Ldap` handle is dropped, but not while it is stuck writing to a server that does not read; `Connection` keeps its `JoinHandle` and aborts it when dropped.
- **Result codes** come back as `LdapResult { rc, text, refs, .. }` from `simple_bind`, and from a search's `finish()`; ldap3 does not turn them into errors (only StartTLS's). `src/code.rs` says what each means.
- **Referrals.** A search result reference (protocol tag 19) comes through `SearchStream::next` like an entry; `ResultEntry::is_ref` tells them apart. They are passed over (at most 64) and never followed; a `referral` result code (10) is a `Problem::Referral`. Active Directory sends such references for its application partitions with ordinary searches, so the fake does too.
- **Binary attributes.** `SearchEntry::construct` puts values that are not UTF-8 in `bin_attrs` and panics on an entry it cannot read. This crate reads the entry's BER itself (`src/entry.rs`, through `ldap3::asn1`), keeping every value as bytes, so `objectGUID` and a text attribute are read the same way and nothing panics.
- **Panics.** ldap3 panics on some answers it cannot read: in the connection task (an unknown protocol tag; a malformed message), which only ends that task, and in the caller's task (a result whose diagnostic text is not UTF-8). Each server's try runs under `catch_unwind`, so such a server's answer is `Problem::NotUnderstood` and the request goes on (tested). ldap3 also reads whatever length a message claims, so a hostile server could make it allocate; the server is the organisation's own, reached over TLS with its CA.

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | The public names |
| `src/client.rs` | `DirectoryClient`, `Limits`, and what is refused before any connection |
| `src/attempt.rs` | A sign-in and a state read at one server, and the servers tried in turn |
| `src/check.rs` | `CheckReport`: every server tried, and one person looked up |
| `src/connection.rs` | One connection through ldap3: open, bind, search, and the task aborted when dropped |
| `src/tls.rs` | The TLS connector: the directory's CA only, or the system's |
| `src/entry.rs` | A search result entry read from its BER, every value as bytes |
| `src/filter.rs` | The filters, the escaping, the attributes asked for, `DOMAIN\name` |
| `src/id.rs` | The stable id as text and back (GUID order both ways) |
| `src/state.rs` | Disabled, expired and locked from the attributes, by kind |
| `src/code.rs` | What a result code means, and Active Directory's reason codes |
| `src/rights.rs` | What the service account may read, as 389 DS and FreeIPA say it |
| `src/server.rs` | `host[:port]` to the URL ldap3 connects to |
| `src/time.rs` | `UnixTime`, `Clock`, GeneralizedTime and Active Directory's times |
| `src/kind.rs` | `DirectoryKind`, `Security` and their words |
| `src/settings.rs` | `Directory`, `Access`, `Credentials` |
| `src/account.rs` | `DirectoryAccount`, `AccountState`, `Ended` |
| `src/error.rs` | `DirectoryError`, `Refusal`, `Problem`, `Failures` |
| `tests/sign_in.rs` | Signing in, and each way it is refused or fails |
| `tests/account_state.rs` | The state at a refresh |
| `tests/check.rs` | What `check` says |
| `tests/ds389.rs` | What differs in 389 DS: its id, its states, and an attribute the service account may not read |
| `tests/support/mod.rs` | The settings for a fake, and clients with short limits |
| `tests/common/` | The fake directory; `erpcraft-server`'s and `erpcraft-admin`'s tests include it |

## The fake directory

`tests/common/` speaks enough LDAP over loopback for the client: simple binds, searches (equality, presence, and, or, not), StartTLS and LDAPS on one port, with a CA made when it starts (an elliptic curve key, so no two fakes share one) and a certificate for `localhost` over a fixed RSA key (`rsa_key.rs`, the made-up OpenID Connect provider's key as PEM; Windows' TLS takes an RSA server key most readily). It plays Active Directory, OpenLDAP or 389 DS (`FakeKind`) with the entries a test puts there (`FakeEntry`, `FakeState`), and records the DNs bound as (never a password), each request with whether it came in plain or over TLS, and each filter written back as text. `start_plain` has no TLS and refuses StartTLS; `start_plain_lying` says yes to StartTLS and stays plain; `set_silent`, `set_busy`, `set_garbled` and `set_size_limit` change how it answers; `hide` keeps an attribute from the service account, and `refuse_service` refuses its password; `replace_before_next_bind` gives an entry's place to another just before the next person's bind; `stop` closes the port. Its module comment lists the dev-dependencies a crate that includes it needs.

## Decisions

- **`ldap3` 0.12.1 (MIT or Apache-2.0)** with `tls-native`, the platform's TLS as everywhere else in the workspace. The only maintained async LDAP client for Rust.
- **The service account's refusal is final**, at a sign-in, a refresh and a `check` (which reports the servers after it as `NotTried`, and looks the person up at the first server that works, before any later one can refuse). Trying it at every server would count towards its lock-out once for each.
- **389 DS's `accountUnlockTime` of `19700101000000Z` counts as locked:** 389 DS writes it for an account locked until an administrator unlocks it, and it is not "in the future".
- **No IPv6 literal as a server:** a certificate is checked against the name the URL gives, and directories are named by DNS.

## Running the tests

`cargo test -p erpcraft-directory`. They need no database and no network but this machine's own; the fake directory listens on loopback on ports the system picks.
