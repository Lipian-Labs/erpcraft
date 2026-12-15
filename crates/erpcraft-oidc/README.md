# erpcraft-oidc

Signing in through an organisation's OpenID Connect provider (#102): the provider's published document and keys, the address to send the browser to, the exchange of the provider's code, and the id token checked in full. Microsoft Entra ID first, and any provider that follows the standard. No database and no web framework: `erpcraft-server` has the routes, and `erpcraft-auth` decides who may sign in. The whole flow is in `docs/plan.md`, "Signing in through an organisation's directory".

## How it works

Make one `OidcClient` for the process. `discover(issuer, now)` gives the provider's `ProviderDocument`, whose `authorization_url` is what the browser opens and whose `check_answer_issuer` checks the `iss` a provider may add to its answer (RFC 9207). `redeem(provider, redemption, now)` exchanges the code the provider sent back and gives an `Identity`: the issuer, the person's stable id there, and their email if it is verified. The time is always the caller's; nothing here reads a clock.

**The document** must name exactly the configured issuer, and every address in it must be `https`. Plain `http` is taken only when the issuer itself is on this machine, for tests and for trying things out.

**The id token** is checked in this order, and the first thing wrong refuses it:

| Part | What is asked of it |
|---|---|
| Algorithm | RS256, PS256, ES256 or ES384; never `none`, never one with a shared secret |
| `crit` | Absent: no extension is known here |
| `kid` | Names a published key, whose type, curve, `use` and `alg` fit the token's algorithm |
| Signature | Good, by that key |
| `iss` | The configured issuer, character for character |
| `aud`, `azp` | The application's id is among the audience; `azp` is there when the audience is several, and is the application's id whenever it is there |
| `exp`, `iat`, `nbf` | Not expired, not from the future, with 60 s of leeway; the first two must be there |
| `nonce` | This sign-in's, compared in constant time |
| `sub` | There and usable: at most 255 characters, no control characters |
| `oid`, `tid` | Only with `SubjectSource::Oid`: `oid` is the person's id, and `tid` must be the directory the issuer names |

**The email** counts as verified when `email_verified` is `true`, the boolean. Microsoft Entra ID sends no such claim, so for an issuer that is one directory there (`https://login.microsoftonline.com/<directory id>/v2.0`, and the hosts of its separate clouds) the optional claim `xms_edov` must say that the email's domain is verified. Without it the email does not count: Entra ID takes emails of unverified domains out of its tokens by default, [but not for an application of one directory](https://learn.microsoft.com/graph/applications-authenticationbehaviors), which is how ERPCraft is registered. Even a verified email never decides who somebody is: `erpcraft-auth` uses it once, while an administrator has opened linking for that user, and from then on only the stable id counts.

**Requests** to the provider take 5 s at most, follow no redirect, ignore the environment's proxy variables, and read at most 256 KiB. The document and the keys are kept for an hour. A token that names an unknown key fetches the keys again, at most once a minute for each provider, so made-up tokens can't make the server hammer it. Each fetch is made under a lock, so many sign-ins at once make one; after a fetch that failed the provider is left alone for 10 s.

**Errors** are typed. `OidcError::kind` says what one means for the person: the provider is unreachable, something is set up wrongly, or this sign-in is refused. None holds a token, a code, a secret, a nonce, a verifier or the provider's own text, and the types that hold secrets have no `Debug` or one that hides them.

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | The public names |
| `src/client.rs` | `OidcClient`: `discover` and `redeem`, and what is remembered between them |
| `src/document.rs` | `ProviderDocument`: the published document, and the address for the browser |
| `src/keys.rs` | The published keys, and which may check which algorithm |
| `src/exchange.rs` | The code exchange, with the client secret by HTTP Basic or in the body |
| `src/token/mod.rs` | The id token: what each file holds |
| `src/token/signature.rs` | The header and the signature, through `jsonwebtoken` |
| `src/token/claims.rs` | The claims as sent |
| `src/token/check.rs` | The checks of the claims, and `Identity` |
| `src/token/directory.rs` | What is particular to Microsoft Entra ID |
| `src/crypto.rs` | The signature back end over `ring`, and the PKCE challenge |
| `src/http.rs` | The HTTP client and its limits |
| `src/cache.rs` | The hour's memory of documents and keys |
| `src/address.rs` | Which addresses are used at all; `web_origin` |
| `src/secret.rs` | `ClientSecret` and the id token, wiped when dropped |
| `src/time.rs` | `UnixTime` |
| `src/error.rs` | `OidcError`, `OidcErrorKind`, `TokenRefusal` |
| `tests/token.rs` | Each check of the token failing on its own |
| `tests/provider.rs` | What is sent and remembered, keys that change, and a provider that is down, slow or too talkative |
| `tests/common/` | The made-up provider on loopback, and the keys it signs with; `erpcraft-server`'s tests include it |

## Decisions

- **`jsonwebtoken` 12 (MIT) without either of its back ends.** `rust_crypto` brings the `rsa` crate, which has an open advisory, and `aws_lc_rs` needs a C build. `src/crypto.rs` gives it one over `ring`, which the workspace already builds. The library keeps its back end in one place for the whole process: it is installed with the first `OidcClient`, installing it again is harmless, and a process where somebody else's came first gets `OidcError::SignaturesTaken`. The same reason rules out the `openidconnect` crate.
- **The library checks the signature, this crate the claims.** The library reads the system's clock and passes over claims that are missing.
- **RSA keys of 2048 to 8192 bits,** `ring`'s limits. A provider with smaller keys can't be used.
- **The test provider's elliptic curve keys are made when a test runs.** `ring` makes no RSA keys, so that one is written in `tests/common/rsa_key.rs`; it was made for these tests and protects nothing.

## Running the tests

`cargo test -p erpcraft-oidc`. They need no database and no network but this machine's own.
