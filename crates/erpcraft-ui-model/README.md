# erpcraft-ui-model

ERPCraft's screens as data (#15, #67). `Shell` holds the whole application's state: which screen is open and what it holds. It draws nothing and talks to nobody, so the desktop (GPUI), the browser (the same GPUI build in wasm), the tests, an accessibility layer and an agent all drive the same screens. It has no I/O, no clock, no randomness and no async: the same commands and events always give the same snapshots and effects. It depends only on serde, serde_json, thiserror and erpcraft-api, and builds for `wasm32-unknown-unknown`.

## The three ways in and out

- **`Shell::snapshot()`** gives a `Snapshot`: the route, the title, whether a request is out (`busy`), the notice, the fields by section (each with its value, `required`, `read_only`, `secret` and `error`), the table (columns, rows keyed for `OpenRow`, `has_more`) and the actions in toolbar order with `enabled`. A drawing layer paints it; anything else reads it. It is serde-serialisable.
- **`Shell::dispatch(Command)`** takes what a user can do: `SetField`, `Invoke` an action, `OpenRow`. `Ok` means the state changed and gives the effects to run; `Err(CommandError)` means nothing changed. An action is taken only if the snapshot lists it enabled, so the buttons and an outside caller cannot disagree.
- **Effects and `Shell::handle(Event)`.** An `Effect` is a numbered `Request` for whoever runs the shell to make with `erpcraft-client`; its outcome comes back as `Event::Answered` with the same `RequestId`. `Event::Changed` is the change feed's news of a record. Request numbers count up from 1 in each shell.

## Rules every screen follows

- **One request at a time per screen.** A screen waits for at most one request; while it does it is `busy`, and `SetField`, `OpenRow` and every action but Back and Sign out are refused with `CommandError::Busy`.
- **Late answers are dropped.** An answer whose `RequestId` the open screen does not wait for changes nothing on screen: the user went Back or signed out meanwhile. The one exception is a save or delete whose form was left while it was out: if it went through, or its outcome is unknown (`Failure::Unreachable`), it counts as a change to its record: every list of its record type becomes stale and the open one loads its first page again, and an open form of the same record (the same name, or the single record, opened again meanwhile) goes stale as for a change the feed announced (with no drafts it reads the record again; with drafts the notice shows, and a single record's Save is held back). A delete counts as an update here: if it landed, the form's read says so. A refusal changes nothing. The shell remembers at most 16 such writes, and forgets them all at sign-out. A late read is always ignored.
- **Back** follows a short history (home, then a list, then a form) and drops whatever the screen left waited for. A list Back returns to keeps its rows, unless they are out of date: a record of its type was saved, deleted or announced as changed meanwhile, or its last first-page load failed. Then it loads its first page again.
- **Values as sent.** `SetField` on a shown field the user may change always keeps the value as sent, so a snapshot's `value` is exactly what was last sent; if the field's type does not take it, the field's `error` says why. Only a value over 64 KiB (the bytes of every string and key, and one for every other element) or more than 32 levels of arrays and objects deep is refused, with `CommandError::TooLarge`, before any other check (so before `Busy` and `NoSuchField` too); the walk that measures it has no recursion and stops at the first limit passed, and a refused value is taken apart without recursion rather than dropped the usual way, which recurses once per level. serde_json parses at most 128 levels, so a deeper value can only come from a host that builds `Value`s itself. `NoSuchField`, `ReadOnly` and `Busy` are the other refusals.
- **Commands in logs.** `Command`'s `Debug` prints a `SetField`'s name and never its value. Its serde form holds the value: a host must not log the serialized commands of the sign-in screen.
- **Sign out** goes to the sign-in form at once and sends `Request::SignOut`; the form stays busy until the answer comes, whatever it is, so a new sign-in cannot cross the sign-out.
- **`Failure::SignedOut`** on any request but the sign-in itself goes to the sign-in form with a notice; the history is dropped.
- **`Failure::Unreachable`** and refusals keep the screen and show a notice; Reload asks again.
- **Notices** are cleared when the screen makes a new request on the user's word and when Back leaves the screen; typing keeps them.
- **Rights** are the description's `rights` less its `owner_only` (records have no owner yet, so an owner-only right allows nothing today).

## The screens

- **Sign-in.** Fields `tenant`, `email` and `password` (`secret`; its value is `null` in every snapshot). Each keeps what was sent; a value that is not text, or longer than 140, 254 and 128 characters (the last is erpcraft-auth's password limit), shows an error on its field (the password's error, never its value). Sign in is enabled once all three hold text that fits and is filled; it sends `Request::SignIn` and the password leaves the shell with it. `Answer::SignedIn` opens Home and asks for `Request::RecordTypes`. A refusal shows the server's message as an error notice; the password is gone and must be typed again.
- **Home.** A table of the record types the user may read, in the server's order: columns `label` and `name`, rows keyed by name. A kind this client does not know is left out. `OpenRow` asks for `Request::Describe` and opens the list, or for a single record type its form. Actions: Reload, Sign out.
- **List.** Busy with no table until its description comes, then its first page (`Request::List` with no cursor). Columns from the description's `ListView`, rows keyed by record name (a record without a name gets no row). Actions: Back, Reload, New (listed only with the create right), Load more (enabled while `has_more`), Sign out. `OpenRow` opens the record's form and asks for `Request::Read`; New opens an empty form and asks for nothing. Reload asks for the description again if it never came, else the first page. A first page that fails leaves the rows out of date, and Load more on out-of-date rows loads the first page instead of adding to them.
- **Form.** Sections and fields from the `FormView`; a field whose `FieldAccess` denies `read` is not shown, and a section left empty is not shown. A field is `read_only` when the view says so, when the user lacks write (create, for a new record), when its `FieldAccess` denies `write`, when the record is not loaded yet, or when it is a grid or a kind this client does not know; a field with no `FieldAccess` follows the record's rights. A new record starts with `null`, check boxes at their default and empty grids.
  - `SetField` keeps the value as the field's draft, exactly as sent, and checks it against the field's kind: Data a string of at most `max_length` characters; Text a string; Link a string (whether the record exists is the server's to say); Int a JSON integer that fits an `i64`; Currency a decimal string of minor units (`"12050"`, `"-5"`) that fits an `i64`, at most 20 characters before it is scanned; Date a real calendar date `YYYY-MM-DD` from year 1, any other length refused before it is split; Check a boolean, never `null`; Select one of its options. Every kind but Check also takes `null`, and an empty string is saved as `null`. A draft that fails shows the reason as the field's error (texts in `src/shell/text.rs`), in place of any error from the server, which editing the field clears. A value equal to the loaded one drops the draft; if that was the last draft and the record changed on the server, it is read again, as Discard does.
  - Save is enabled when some valid draft changes something, no shown field's draft fails its type, every required field the user can fill is filled, and the form is not a single record type's record that changed on the server while drafted (it is written whole, so saving would undo the other change; the notice says to Discard, which reads it again, and edit again). A named record changed on the server stays savable, since only its changed fields are sent. A new record sends `Request::Create` with every field the user can fill; a stored one `Request::Update` with only the changed fields; a single record type's record `Request::ReplaceSingle` with the loaded record and the changes, since single record types are written whole. Success shows the record as stored and the notice "Saved."; the form then follows the name the record came back with: a new record's, or a stored record's new name when the change renamed it (Company is named by `company_name`), for the route, the title and every later request; the list behind loads again on Back. A change the feed announced while the save was out may not be in the answer, so the record is then read again. A refusal puts each `ErrorDetail` on its field (`roles[0].role` goes on the grid `roles`, with its path) and the message in the notice, with any detail no shown field can take.
  - Discard drops every draft, valid or not, and brings the loaded values back. Reload is enabled when nothing is drafted. Delete is listed only on a stored record with the delete right; once done, the form goes back to the list, which drops the row and loads its first page again.
  - Grids (table fields) are shown read-only: the field is there, its value the rows as the record holds them.

## Changes from the feed

- A list of the record type marks itself stale and loads its first page again: one request, and if more changes come while it is out, one more page once it is answered, not one per change. Lists behind the open screen load again when Back returns to them.
- An open form of the record with no drafts reads it again. The form counts as out of date until a read of it succeeds: a read that fails leaves it stale, and a change announced while a read is out makes it read again once that read is answered. One with drafts keeps them and says the record changed on the server; Discard (or undoing the last draft) then reads it again, and Save writes the changed fields over it, except on a single record type's record, whose Save waits for a Discard. A deleted record's form goes back to the list with a notice, whatever it held. A single record type's form takes every change to its record type as its own.

## Files

| File | What it holds |
|---|---|
| `Cargo.toml` | The crate: serde, serde_json, thiserror and erpcraft-api, nothing else |
| `src/lib.rs` | The seam: `Shell`'s re-export and every type the drawing layer and the runner see (`Route`, `Snapshot`, `Command`, `Effect`, `Request`, `Event`, `Answer`, `Failure`...) |
| `src/shell.rs` | `Shell`: request numbers, the history Back follows, Back, Sign out, a session that ended, changes from the feed, and writes whose form was left before their answer |
| `src/shell/screen.rs` | `Screen`, one of the four, and `Next`: what a command or answer leads to (stay, open, replace, go back) |
| `src/shell/status.rs` | The request a screen waits for (`Purpose`, `Ask`, `Waiting`) and its notice |
| `src/shell/sign_in.rs` | The sign-in form, the password redacted in `Debug` and moved into the request |
| `src/shell/home.rs` | The home screen: the record types the user may read |
| `src/shell/list.rs` | A record type's list: pages, Load more, staleness |
| `src/shell/form.rs` | A record's form: drafts as sent apart from loaded values, Save, Discard, Delete, refusals, changes from the feed |
| `src/shell/form_layout.rs` | Which fields a form shows, which are read-only, a new record's values, required fields |
| `src/shell/value_check.rs` | The size and nesting cap on any value sent, taking a refused value apart without recursion, and whether a value fits a field's kind and why not, with its unit tests |
| `src/shell/offer.rs` | How actions are listed and enabled, and the rights that allow something today |
| `src/shell/text.rs` | Every text the screens show that is not the server's or a record type's |
| `tests/shell/main.rs` | The flow tests' crate: whole flows through `dispatch`, `handle` and `snapshot` only |
| `tests/shell/support.rs` | Hand-built Company and Tenant Settings descriptions, records, expected screens and helpers |
| `tests/shell/sign_in.rs` | Sign-in success, refusal, values kept as sent with their errors, the cap, the password kept out of snapshots and `Debug`, `Command`'s `Debug`, home |
| `tests/shell/navigation.rs` | Home to a list to a form and Back, late answers, busy refusals, sign-out, a session that ended, an unreachable server, paging, the create right, a single record type |
| `tests/shell/form.rs` | Editing and saving only the change, creating, validation refusals, drafts that fail their kind, the cap, Discard, rights and field access, grids, Delete |
| `tests/shell/changes.rs` | Each kind of change from the feed on a list and a form, a change during a save, a failed refresh, writes whose form was left, an out-of-date single record |

## Not yet

- Grids are read-only: adding, changing and removing child rows waits for a grid editor.
- Submit, cancel and amend, reports, export, attachments, a record's history and search or filters on lists are not offered.
- A list loads again from its first page after a change, so pages loaded with Load more are dropped then.
- Texts are English only, in `src/shell/text.rs`, waiting for translation.
- A notice has two levels; "changed on the server" and "deleted on the server" show as errors until there is a warning level.
- The sign-in form does not remember the tenant and email after a sign-out.
