# erpcraft-ui

ERPCraft's screens drawn with GPUI, through GPUI Kit (`gpui-kit = "=0.13.0"`; `docs/plan.md`, "Desktop UI" and "The browser UI"). The views draw and listen, nothing else: what a screen shows, what it takes and what it asks for are decided in `erpcraft-ui-model`.

## How it fits with erpcraft-ui-model

- `erpcraft-ui-model`'s `Shell` is the application's state as data. `Shell::snapshot` gives what the open screen shows, `Shell::dispatch` takes a `Command`, and both `dispatch` and `Shell::handle` give `Effect`s: requests to make.
- `Screens` (this crate) is the root view. It holds the model (any `ScreenModel`; the application's is `Shell`) and a `Backend`, draws the model's snapshot on every frame, sends every interaction to the model through `Screens::dispatch`, and runs the effects through the backend, giving each outcome back as `Event::Answered` through `Screens::handle`.
- So the views keep no application state of their own. They hold the text inputs' and selects' editing state (the text being typed, the caret, an open menu), the title last given to the window, and the last refused command, which the snapshot has no place for since a refused command changes nothing in the model.

## How it works

- **Drawing.** Each frame draws, in the snapshot's order: the title; a busy indicator while a request is out; the notice (info or error); the last refusal; the sections of fields, each with its label (a `*` when required; a checkbox carries its label, star included, beside its box), its input and what is wrong with it underneath; the table, which says "Nothing here yet." only when the snapshot's `TableContent` is `Empty` (a load finished with no rows: while the rows are still coming the busy indicator speaks for it, and after a failed load the notice does), and under its rows "There are more rows to load." while the snapshot's `has_more` is set (a status line, so assistive technology reads it too, beside the Load more action); and the actions as a toolbar, disabled when not enabled, with their labels from the snapshot (the provider's button reads "Sign in with <provider>"). Save is the primary button, and so is the first way of signing in the snapshot lists: the password's, or the provider's when the tenant puts it first. While the sign-in form waits for the browser, the busy indicator and the model's notice say so and the toolbar holds the enabled Cancel button. At a two-factor sign-in's code step the form is the model's one code field, its notice, Continue (primary) and Cancel. Tab follows that order: fields, then rows, then actions.
- **Inputs by field type** (`erpcraft_api::FieldKind`): `data`, `text`, `link`, `currency` and `date` get a one-line text input sending the text as a JSON string (empty is `null`; a currency's hint says `0 (minor units)`, since the model takes a whole number of minor units); `int` a text input sending a number (text that is not one is sent as typed, for the model to refuse); `check` a checkbox sending `true` or `false`; `select` a select among the options, clearing sends `null`. `table` (child rows) and kinds this client does not know get a text input holding the JSON form, since the library has no grid editor wired here yet; an unknown kind is always read-only. A `secret` field is masked; a `read_only` field, and every field while the screen is busy, is disabled. Every field's input is named for assistive technology by the field's label, whatever its kind: a text input, masked or not, through `Input::aria_label` (GPUI Kit gives a masked input the password role and keeps the name), a select through `accessibility_label`, a checkbox through its label. A required field's name adds ", required" ("Company name, required"), as its visible label adds " *": GPUI Kit 0.13.0 offers no "required" property for any element, and its input and select take no accessible description, so the name carries it, for a checkbox too so that every kind reads alike.
- **Commands.** Typing is `SetField` on every edit; a toolbar button is `Invoke`; a row clicked, or focused and Enter pressed, is `OpenRow` with the row's key; Enter in an input of the sign-in form is `Invoke(SignIn)` (the password's, also when the tenant puts its provider first: Enter in the password field must never open a browser), or `Invoke(SignInWithDirectory)` when the form offers that enabled: a directory needs no browser, and its button is enabled only once the user name and password are filled; at a two-factor sign-in's code step, where the model lists only one of the two (labelled Continue), Enter is that one, enabled or not; a text input losing the focus is `LeaveField` with its field's name (`InputEvent::Blur`), which on the sign-in form's tenant field asks which ways the tenant signs in. A refused `LeaveField` is not shown, since leaving a field is not something the user asked for. A command the model refuses (`CommandError`) is shown in red under the notice until a later command is taken.
- **Keeping inputs in step.** A widget is made when its field first appears, made again when the field's kind or `secret` flag changes (a text input's masking is fixed when it is made, so a field that turns secret gets a masked input), and all are dropped when the route changes. Each widget remembers the value the model is known to hold for its field: the snapshot's value when it was made or last filled, and the snapshot's value right after each edit the model took. The snapshot's value is put into the widget whenever it differs from that (a Discard, a record loaded again) and never while it equals it, so typing is not overwritten mid-edit; and text that already means the snapshot's value through the same text-to-value mapping (`012` for 12) is left as typed. A secret's value never comes back in a snapshot, so a secret input is emptied whenever the screen takes a command other than an edit or `LeaveField` (sending the sign-in form takes the password with it; leaving the tenant field must not). The code of a two-factor sign-in is not a secret field: its value comes back in the snapshot, so when the model empties it after a wrong code the input is emptied as for a Discard. When every field of the open screen gives way to others on the same route (the sign-in form turning to its code step, and Cancel back from it), the first new text input takes the focus, so the user types on without the mouse.
- **Running effects.** `Backend::run(Effect)` is handed the whole effect, not only its request: its `id` and its `retry_of` let the backend send a write with an idempotency key it keeps under the first attempt's id, and send a retry (the model's Retry, after `Failure::OutcomeUnknown`) with that same key, so a server that applied the first attempt answers with its stored result instead of applying it twice. It returns a boxed future of the outcome, polled on GPUI's foreground executor with `cx.spawn`; it need not be `Send` and must only wait, never block. The program decides where the work runs: the desktop's backend runs `erpcraft-client` on its own tokio runtime and hands the outcome back over a channel. An outcome that arrives after the view is gone is dropped.
- **Element ids.** Every part a test, an accessibility layer or an agent needs to find has a stable id: `TITLE_ID`, `BUSY_ID`, `NOTICE_ID`, `REFUSAL_ID`, `EMPTY_TABLE_ID`, `MORE_ROWS_ID`, `field_id(name)`, `field_error_id(name)`, `(ROW_ID, index)` and `action_id(action)`. The parts that are not library controls carry an accessibility role and label (a heading, a status or an alert, a row labelled with its key).
- **Portable.** The crate depends on no runtime, no network, no threads of its own, no clock and no file system, and anything platform-specific goes behind `Backend`, so the same views can run in a browser. Building them for `wasm32-unknown-unknown` needs nightly Rust today: GPUI Kit's web threads use an unstable feature (`docs/plan.md`, "The browser UI": the web build needs nightly Rust today). So CI builds only the screen model (`erpcraft-ui-model`) for that target, and the views' browser build comes with `erpcraft-web`, whose build alone may use a pinned nightly.

## Tests

`tests/screens/` opens `Screens` in a headless window (`#[gpui_kit::test]`, `gpui-kit`'s `test-support`) with a scripted model, which gives a fixed snapshot and records the commands and events it gets, and a scripted backend, which records the effects it is handed and answers at once. They check that a form's title, fields, checkbox and actions are drawn (a disabled action disabled), that a field of every kind, a secret one included, is named by its label, and a required text input, select or checkbox as required, that a field that turns secret is masked (the accessible name the headless window reads from the element GPUI builds for the platform's accessibility layer; the platform adapter itself is not exercised), that typing sends `SetField` with text or a number, one per edit with that edit's text, that a number typed with a leading zero is not overwritten, that Discard puts back what the model holds, that a sent sign-in form empties the password, that a checkbox asks for the other value, that an action's effect is run and its outcome handed back with its request id, that Retry appears once a save's outcome is not known and runs the retry effect (its `retry_of` naming the first attempt) through the backend, that a disabled action sends nothing, that rows are drawn and a click opens one, that a table with no rows says it is empty only once a load finished with none (not while loading, not after a failure, whose error is shown), that a table says there are more rows only when the model says so, that a refusal is shown, that Enter on the sign-in form signs in, that leaving a field sends `LeaveField` and keeps a typed password, that leaving the tenant field runs the question the model asks, that the provider's button is drawn with its label and signs in through it, that waiting for the browser shows the busy indicator, the notice and an enabled Cancel which sends `Invoke(Cancel)`, that a busy screen disables its inputs, that the notice and a field's error are shown, and that a two-factor sign-in's code step draws only its code field with Continue and Cancel, sends with Enter whichever way it offers, empties the code input when the model empties the field after a wrong code, and takes the focus when it opens. The text conversions have unit tests in `src/text.rs`.

## Pictures of the screens

`tests/pictures/` draws the sign-in form (with a password only, with a provider put first, and waiting for the browser), the home, list and form screens in the light and the dark theme, without a display, and saves each as a PNG to look at: `<screen>-<theme>.png` (`sign-in`, `sign-in-provider`, `sign-in-browser`, `home`, `list`, `form`; `light`, `dark`), twelve files. Each is the real `Screens` view on a fixed snapshot, in a window of 1024 by 768 logical pixels drawn at twice that size, so a file is 2048 by 1536 pixels.

```sh
cargo test -p erpcraft-ui --test pictures
```

- **Where they go:** the folder named by `ERPCRAFT_PICTURES_DIR`, made if it is missing; without it, `pictures` in Cargo's folder for test files (`target/tmp/pictures`). Give an absolute path: Cargo runs the program in this crate's folder, so a relative one starts there, not where you typed the command.
- **Opt-in:** the target is declared with `test = false`, so `cargo test --workspace` leaves it out.
- **What fails it:** no headless renderer, a screen that cannot be drawn, captured or saved, or a blank picture (every pixel the same colour). It never compares pixels with stored images: what a screen looks like is for a person to judge.
- **On Windows it stops with an error**, since GPUI has no headless renderer there: run it in WSL.
- **On Linux or in WSL** it needs the libraries the UI crates build against, a software Vulkan adapter (Mesa's lavapipe) and a font:

```sh
sudo apt-get install -y --no-install-recommends libfontconfig1-dev libfreetype-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libx11-xcb-dev libxcb1-dev libwayland-dev libssl-dev pkg-config mesa-vulkan-drivers fonts-dejavu-core
```

## Files

| File | What it holds |
|---|---|
| `Cargo.toml` | The crate's manifest |
| `src/lib.rs` | Crate root: documentation and re-exports |
| `src/screens.rs` | `Screens`, the root view: the model and the backend, `dispatch`, `handle`, running effects, and `Render` |
| `src/draw.rs` | One frame drawn from a snapshot: title, busy indicator, notice, refusal, sections and fields, table and rows, toolbar |
| `src/widgets.rs` | The text inputs and selects of the open screen's fields, kept between frames and kept in step with the snapshot; Enter and losing the focus sent on; the focus put in the first new input when a screen's fields are all replaced |
| `src/text.rs` | The words the screens draw (busy, empty table, more rows, the required mark and name), which input a field type gets, a value shown as text, and typed text read back as a value |
| `src/backend.rs` | `Backend`, `Outcome`, `PendingOutcome`: who makes the requests |
| `src/model.rs` | `ScreenModel`, implemented for `Shell` |
| `src/ids.rs` | The element ids the screens are drawn with |
| `tests/screens/main.rs` | The views' tests in a headless window: the test crate's root |
| `tests/screens/support.rs` | The scripted model and backend, and opening the screens on them |
| `tests/screens/fields.rs` | A field's input beyond its kind: required fields named as required, a field that turns secret masked, and a secret whose greatest length changes kept |
| `tests/screens/forms.rs` | Forms and the sign-in form: fields and their names, typing, checkboxes, actions, refusals, busy, notices, Discard, the password, Retry |
| `tests/screens/directory.rs` | Signing in with a directory: its button drawn and clicked, Enter doing it once it is enabled, the password's action before that and with a browser provider |
| `tests/screens/two_factor.rs` | A two-factor sign-in's code step: its field, Continue and Cancel drawn, Enter sending the way it offers, the code input emptied after a wrong code, the focus in the code input when the step opens |
| `tests/screens/provider.rs` | Signing in through a provider: `LeaveField` sent on leaving a field with a typed password kept, the question it asks run, the provider's button, the wait for the browser and Cancel |
| `tests/screens/lists.rs` | Lists: rows and opening one, a table with no rows while loading, once empty, and after a failed load, and a table with more rows |
| `tests/snapshots/mod.rs` | The hand-written snapshots (a company's form, the list of companies, the sign-in form, with a provider and waiting for the browser) and their helpers, included by `tests/screens` and `tests/pictures` |
| `tests/pictures/main.rs` | The pictures' program: the folder, drawing each screen in each theme, the blank check, saving |
| `tests/pictures/screens.rs` | The six screens pictured, as the screen model would give them |
| `tests/pictures/fixed.rs` | The model that shows one snapshot and the backend that is never asked |
| `tests/pictures/error.rs` | `PictureError`: why the pictures could not be made, worded to be read |

## Decisions

- The views reach the model through `ScreenModel` rather than `Shell` directly, so their tests check the drawing and the commands without depending on the state machine's rules.
- `Backend::run` takes the model's `Effect` as it is rather than a type of this crate's: it already holds exactly what a backend needs (the request, its id, and `retry_of`), and one parameter keeps the trait small.
- `Backend::run` returns a boxed, non-`Send` future rather than taking a callback: GPUI's foreground executor polls it, the same shape works in a browser, and the desktop's backend keeps tokio on its side of the trait.
- A refused command is kept by the view until the next command is taken: the model changes nothing on a refusal, so it cannot show it in its snapshot.
- Rows are drawn as plain focusable elements rather than the library's data table, whose delegate owns the rows: here the rows are the snapshot's.

## Not yet

- The browser build (`erpcraft-web`): it needs nightly Rust (see "Portable"), so CI does not build these views for `wasm32-unknown-unknown` yet.
- The control surface for an agent (#67): the element ids and the commands are its seam, but no endpoint exists.
- Child tables are edited as JSON text, links as plain names (no lookup), dates as ISO text (no date picker) and long text in a one-line input.
- Saved sessions: the session lives in the backend, in memory.
- Paging is the model's `LoadMore` action; the table has no virtual scrolling for very long lists.
