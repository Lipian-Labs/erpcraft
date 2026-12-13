# erpcraft-desktop

The smallest program that runs ERPCraft's screens on the desktop, for Linux and Windows (`docs/plan.md`, "Platforms"): one window with the views of `erpcraft-ui`, drawn from a fresh `erpcraft-ui-model` `Shell`, whose requests are made by `erpcraft-client`.

## Running it against a local server

A Linux build needs the development packages CI installs; on Debian or Ubuntu:

```sh
sudo apt-get install libfontconfig1-dev libfreetype-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libx11-xcb-dev libxcb1-dev libwayland-dev libssl-dev pkg-config
```

Windows needs nothing more than the Rust toolchain.

Start the server (`crates/erpcraft-server/README.md`; it listens on `127.0.0.1:8080` by default), then:

```sh
cargo run -p erpcraft-desktop -- http://localhost:8080
```

or set `ERPCRAFT_SERVER_URL=http://localhost:8080` and run it with no argument. The argument wins over the variable. Without either, with one that is not valid text (an argument the operating system gives in another encoding), or with a URL that is not `http` or `https`, the program says so on standard error and exits with a non-zero code. `erpcraft-client` takes plain `http` only to this machine (`localhost`, `127.0.0.1`, `[::1]`); any other server needs `https`.

On Linux the window opens on Wayland if `WAYLAND_DISPLAY` is set, else on X11 if `DISPLAY` is. With neither set (or both empty) the program says no display was found and exits with a non-zero code, rather than run with no window shown.

## How it works

- **Start.** `main` reads the server's URL (`src/address.rs`), on Linux checks that `WAYLAND_DISPLAY` or `DISPLAY` names a display server (`src/display.rs`; with neither, GPUI would start headless and open a window that draws nothing), starts a multi-thread tokio runtime, builds the `Client` inside it, and opens the application with the library's default assets and one window of 1024 by 720 logical pixels. Closing the window quits the program. If the window cannot be opened (no display, no graphics device), the application quits at once and the program says why on standard error and exits with a non-zero code.
- **Requests.** `ClientBackend` implements `erpcraft_ui::Backend`, which hands it each whole `Effect` (the request, its number and `retry_of`): each request is spawned on the runtime as one client call (`sign_in`, `sign_out`, `record_types`, `record_type`, `list`, `read_versioned`, `create`, `update`, `delete`, a record by id or name (`RecordRef::Id`, `RecordRef::Name`) with the version it expects (`expecting`, sent as `If-Match`); `read_single_versioned` and `replace_single_expecting` for a single record type's record), and its outcome comes back to GPUI's executor through a one-shot channel. A record read or written comes back with its version, from the answer's `ETag` (`Answer::Record { record, version }`).
- **Failures.** The server's error envelope becomes `Failure::Refused` with its code and message (a write on an old version is refused with `PRECONDITION_FAILED`, a `412`, and changes nothing); a refused or replaced session (`UNAUTHENTICATED` after sign-in, no credentials, a spent refresh token, the session replaced by a sign-in or sign-out) becomes `Failure::SignedOut`. A write (create, update, replace, delete) that may have been applied becomes `Failure::OutcomeUnknown`, and the form offers Retry: no answer to a request that may have been sent, a server error (`5xx`, with or without the envelope), or a success whose body could not be read (`ClientError::outcome_unknown`, and a success status). Anything else with no readable answer (no connection, a proxy's error page, a body that does not read) becomes `Failure::Unreachable`: for a write that means certainly not applied, and every read failing that way is `Unreachable`. A retry the backend will not send (its first attempt's key is gone or past the replay window, see below) is `Failure::CannotRetry`; a write with no key to send it with (the system gave no random bytes) is `Unreachable`, and its cause is written to standard error. A refused sign-in is the form's refusal, not a sign-out. A record name that cannot be put in a URL is refused locally with a message.
- **Session expiry.** A request refused with `UNAUTHENTICATED` after sign-in is tried once more after a refresh of its bound session (`BoundClient::refresh`; a write with the same idempotency key). If the refresh fails and the refresh token may have been spent (`ClientError::refresh_token_spent`: a refresh whose answer was lost, a server error), or the session is gone or replaced, or the server refuses the refresh token (`UNAUTHENTICATED`, or `FORBIDDEN`), the screens are told the session is over; a new sign-in is needed. If it fails with the token still good (a rate limit, no connection), the screens are told that instead, `Refused` with the server's error or `Unreachable`, and keep what the user typed: the request was refused before it did anything, so a write never sent is `Unreachable` too. The server checks the token before anything else, so the refused try did nothing.
- **Only under the session it was asked for under.** Every request but sign-in and sign-out takes `Client::bound` when `run` is handed it, before its task starts, and makes its call, its refresh and its second send through that `BoundClient`. The client checks the binding and reads the credentials to sign with under one lock, so once a sign-in or sign-out has replaced the session the request fails with `SessionChanged` and sends nothing; it ends in `Failure::SignedOut`. By then the model has left the screen that asked for it (sign-out goes to the sign-in form at once, and the form stays busy until the sign-out is answered, so a sign-in cannot cross it), so the answer is late and the model drops it: it never signs the next session out. A request with no session to bind to is `SignedOut` at once.
- **Idempotency keys.** Each write is sent with a key the backend makes before sending (`IdempotencyKey::random`) and keeps, with the time it was made on both clocks, under the number of its first attempt, so it is held even when the error carries none. A retry (`retry_of` naming the first attempt) is sent with that same key (`BoundClient::with_idempotency_key`), so a server that still holds the first attempt's answer gives it back instead of applying the write twice. A key is forgotten once its write is settled: a first attempt by anything but `OutcomeUnknown`; a retry by a success, a refusal other than `RATE_LIMITED`, or `SignedOut`. A retry that was `Unreachable` (a refused connection, a rate-limited refresh before the send), `OutcomeUnknown` or `RATE_LIMITED` settles nothing, and the next retry sends the same key. At most 32 keys are kept, the oldest dropped first. The server takes a key as new once its stored answer expires, at least an hour after the first attempt reached it (`MIN_IDEMPOTENCY_LIFETIME`), and a late retry of a committed create would create it twice: so a retry is sent only while its key is younger than 25 minutes by both the monotonic clock and the wall clock (the monotonic one does not count a suspension on Linux, while the server's stored answer goes on ageing; a wall clock set back since the key was made leaves its age unknown, which counts as too old), which leaves room for the retry's own three calls (a send refused for an expired token, the refresh, the send again), each starting tries for up to ten minutes. A retry past that, or whose key is gone, is not sent and is `Failure::CannotRetry`; the form then stops offering Retry. The keys live in memory: a retry after the program restarts is not possible. Whether an answer was a replay (`Written::replayed`) is not passed on: the model reads the record again after every successful retry.
- **Sign-out.** Through the plain client. The client forgets the session in every case; `Answer::SessionEnded { revoked: true }` when the server confirmed it ended the session, `revoked: false` when it did not (`SignOutIncomplete`: not sent, not answered, a failure; or a refusal). A session the server did not end for certain stays valid there until its tokens expire, and the sign-in form says so.
- **No secrets on disk.** The session lives in the client's memory and ends with the program. The program uses no Windows-only API.

## Files

| File | What it holds |
|---|---|
| `Cargo.toml` | The crate's manifest; the binary `erpcraft-desktop` |
| `src/main.rs` | Start-up: the URL, the runtime, the client, the application and its window |
| `src/address.rs` | The server's URL from the first argument or `ERPCRAFT_SERVER_URL`, and its tests |
| `src/display.rs` | On Linux, whether `WAYLAND_DISPLAY` or `DISPLAY` names a display server, and its tests |
| `src/backend.rs` | `ClientBackend`: each effect started bound to its session (a write with its key) and run on the runtime, a refresh and a second send after an expired token |
| `src/backend/requests.rs` | Each request as one client call, and its answer with the record's version; sign-in and sign-out |
| `src/backend/failures.rs` | The client's errors as the model's failures: refused, signed out, not known for a write, unreachable; and their tests |
| `src/backend/keys.rs` | The idempotency keys of the writes on their way, by first attempt, with the time each was made: which outcomes settle a write, the replay window, the bound, the clock (injected for tests); and their tests |
| `src/backend/loopback_tests.rs` | The backend through the real client against a server the test opens on this machine: the version from the `ETag`, an update by id with `If-Match`, a `412`, a lost answer and its retry with the same key, a rate-limited retry and a retry whose connection was refused keeping the key, a retry past the replay window or without a key sending nothing, a refused connection, a request asked for before a new sign-in, a refresh and second send |

## Decisions

- The runtime is the program's, not the views': `erpcraft-ui` names no runtime, so the same views can run in a browser, and the client's futures, which need tokio natively, never run on GPUI's executor.
- On Windows the program keeps its console, so the message for a missing or wrong URL is seen.

## Not yet

- The change feed: the client's feed reports a record by its route path and numeric id, while the screens' `Event::Changed` names a record type (with the id and the record's name), so turning one into the other needs a lookup this slice does not make; nothing sends `Event::Changed` or `Event::Reset` yet. The screens show changes when they load again (`Reload`).
- Asking the server again to end a session whose sign-out did not reach it (`Client::revoke`).
- Saved sessions (a secret store per platform, `docs/plan.md`, "Platforms"): the user signs in at every start.
- The browser build and the control surface for an agent (#67).
- Child tables, as in `erpcraft-ui`.
- Packaging (an installer, a desktop entry, an icon).
