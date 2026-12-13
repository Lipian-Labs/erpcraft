# erpcraft-ui-model

ERPCraft's screens as data (#15, #67). `Shell` holds the whole application's state: which screen is open and what it holds. It draws nothing and talks to nobody, so the desktop (GPUI), the browser (the same GPUI build in wasm), the tests, an accessibility layer and an agent all drive the same screens. It has no I/O, no clock, no randomness and no async: the same commands and events always give the same snapshots and effects. It depends only on serde, serde_json, thiserror and erpcraft-api, and builds for `wasm32-unknown-unknown`.

## The three ways in and out

- **`Shell::snapshot()`** gives a `Snapshot`: the route, the title, whether a request is out (`busy`), the notice, the fields by section (each with its value, `required`, `read_only`, `secret` and `error`), the table (columns, rows keyed for `OpenRow`, `has_more`) and the actions in toolbar order with `enabled`. A drawing layer paints it; anything else reads it. It is serde-serialisable.
- **`Shell::dispatch(Command)`** takes what a user can do: `SetField`, `Invoke` an action, `OpenRow`. `Ok` means the state changed and gives the effects to run; `Err(CommandError)` means nothing changed. An action is taken only if the snapshot lists it enabled, so the buttons and an outside caller cannot disagree.
- **Effects and `Shell::handle(Event)`.** An `Effect` is a numbered `Request` for whoever runs the shell to make with `erpcraft-client`; its outcome comes back as `Event::Answered` with the same `RequestId`. `Event::Changed` is the change feed's news of a record. Request numbers count up from 1 in each shell.

## Rules every screen follows

- **One request at a time per screen.** A screen waits for at most one request; while it does it is `busy`, and `SetField`, `OpenRow` and every action but Back and Sign out are refused with `CommandError::Busy`.
- **Late answers are dropped.** An answer whose `RequestId` the open screen does not wait for changes nothing: the user went Back or signed out meanwhile.
- **Back** follows a short history (home, then a list, then a form) and drops whatever the screen left waited for. A list Back returns to keeps its rows, unless a record of its type was saved, deleted or announced as changed meanwhile: then it loads its first page again.
- **Sign out** goes to the sign-in form at once and sends `Request::SignOut`; the form stays busy until the answer comes, whatever it is, so a new sign-in cannot cross the sign-out.
- **`Failure::SignedOut`** on any request but the sign-in itself goes to the sign-in form with a notice; the history is dropped.
- **`Failure::Unreachable`** and refusals keep the screen and show a notice; Reload asks again.
- **Notices** are cleared when the screen makes a new request on the user's word and when Back leaves the screen; typing keeps them.
- **Rights** are the description's `rights` less its `owner_only` (records have no owner yet, so an owner-only right allows nothing today).

## The screens

- **Sign-in.** Fields `tenant`, `email` and `password` (`secret`; its value is `null` in every snapshot). Text only, at most 140, 254 and 128 characters (the last is erpcraft-auth's password limit). Sign in is enabled once all three are filled; it sends `Request::SignIn` and the password leaves the shell with it. `Answer::SignedIn` opens Home and asks for `Request::RecordTypes`. A refusal shows the server's message as an error notice; the password is gone and must be typed again.
- **Home.** A table of the record types the user may read, in the server's order: columns `label` and `name`, rows keyed by name. A kind this client does not know is left out. `OpenRow` asks for `Request::Describe` and opens the list, or for a single record type its form. Actions: Reload, Sign out.
- **List.** Busy with no table until its description comes, then its first page (`Request::List` with no cursor). Columns from the description's `ListView`, rows keyed by record name (a record without a name gets no row). Actions: Back, Reload, New (listed only with the create right), Load more (enabled while `has_more`), Sign out. `OpenRow` opens the record's form and asks for `Request::Read`; New opens an empty form and asks for nothing. Reload asks for the description again if it never came, else the first page.
- **Form.** Sections and fields from the `FormView`; a field whose `FieldAccess` denies `read` is not shown, and a section left empty is not shown. A field is `read_only` when the view says so, when the user lacks write (create, for a new record), when its `FieldAccess` denies `write`, when the record is not loaded yet, or when it is a grid or a kind this client does not know; a field with no `FieldAccess` follows the record's rights. A new record starts with `null`, check boxes at their default and empty grids.
  - `SetField` checks the value against the field's kind: Data a string of at most `max_length` characters; Text a string; Link a string (whether the record exists is the server's to say); Int a JSON integer that fits an `i64`; Currency a decimal string of minor units (`"12050"`, `"-5"`) that fits an `i64`; Date a real calendar date `YYYY-MM-DD` from year 1; Check a boolean, never `null`; Select one of its options. Every kind but Check also takes `null`, and an empty string is kept as `null`. A value equal to the loaded one is no change.
  - Save is enabled when something changed and every required field the user can fill is filled. A new record sends `Request::Create` with every field the user can fill; a stored one `Request::Update` with only the changed fields; a single record type's record `Request::ReplaceSingle` with the loaded record and the changes, since single record types are written whole. Success shows the record as stored and the notice "Saved."; a new record is then opened by its name. A refusal puts each `ErrorDetail` on its field (`roles[0].role` goes on the grid `roles`, with its path) and the message in the notice, with any detail no shown field can take.
  - Discard brings the loaded values back. Reload is enabled when nothing is edited. Delete is listed only on a stored record with the delete right; once done, the form goes back to the list, which drops the row and loads its first page again.
  - Grids (table fields) are shown read-only: the field is there, its value the rows as the record holds them.

## Changes from the feed

- A list of the record type marks itself stale and loads its first page again: one request, and if more changes come while it is out, one more page once it is answered, not one per change. Lists behind the open screen load again when Back returns to them.
- An open, unedited form of the record reads it again. An edited one keeps its edits and says the record changed on the server; Discard then reads it again, and Save writes the edits over it. A deleted record's form goes back to the list with a notice, whatever it held. A single record type's form takes every change to its record type as its own.

## Files

| File | What it holds |
|---|---|
| `Cargo.toml` | The crate: serde, serde_json, thiserror and erpcraft-api, nothing else |
| `src/lib.rs` | The seam: `Shell`'s re-export and every type the drawing layer and the runner see (`Route`, `Snapshot`, `Command`, `Effect`, `Request`, `Event`, `Answer`, `Failure`...) |
| `src/shell.rs` | `Shell`: request numbers, the history Back follows, Back, Sign out, a session that ended, and changes from the feed |
| `src/shell/screen.rs` | `Screen`, one of the four, and `Next`: what a command or answer leads to (stay, open, replace, go back) |
| `src/shell/status.rs` | The request a screen waits for (`Purpose`, `Ask`, `Waiting`) and its notice |
| `src/shell/sign_in.rs` | The sign-in form, the password redacted in `Debug` and moved into the request |
| `src/shell/home.rs` | The home screen: the record types the user may read |
| `src/shell/list.rs` | A record type's list: pages, Load more, staleness |
| `src/shell/form.rs` | A record's form: edits apart from loaded values, Save, Discard, Delete, refusals, changes from the feed |
| `src/shell/form_layout.rs` | Which fields a form shows, which are read-only, a new record's values, required fields |
| `src/shell/value_check.rs` | Whether a value fits a field's kind, with its unit tests |
| `src/shell/offer.rs` | How actions are listed and enabled, and the rights that allow something today |
| `src/shell/text.rs` | Every text the screens show that is not the server's or a record type's |
| `tests/shell/main.rs` | The flow tests' crate: whole flows through `dispatch`, `handle` and `snapshot` only |
| `tests/shell/support.rs` | Hand-built Company and Tenant Settings descriptions, records, expected screens and helpers |
| `tests/shell/sign_in.rs` | Sign-in success, refusal, the password kept out of snapshots and `Debug`, home |
| `tests/shell/navigation.rs` | Home to a list to a form and Back, late answers, busy refusals, sign-out, a session that ended, an unreachable server, paging, the create right, a single record type |
| `tests/shell/form.rs` | Editing and saving only the change, creating, validation refusals, Discard, rights and field access, field kinds, grids, Delete |
| `tests/shell/changes.rs` | Each kind of change from the feed on a list and a form |

## Not yet

- Grids are read-only: adding, changing and removing child rows waits for a grid editor.
- Submit, cancel and amend, reports, export, attachments, a record's history and search or filters on lists are not offered.
- A list loads again from its first page after a change, so pages loaded with Load more are dropped then.
- Texts are English only, in `src/shell/text.rs`, waiting for translation.
- A notice has two levels; "changed on the server" and "deleted on the server" show as errors until there is a warning level.
- The sign-in form does not remember the tenant and email after a sign-out.
