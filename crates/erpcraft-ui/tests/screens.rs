// SPDX-License-Identifier: AGPL-3.0-only
//! The screens in a headless window: a scripted model gives the snapshot and records the
//! commands and events it gets, a scripted backend records the effects it is handed and answers
//! at once.
//! Each test draws a snapshot, acts as a user would (a click, typing, a key) and checks what
//! reached the model and the backend. No timing, no network.

use std::cell::RefCell;
use std::rc::Rc;

use erpcraft_api::FieldKind;
use erpcraft_ui::{
    BUSY_ID, Backend, NOTICE_ID, Outcome, PendingOutcome, REFUSAL_ID, ROW_ID, ScreenModel, Screens,
    TITLE_ID, action_id, field_error_id, field_id,
};
use erpcraft_ui_model::{
    Action, ActionState, Answer, ColumnState, Command, CommandError, Effect, Event, Failure,
    FieldState, Notice, NoticeLevel, RecordTarget, RecordVersion, Request, RequestId, Route,
    RowState, SectionState, Snapshot, TableState,
};
use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext as _, Role, TestAppContext, WindowHandle, px, size};
use serde_json::{Value, json};

/// What reached the model and the backend.
#[derive(Default)]
struct Log {
    commands: Vec<Command>,
    events: Vec<Event>,
    effects: Vec<Effect>,
}

/// What the scripted model and backend answer.
struct Script {
    snapshot: Snapshot,
    reply: Result<Vec<Effect>, CommandError>,
    /// Actions answered with these effects in place of `reply`.
    replies: Vec<(Action, Vec<Effect>)>,
    /// The snapshot shown once an event has come, if it changes.
    after_event: Option<Snapshot>,
    answer: Outcome,
}

impl Script {
    /// A script showing `snapshot`, taking every command with no effect.
    fn showing(snapshot: Snapshot) -> Self {
        Self {
            snapshot,
            reply: Ok(Vec::new()),
            replies: Vec::new(),
            after_event: None,
            answer: Ok(Answer::Done),
        }
    }
}

/// Gives the script's snapshot and keeps drafts as the screen model does: a taken `SetField`
/// shows exactly the value sent (a secret never shows), and `Discard` puts the script's
/// snapshot back. An action the script has its own effects for gives those; an event shows the
/// script's next snapshot, if it has one.
struct ScriptedModel {
    script: Snapshot,
    snapshot: Snapshot,
    reply: Result<Vec<Effect>, CommandError>,
    replies: Vec<(Action, Vec<Effect>)>,
    after_event: Option<Snapshot>,
    log: Rc<RefCell<Log>>,
}

impl ScreenModel for ScriptedModel {
    fn snapshot(&self) -> Snapshot {
        self.snapshot.clone()
    }

    fn dispatch(&mut self, command: Command) -> Result<Vec<Effect>, CommandError> {
        self.log.borrow_mut().commands.push(command.clone());
        if let Command::Invoke { action } = &command
            && let Some((_, effects)) = self.replies.iter().find(|(own, _)| own == action)
        {
            return Ok(effects.clone());
        }
        let reply = self.reply.clone();
        if reply.is_ok() {
            match command {
                Command::SetField { name, value } => {
                    let fields =
                        self.snapshot.sections.iter_mut().flat_map(|s| s.fields.iter_mut());
                    for field in fields.filter(|field| field.name == name && !field.secret) {
                        field.value = value.clone();
                    }
                }
                Command::Invoke { action: Action::Discard } => self.snapshot = self.script.clone(),
                _ => {}
            }
        }
        reply
    }

    fn handle(&mut self, event: Event) -> Vec<Effect> {
        self.log.borrow_mut().events.push(event);
        if let Some(next) = self.after_event.take() {
            self.snapshot = next;
        }
        Vec::new()
    }
}

struct ScriptedBackend {
    answer: Outcome,
    log: Rc<RefCell<Log>>,
}

impl Backend for ScriptedBackend {
    fn run(&self, effect: Effect) -> PendingOutcome {
        self.log.borrow_mut().effects.push(effect);
        Box::pin(std::future::ready(self.answer.clone()))
    }
}

/// Opens the screens on `script` in a headless window.
fn open(cx: &mut TestAppContext, script: Script) -> (WindowHandle<Root>, Rc<RefCell<Log>>) {
    cx.update(gpui_kit::init);
    let log = Rc::new(RefCell::new(Log::default()));
    let model = ScriptedModel {
        script: script.snapshot.clone(),
        snapshot: script.snapshot,
        reply: script.reply,
        replies: script.replies,
        after_event: script.after_event,
        log: log.clone(),
    };
    let backend = ScriptedBackend { answer: script.answer, log: log.clone() };
    let window = cx.open_window(size(px(1024.), px(768.)), |window, cx| {
        let screens = cx.new(|_| Screens::new(model, backend));
        Root::new(screens, window, cx)
    });
    (window, log)
}

fn field(name: &str, label: &str, kind: FieldKind) -> FieldState {
    FieldState {
        name: name.to_owned(),
        label: label.to_owned(),
        kind,
        value: Value::Null,
        required: false,
        read_only: false,
        secret: false,
        error: None,
    }
}

fn action(action: Action, label: &str, enabled: bool) -> ActionState {
    ActionState { action, label: label.to_owned(), enabled }
}

/// A company's form: a name, an abbreviation, a head count, a checkbox; Save, Discard and a
/// disabled Delete.
fn company_form() -> Snapshot {
    Snapshot {
        route: Route::Form { record_type: "company".to_owned(), name: Some("Acme Ltd".to_owned()) },
        title: "Acme Ltd".to_owned(),
        busy: false,
        notice: None,
        sections: vec![SectionState {
            label: Some("Details".to_owned()),
            fields: vec![
                FieldState {
                    value: json!("Acme Ltd"),
                    ..field("company_name", "Company name", FieldKind::Data { max_length: 140 })
                },
                field("abbr", "Abbreviation", FieldKind::Data { max_length: 10 }),
                field("employees", "Employees", FieldKind::Int),
                FieldState {
                    value: json!(true),
                    ..field("is_group", "Is group", FieldKind::Check { default: false })
                },
            ],
        }],
        table: None,
        actions: vec![
            action(Action::Save, "Save", true),
            action(Action::Discard, "Discard", true),
            action(Action::Delete, "Delete", false),
        ],
    }
}

/// The list of companies: two rows.
fn company_list() -> Snapshot {
    let row = |key: &str, abbr: &str| RowState {
        key: key.to_owned(),
        cells: vec![json!(key), json!(abbr)],
    };
    Snapshot {
        route: Route::List { record_type: "company".to_owned() },
        title: "Companies".to_owned(),
        busy: false,
        notice: None,
        sections: Vec::new(),
        table: Some(TableState {
            columns: vec![
                ColumnState {
                    field: "name".to_owned(),
                    label: "Name".to_owned(),
                    kind: FieldKind::Data { max_length: 140 },
                },
                ColumnState {
                    field: "abbr".to_owned(),
                    label: "Abbreviation".to_owned(),
                    kind: FieldKind::Data { max_length: 10 },
                },
            ],
            rows: vec![row("Acme Ltd", "AC"), row("Globex", "GX")],
            has_more: false,
        }),
        actions: vec![action(Action::New, "New", true)],
    }
}

/// The sign-in form.
fn sign_in_form() -> Snapshot {
    Snapshot {
        route: Route::SignIn,
        title: "Sign in".to_owned(),
        busy: false,
        notice: None,
        sections: vec![SectionState {
            label: None,
            fields: vec![
                field("tenant", "Tenant", FieldKind::Data { max_length: 140 }),
                field("email", "Email", FieldKind::Data { max_length: 140 }),
                FieldState {
                    secret: true,
                    ..field("password", "Password", FieldKind::Data { max_length: 140 })
                },
            ],
        }],
        table: None,
        actions: vec![action(Action::SignIn, "Sign in", true)],
    }
}

#[gpui_kit::test]
fn a_form_draws_its_title_fields_and_actions(cx: &mut TestAppContext) {
    let (window, _log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(TITLE_ID).label(), Some("Acme Ltd"));
        let name = window.find(field_id("company_name"));
        assert_eq!(name.label(), Some("Company name"));
        assert_eq!(name.value(), Some("Acme Ltd"));
        assert_eq!(window.find(field_id("is_group")).checked(), Some(true));
        assert_eq!(window.find(action_id(Action::Delete)).disabled(), Some(true));
        assert_ne!(window.find(action_id(Action::Save)).disabled(), Some(true));
    })
    .unwrap();
}

#[gpui_kit::test]
fn typing_into_a_text_field_sends_its_text(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("abbr"), cx);
        window.input("AC", cx);
    })
    .unwrap();
    // One command per edit, each with the text right after it.
    let expected = [
        Command::SetField { name: "abbr".to_owned(), value: json!("A") },
        Command::SetField { name: "abbr".to_owned(), value: json!("AC") },
    ];
    assert_eq!(log.borrow().commands, expected);
}

#[gpui_kit::test]
fn typing_into_a_number_field_sends_a_number(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("employees"), cx);
        window.input("12", cx);
    })
    .unwrap();
    let expected = Command::SetField { name: "employees".to_owned(), value: json!(12) };
    assert_eq!(log.borrow().commands.last(), Some(&expected));
}

#[gpui_kit::test]
fn clicking_a_checkbox_asks_for_the_other_value(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("is_group"), cx);
    })
    .unwrap();
    let expected = Command::SetField { name: "is_group".to_owned(), value: json!(false) };
    assert_eq!(log.borrow().commands, vec![expected]);
}

#[gpui_kit::test]
fn an_action_runs_its_request_and_hands_the_answer_back(cx: &mut TestAppContext) {
    let request = Request::Delete {
        path: "companies".to_owned(),
        record: RecordTarget::Id(7),
        expect: RecordVersion::new("1765612345678901"),
    };
    let effect = Effect { id: RequestId(7), request, retry_of: None };
    let script = Script { reply: Ok(vec![effect.clone()]), ..Script::showing(company_form()) };
    let (window, log) = open(cx, script);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(action_id(Action::Save), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let log = log.borrow();
    assert_eq!(log.commands, vec![Command::Invoke { action: Action::Save }]);
    assert_eq!(log.effects, vec![effect]);
    assert_eq!(log.events, vec![Event::Answered { id: RequestId(7), outcome: Ok(Answer::Done) }]);
}

#[gpui_kit::test]
fn a_disabled_action_sends_nothing(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(action_id(Action::Delete), cx);
    })
    .unwrap();
    assert_eq!(log.borrow().commands, Vec::new());
}

#[gpui_kit::test]
fn a_list_draws_its_rows_and_a_click_opens_one(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(company_list()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find((ROW_ID, 0usize)).label(), Some("Acme Ltd"));
        assert_eq!(window.find((ROW_ID, 1usize)).label(), Some("Globex"));
        window.click((ROW_ID, 1usize), cx);
    })
    .unwrap();
    assert_eq!(log.borrow().commands, vec![Command::OpenRow { key: "Globex".to_owned() }]);
}

#[gpui_kit::test]
fn a_refused_command_is_shown(cx: &mut TestAppContext) {
    let script = Script {
        reply: Err(CommandError::NotAvailable(Action::Save)),
        ..Script::showing(company_form())
    };
    let (window, _log) = open(cx, script);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(REFUSAL_ID).is_none());
        window.click(action_id(Action::Save), cx);
        let refusal = window.find(REFUSAL_ID);
        assert_eq!(refusal.role(), Some(Role::Alert));
        assert_eq!(refusal.label(), Some("that action is not available now"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn enter_on_the_sign_in_form_signs_in(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(sign_in_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("password"), cx);
        window.input("pw", cx);
        window.press("enter", cx);
    })
    .unwrap();
    let log = log.borrow();
    // The harness types both characters within one update, so the edits' events are handled
    // after both are applied; each must still carry the text of its own edit.
    let expected = [
        Command::SetField { name: "password".to_owned(), value: json!("p") },
        Command::SetField { name: "password".to_owned(), value: json!("pw") },
        Command::Invoke { action: Action::SignIn },
    ];
    assert_eq!(log.commands, expected);
}

#[gpui_kit::test]
fn a_busy_screen_shows_it_and_takes_no_typing(cx: &mut TestAppContext) {
    let snapshot = Snapshot { busy: true, ..company_form() };
    let (window, log) = open(cx, Script::showing(snapshot));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(BUSY_ID).visible());
        // A styled input reports no disabled flag to a snapshot (its native editor writes none;
        // gpui-kit's own `readonly_and_disabled_inputs_reject_native_typing` asserts
        // `disabled() == None`), so what a user sees is checked: typing changes nothing.
        window.click(field_id("company_name"), cx);
        window.input("ZZ", cx);
        assert_eq!(window.find(field_id("company_name")).value(), Some("Acme Ltd"));
    })
    .unwrap();
    // An enabled input would have sent each edit, busy or not: the scripted model takes all.
    assert_eq!(log.borrow().commands, Vec::new());
}

#[gpui_kit::test]
fn the_notice_and_a_fields_error_are_shown(cx: &mut TestAppContext) {
    let mut snapshot = company_form();
    snapshot.notice =
        Some(Notice { level: NoticeLevel::Error, text: "The company was not saved.".to_owned() });
    if let Some(abbr) = snapshot.sections[0].fields.get_mut(1) {
        abbr.error = Some("Must be filled.".to_owned());
    }
    let (window, _log) = open(cx, Script::showing(snapshot));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let notice = window.find(NOTICE_ID);
        assert_eq!(notice.role(), Some(Role::Alert));
        assert_eq!(notice.label(), Some("The company was not saved."));
        assert_eq!(window.find(field_error_id("abbr")).label(), Some("Must be filled."));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_number_typed_with_a_leading_zero_is_not_overwritten(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("employees"), cx);
        window.input("012", cx);
        window.render_frame(cx);
        // The model holds 12 and the text means 12: the user's `012` stays as typed.
        assert_eq!(window.find(field_id("employees")).value(), Some("012"));
    })
    .unwrap();
    let expected = [0, 1, 12]
        .map(|number| Command::SetField { name: "employees".to_owned(), value: json!(number) });
    assert_eq!(log.borrow().commands, expected);
}

#[gpui_kit::test]
fn discard_puts_back_what_the_model_holds(cx: &mut TestAppContext) {
    let (window, _log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("company_name"), cx);
        window.input("ZZ", cx);
        assert_ne!(window.find(field_id("company_name")).value(), Some("Acme Ltd"));
    })
    .unwrap();
    // The edits reach the model when the update ends, so Discard is clicked in its own.
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(action_id(Action::Discard), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(field_id("company_name")).value(), Some("Acme Ltd"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_sent_sign_in_form_empties_the_password(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(sign_in_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("password"), cx);
        window.input("pw", cx);
        window.click(action_id(Action::SignIn), cx);
        window.render_frame(cx);
        // A masked input reports no value, so the password's text is read through what typing
        // into it sends: only the new character, the sent password is gone.
        window.click(field_id("password"), cx);
        window.input("x", cx);
    })
    .unwrap();
    let expected = Command::SetField { name: "password".to_owned(), value: json!("x") };
    assert_eq!(log.borrow().commands.last(), Some(&expected));
}

/// A company's form after a save whose outcome is not known: every field read-only, and Retry,
/// Reload and Discard.
fn company_form_outcome_unknown() -> Snapshot {
    let mut snapshot = company_form();
    for field in snapshot.sections.iter_mut().flat_map(|section| section.fields.iter_mut()) {
        field.read_only = true;
    }
    snapshot.notice = Some(Notice {
        level: NoticeLevel::Error,
        text: "The save may or may not have been applied.".to_owned(),
    });
    snapshot.actions = vec![
        action(Action::Retry, "Retry", true),
        action(Action::Reload, "Reload", true),
        action(Action::Discard, "Discard", true),
    ];
    snapshot
}

#[gpui_kit::test]
fn retry_after_an_outcome_not_known_runs_the_same_write_as_a_retry(cx: &mut TestAppContext) {
    let save = Effect {
        id: RequestId(7),
        request: Request::Update {
            path: "companies".to_owned(),
            record: RecordTarget::Id(1),
            changes: serde_json::Map::from_iter([("abbr".to_owned(), json!("AC"))]),
            expect: RecordVersion::new("1765612345678901"),
        },
        retry_of: None,
    };
    let retry = Effect { id: RequestId(8), retry_of: Some(RequestId(7)), ..save.clone() };
    let script = Script {
        replies: vec![(Action::Save, vec![save.clone()]), (Action::Retry, vec![retry.clone()])],
        after_event: Some(company_form_outcome_unknown()),
        answer: Err(Failure::OutcomeUnknown),
        ..Script::showing(company_form())
    };
    let (window, log) = open(cx, script);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(action_id(Action::Retry)).is_none());
        window.click(action_id(Action::Save), cx);
    })
    .unwrap();
    // The backend's answer reaches the model, which now offers Retry.
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(action_id(Action::Save)).is_none());
        assert_ne!(window.find(action_id(Action::Retry)).disabled(), Some(true));
        window.click(action_id(Action::Retry), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let log = log.borrow();
    assert_eq!(
        log.commands,
        vec![Command::Invoke { action: Action::Save }, Command::Invoke { action: Action::Retry }]
    );
    assert_eq!(log.effects, vec![save, retry]);
    let unknown = |id| Event::Answered { id: RequestId(id), outcome: Err(Failure::OutcomeUnknown) };
    assert_eq!(log.events, vec![unknown(7), unknown(8)]);
}
