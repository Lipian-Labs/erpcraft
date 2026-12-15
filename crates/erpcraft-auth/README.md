# erpcraft-auth

ERPCraft's users and sign-in (#60): argon2id passwords, opaque revocable tokens, API keys, agent keys, and the limits on failed sign-ins. A library the API server (#65) calls; it has no routes. The tables and grants are in `erpcraft-db`'s `migrations/20261213100000_users_and_sign_in.sql`, and the Postgres tests in `erpcraft-db`'s `tests/users_sign_in.rs`; agent keys' are in `migrations/20261224090000_agent_keys.sql` and `tests/agent_keys.rs`, and sign-in through a provider's in `migrations/20261225090000_sign_in_providers.sql` and `tests/sign_in_providers*.rs`.

## How it works

- **Passwords** are hashed with argon2id at OWASP's minimum (19 MiB, 2 iterations, 1 lane; `ARGON2_*` in `src/password/hash.rs`) and stored as PHC strings in `user_passwords`, a table of their own, so a query on users never returns one. A new password needs 12 to 128 characters and nothing else (OWASP ASVS: no composition rules). Sign-in refuses to hash more than 512 bytes, as Frappe does. `Password` and `StoredHash` print nothing in `Debug`, and `Password` is zeroed when dropped.
- **Tokens** are 32 bytes from the operating system (`getrandom`), written as a kind prefix (`kat_` access, `krt_` refresh, `kak_` API key, `kag_` agent key, `kps_` and `kpc_` for a sign-in through a provider) and 64 hex digits, shown to the client once and stored only as their SHA-256. A fast hash is right for 256-bit random secrets; a slow one would only slow every request. No JWTs, so there is no signing key, and every token is revocable.
- **Sessions**: signing in starts a session with an access token (15 minutes) and a refresh token (7 days). A refresh token is spent by its exchange for a new pair; presenting a spent one revokes the whole session (reuse detection, RFC 9700). Tokens are checked against their session and user on every use, so signing out, disabling a user or setting a password revokes them at once without touching the tokens.
- **A sign-in looks again after argon2** (`src/sign_in/recheck.rs`): verifying takes a while with no lock held, and a password reset or a disable committed meanwhile revokes every session but the one about to start. So once the password is accepted, the user's row is taken with a no-op `UPDATE` (a `FOR NO KEY UPDATE` lock), and the attempt is refused with the same `InvalidCredentials`, recorded as a failure, unless the stored hash is byte for byte the one verified and the user is still enabled; no second argon2. `set_password_on` locks the row in the same mode first and `disable_user_on` updates it, so whichever comes second waits: a sign-in that waited sees the new hash or the disabled flag; a writer that waited revokes the new session (one in read committed sees it in its next statement; one in `SERIALIZABLE` or repeatable read, as erpcraft-server's are, fails with a serialization failure on the row the sign-in updated and runs again). A plain `FOR SHARE` would leave that last case open, since a lock alone raises no serialization failure. The step is public as `start_session_if_password_unchanged`, so it is tested against Postgres; it takes a `Transaction`, because in autocommit the lock would end before the session is inserted. A refresh needs no such check: it starts no session, and every token is checked against its session's `revoked_at` and its user's `enabled` on each use, so a pair issued into a session revoked meanwhile is refused at once.
- **API keys** belong to a user, carry a label, and live until revoked; they are refused while their user is disabled.
- **Agent keys** (#98) are what an AI agent signs in with, as a user. They are held to what API keys are (a label, refused once revoked or while the user is disabled; the shared checks are in `src/api_key/check.rs`), and `authenticate_agent_key` also gives the key's id and whether it may write, which is fixed when the key is made. They are a kind of token of their own in a table of their own, so `authenticate` and `authenticate_api_key` refuse one as unknown, and `authenticate_agent_key` refuses any other token. The application role may only read the table: `create_agent_key` and `revoke_agent_key`, and their `_on` forms, work only on a connection acting as the tables' owner, as `erpcraft-admin` does. A label may hold no control character, because the listing prints one key a line.
- **Signing in through a provider** (#102, `src/provider/`): a tenant may have one OpenID Connect provider. This crate keeps the settings (the client secret only by its name), the links and the steps of a sign-in; erpcraft-server talks to the provider and hands over what it verified.
  1. `begin_provider_sign_in` stores the client's challenge, state and port, and gives the server a `state` (`<tenant id>.<token>`, only the token's hash is stored), a nonce and a code verifier for the provider. It is given up after 10 minutes.
  2. `take_provider_sign_in` reads that row and deletes it in one statement when the browser comes back, so a state works once.
  3. `accept_provider_identity` finds the user linked to `(issuer, subject)`, or makes the link, and gives a one-time code that lives 60 seconds. The first link needs three things at once: an administrator has opened linking for the user and the window has not ended, the provider verified an email equal to the user's, and neither the user nor the account has a link. After that the email plays no part.
  4. `finish_provider_sign_in` spends the code, compares the client's verifier with the challenge in constant time, looks at the user again under a row lock, and starts a session that ends 12 hours later: no token of it outlives that, however often it is refreshed.
- **Password sign-in can be turned off** for a tenant with a provider: then only its local administrators may use one. The rule is in `recheck` (`src/sign_in/recheck.rs`) and in the check of one's own current password, which every path that starts a password session goes through, and a refusal reads like any wrong password. Turning it off revokes everybody else's password sessions. The last local administrator who is enabled, has a password and is a System Manager cannot be disabled or taken off the list while it is off (`AuthError::LastLocalAdministrator`): a trigger in Postgres decides, with a lock on the provider's row so two changes at once cannot both pass. Every sign-in share-locks that row after the user's, so a change waits for the sign-ins under way and then revokes what they started.
- **Enabling a user again** (`enable_user`, for the set-up program's `user enable`, #94) sets the flag back and nothing else: the user signs in with the password they had, their API keys work again, and the sessions revoked by the disable stay revoked.
- **Tenants**: every call takes the tenant and every query names it (no row-level security yet, #91). Tokens are found by `(tenant_id, hash)`, so another tenant's token is refused as unknown.
- **Limits** (ported from Frappe's `LoginAttemptTracker`): 5 failures for one email within 15 minutes, counted since its last success, lock it until the oldest leaves the window; 20 failures from one address within 15 minutes make it wait the same way. Every attempt is recorded in `sign_in_attempts`; the rules in `src/limits/rules.rs` are pure functions of the counts and the time. The lockout counts per email typed, whether or not a user has it, so a lock reveals nothing. The current password of users changing their own is checked by `check_current_password`, a transaction of its own shaped as a sign-in with the same lock order: the email's advisory lock, the time read under it, the limits (refused with the error a sign-in gets), argon2. Every refusal, a limit or a wrong password, comes back as a `PendingRefusal` (`PasswordCheck::Refused`) that still holds the transaction (`READ COMMITTED`, set explicitly) and the email's lock. It lends its connection (`connection()`) for the caller's look before it decides, and the caller must `record` it (as the check recorded it before: a wrong password as `failed`, a limit as `refused`, with the time read under the lock, committed) or `withdraw` it (rolled back, nothing recorded) when it knows the refusal was no guess, as erpcraft-server does for a duplicate of a change that committed meanwhile; dropped undecided, it rolls back and records nothing. Sign-in records its refusals as before. A right password records nothing, so only a successful sign-in clears the failures, and returns a `VerifiedPassword` (the hash verified); the caller's write transaction then runs `ensure_password_unchanged_on`, which locks the user's row as the sign-in re-check does and refuses unless the stored hash is still that one, without hashing again.
- **No user enumeration**: a wrong email, a wrong password, a disabled user, and a right password in a tenant that no longer takes it all give `AuthError::InvalidCredentials`, which reads "invalid credentials"; the `CredentialRefusal` inside says which, for the log. An unknown email is checked against a dummy hash, so it takes as long as a known one.
- **Time** comes from a `Clock` read once per call (`SystemClock` in production); tests pass a fake one. Times cross into SQL as microseconds since the epoch, because sqlx is built without `chrono` or `time` here.

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root: documentation and re-exports |
| `src/error.rs` | `AuthError`, and `CredentialRefusal` and `TokenRefusal`, which tell refusals apart behind one public text each |
| `src/ids.rs` | `TenantId`, `UserId`, `ApiKeyId`, `AgentKeyId`, and `Principal` (who a token speaks for) |
| `src/service.rs` | `AuthService` (pool, clock, dummy hash) and what its methods share: blocking hashing, time arithmetic, SQLSTATE and constraint checks |
| `src/clock/mod.rs` | Re-exports `Timestamp`, `Clock`, `SystemClock` |
| `src/clock/timestamp.rs` | `Timestamp`: microseconds since the epoch, with checked arithmetic |
| `src/clock/source.rs` | `Clock` and `SystemClock` |
| `src/password/mod.rs` | Re-exports the password types and functions |
| `src/password/secret.rs` | `Password` (redacted, zeroized) and the policy for a new one (ported from Frappe's `auth.py`, MIT) |
| `src/password/hash.rs` | argon2id hashing and verification, `StoredHash`, the dummy hash |
| `src/token/mod.rs` | Re-exports the token types and lifetimes |
| `src/token/kind.rs` | `TokenKind`, the prefixes, and the lifetimes |
| `src/token/secret.rs` | `IssuedToken` (made from 32 random bytes, shown once) and `TokenHash` (SHA-256, compared in constant time) |
| `src/limits/mod.rs` | Re-exports the limits |
| `src/limits/rules.rs` | `FailureLimit`, the account lockout and address rate limit as pure rules (ported from Frappe's `LoginAttemptTracker`, MIT) |
| `src/user/mod.rs` | Re-exports the user types |
| `src/user/email.rs` | `Email`: trimmed, lower-cased, shaped like an address (ported from Frappe's `user.py`, MIT) |
| `src/user/profile.rs` | `NewUser`, `UserType`, and the shape checks for language and time zone |
| `src/user/field_error.rs` | `UserFieldError`: which field of a new user is refused |
| `src/user/store.rs` | `create_user`, `set_password` (locks the user's row, revokes sessions), `disable_user` (revokes sessions), `enable_user` (the flag only: the old sessions stay revoked), each with an `_on` variant inside the caller's transaction (they take a `Transaction`), and `prepare_password` with the `PreparedPassword` it gives (ported from Frappe's `user.py`, MIT) |
| `src/sign_in/mod.rs` | Re-exports `SignIn` |
| `src/sign_in/flow.rs` | `sign_in`: limits, password check against a real or dummy hash, the re-check, the record, the new session (ported from Frappe's `auth.py`, MIT) |
| `src/sign_in/recheck.rs` | The look a sign-in takes again after argon2, under a row lock: `start_session_if_password_unchanged`, the check `sign_in` runs (the password rule included), and the lock on the user's row that a provider's sign-in takes too |
| `src/sign_in/attempts.rs` | The record of attempts, the advisory lock per email, and the failure counts the limits read |
| `src/sign_in/password_check.rs` | `check_current_password` (the current password of users changing their own, checked as a sign-in checks one, in its own transaction) and its outcome `PasswordCheck`, the proof `VerifiedPassword`, and `ensure_password_unchanged_on`, which ties the write to the proof |
| `src/sign_in/pending.rs` | `PendingRefusal`: a refusal of the current password's check (a wrong password, or a limit) not recorded yet, holding the check's transaction and lock and lending its connection until the caller records or withdraws it (dropped, it rolls back) |
| `src/session/mod.rs` | Re-exports `SessionTokens` and what other modules use |
| `src/session/issue.rs` | Starting a session, with a password or through a provider, and issuing a token pair, never past the session's end |
| `src/session/access.rs` | `authenticate`: an access token's tenant and user |
| `src/session/refresh.rs` | `refresh`: exchanging a refresh token, with reuse detection |
| `src/session/revoke.rs` | `sign_out`, and revoking one session, all of a user's, a tenant's password sessions or its provider sessions |
| `src/session/status.rs` | Whether a stored token may be used at a time: a pure function |
| `src/api_key/mod.rs` | Re-exports `NewApiKey`, and the checks agent keys share |
| `src/api_key/check.rs` | What API keys and agent keys share: the label's length, the hash a presented key is looked up by, when a stored key is refused |
| `src/api_key/store.rs` | `create_api_key`, `revoke_api_key`, `authenticate_api_key` |
| `src/agent_key/mod.rs` | Re-exports the agent key types |
| `src/agent_key/types.rs` | `AgentKey` (id and whether it may write), `AgentKeyOptions`, `NewAgentKey`, `StoredAgentKey`, `RevokedAgentKey`; none holds a hash |
| `src/agent_key/store.rs` | `create_agent_key` and `revoke_agent_key` with their `_on` variants, `list_agent_keys_on`, `authenticate_agent_key` |
| `src/provider/mod.rs` | Re-exports the provider types |
| `src/provider/types.rs` | The settings, `SubjectClaim`, and what the steps of a sign-in take and give, with a `Debug` that shows no secret |
| `src/provider/field_error.rs` | `ProviderFieldError`: which setting of a provider is refused |
| `src/provider/issuer.rs` | The check on an issuer (`https`, or `http` on loopback; not one of Entra's shared ones) the claim it goes with, and a name for a provider nobody named |
| `src/provider/new_provider.rs` | `NewSignInProvider` and the checks on its other settings |
| `src/provider/settings.rs` | `sign_in_provider`, and as the tables' owner `set_sign_in_provider_on`, `remove_sign_in_provider_on`, `set_password_sign_in_on` |
| `src/provider/local_admins.rs` | `add_local_administrator_on`, `remove_local_administrator_on`, `list_local_administrators_on` |
| `src/provider/links.rs` | `open_provider_link_on`, `open_provider_link_for_all_on`, `remove_provider_link_on` |
| `src/provider/lock.rs` | The provider's row share-locked, and `may_use_password`, the password rule |
| `src/provider/pending.rs` | `begin_provider_sign_in` and `take_provider_sign_in` |
| `src/provider/accept.rs` | `accept_provider_identity`: the link found or made, its security event, the one-time code |
| `src/provider/finish.rs` | `finish_provider_sign_in`: the code spent, the user looked at again, the session |

## Decisions

- Tokens are opaque and stored hashed, not JWTs (decided for #60): revocation is a row, and there is no signing key to manage.
- A token is looked up by `(tenant_id, hash)` rather than carrying its tenant: the server knows the tenant from the request before it reads the token, and a token of another tenant is simply not there.
- The application role reads and writes password hashes only through `user_password_hash` and `user_set_password_hash` (`SECURITY DEFINER` functions), one user at a time; it cannot `SELECT` the hash column, so no single query can dump the hashes.
- An agent key is not an API key with a flag: every place that takes an API key would have to check the flag, and one that forgot would let a read-only agent write. As its own kind and table, it is refused everywhere that does not ask for it by name.
- A user is matched to an account at the provider by `(issuer, subject)`, never by email alone: whoever runs the directory can put any email on any account, and an email can pass to somebody new. Another issuer, or another claim, names other accounts, so changing it removes the links and ends the sessions made under the old one.
- A sign-in through a provider is not written to `sign_in_attempts`: there is no password to guess here, and its failures must not lock the user's password out.
- `provider_link_made` is the one security event this crate writes itself: the user's own sign-in makes the link, in this crate's transaction, and erpcraft-audit depends on this crate.
- Failures are counted per tenant, as every query is. One address spraying many tenants is for the server's own rate limiting (#65).
- User writes come in two forms: on the service's own transaction (`create_user`, `set_password`, `disable_user`, `enable_user`) and inside the caller's transaction (`create_user_on`, `set_password_on`, `disable_user_on`, `enable_user_on`, and `ensure_password_unchanged_on`), so erpcraft-server can claim an idempotency key, make the change and write the audit row in one transaction. The `_on` methods take `&mut sqlx::Transaction<'_, Postgres>`, not a bare connection, so the type rules out autocommit, where the account write could commit and the session revocation after it fail (a new password in force with the old sessions alive). A new password is checked and hashed by `prepare_password` before that transaction begins, so a retried transaction does not hash again and no lock is held while argon2 runs.
- Language and time zone are text checked by shape until tenant settings (#92) bring `Locale` and `TimeZone`.
- Left for later: an absolute lifetime for password sessions (one lives as long as it keeps refreshing), rehashing passwords when the argon2 parameters rise, password strength scoring (Frappe uses zxcvbn), two-factor sign-in, and a clean-up job for expired rows (the indexes for it are in place). Sign-ins through a provider and one-time codes need none: writing a new one deletes the tenant's expired ones.
