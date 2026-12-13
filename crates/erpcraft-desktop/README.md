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
- **Requests.** `ClientBackend` implements `erpcraft_ui::Backend`: each `Request` is spawned on the runtime as one client call (`sign_in`, `sign_out`, `record_types`, `record_type`, `list`, `read`, `create`, `update`, `delete`, a record named by `RecordRef::Name`; `read_single` and `replace_single` for a single record type's record), and its outcome comes back to GPUI's executor through a one-shot channel.
- **Failures.** The server's error envelope becomes `Failure::Refused` with its code and message; a refused or expired session (`UNAUTHENTICATED` after sign-in, no credentials, a spent refresh token, credentials changed meanwhile) becomes `Failure::SignedOut`; anything with no readable answer (no connection, a proxy's error page, a body that does not read) becomes `Failure::Unreachable`. A refused sign-in is the form's refusal, not a sign-out. A record name that cannot be put in a URL is refused locally with a message.
- **Session expiry.** A request refused with `UNAUTHENTICATED` after sign-in is tried once more after `Client::refresh`; if the refresh fails because the session is gone (no session, a refresh token a lost refresh may have spent, credentials replaced meanwhile, or the server refusing the refresh with `UNAUTHENTICATED` or `FORBIDDEN`) the screens are told the session is over; if it fails for a reason that may pass (a rate limit, a server failure, no connection) they are told that instead, `Refused` with the server's error or `Unreachable`, and keep what the user typed. The server checks the token before anything else, so the refused try did nothing.
- **Only under the session it was asked for under.** The backend counts the sign-ins and sign-outs it starts (a session generation, moved on before the request's task starts). The task checks the count before the first send, before a refresh and again before the second send; once it has moved, the request sends nothing more and ends in `Failure::SignedOut`, which the model drops as a late answer. Without this, a request asked for as one tenant whose task runs, or is refused, after a sign-out and a sign-in as another would be sent, refreshed and sent again as the other. A sign-out overtaken this way is not sent either (it would end the next session), so the session it was for stays valid on the server until it expires. A window remains: the client reads its credentials only when it sends, so a sign-out or sign-in that starts between a check and that read still has the request sent or refreshed under the session that follows. Closing it needs the client to bind a call to one session (#72); its public surface does not offer that yet.
- **Sign-out.** The client forgets the session in every case, so sign-out always succeeds here; a session the server did not end for certain stays valid there until it expires.
- **No secrets on disk.** The session lives in the client's memory and ends with the program. The program uses no Windows-only API.

## Files

| File | What it holds |
|---|---|
| `Cargo.toml` | The crate's manifest; the binary `erpcraft-desktop` |
| `src/main.rs` | Start-up: the URL, the runtime, the client, the application and its window |
| `src/address.rs` | The server's URL from the first argument or `ERPCRAFT_SERVER_URL`, and its tests |
| `src/display.rs` | On Linux, whether `WAYLAND_DISPLAY` or `DISPLAY` names a display server, and its tests |
| `src/backend.rs` | `ClientBackend`: each request as a client call on the runtime, the session guard, failures mapped for the screens, and their tests |
| `src/backend_loopback_tests.rs` | The session guard through the real client against a server the test opens on this machine: nothing sent, refreshed or sent again once the session moved |

## Decisions

- The runtime is the program's, not the views': `erpcraft-ui` names no runtime, so the same views can run in a browser, and the client's futures, which need tokio natively, never run on GPUI's executor.
- On Windows the program keeps its console, so the message for a missing or wrong URL is seen.

## Not yet

- The change feed: the client's feed reports a record by its route path and numeric id, while the screens' `Event::Changed` names a record type and a record by name, so turning one into the other needs a lookup this slice does not make. The screens show changes when they load again (`Reload`).
- Asking the server again to end a session whose sign-out did not reach it (`Client::revoke`).
- Saved sessions (a secret store per platform, `docs/plan.md`, "Platforms"): the user signs in at every start.
- The browser build and the control surface for an agent (#67).
- Child tables, as in `erpcraft-ui`.
- Packaging (an installer, a desktop entry, an icon).
- A call bound to one session in the client (#72), to close the window the session guard leaves.
- A refresh the client marked as spent (for example after a proxy's `502`: the refresh may have reached the server) is shown as a failure to retry (`Unreachable`), and the next Save, refused again, finds the refresh token spent and signs the user out. Telling the two apart up front needs the client to say so (#72).
