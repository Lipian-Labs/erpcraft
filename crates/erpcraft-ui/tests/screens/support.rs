// SPDX-License-Identifier: AGPL-3.0-only
//! The scripted model and backend the views' tests open the screens on, and the snapshots they
//! show: a company's form, the list of companies and the sign-in form, written out by hand.

use std::cell::RefCell;
use std::rc::Rc;

use erpcraft_api::FieldKind;
use erpcraft_ui::{Backend, Outcome, PendingOutcome, ScreenModel, Screens};
use erpcraft_ui_model::{
    Action, ActionState, Answer, ColumnState, Command, CommandError, Effect, Event, FieldState,
    Route, RowState, SectionState, Snapshot, TableContent, TableState,
};
use gpui_kit::base::Root;
use gpui_kit::{AppContext as _, TestAppContext, WindowHandle, px, size};
use serde_json::{Value, json};

/// What reached the model and the backend.
#[derive(Default)]
pub struct Log {
    pub commands: Vec<Command>,
    pub events: Vec<Event>,
    pub effects: Vec<Effect>,
}

/// What the scripted model and backend answer.
pub struct Script {
    pub snapshot: Snapshot,
    pub reply: Result<Vec<Effect>, CommandError>,
    /// Actions answered with these effects in place of `reply`.
    pub replies: Vec<(Action, Vec<Effect>)>,
    /// The snapshot shown once an event has come, if it changes.
    pub after_event: Option<Snapshot>,
    pub answer: Outcome,
}

impl Script {
    /// A script showing `snapshot`, taking every command with no effect.
    pub fn showing(snapshot: Snapshot) -> Self {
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
pub fn open(cx: &mut TestAppContext, script: Script) -> (WindowHandle<Root>, Rc<RefCell<Log>>) {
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

pub fn field(name: &str, label: &str, kind: FieldKind) -> FieldState {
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

pub fn action(action: Action, label: &str, enabled: bool) -> ActionState {
    ActionState { action, label: label.to_owned(), enabled }
}

/// A company's form: a name, an abbreviation, a head count, a checkbox; Save, Discard and a
/// disabled Delete.
pub fn company_form() -> Snapshot {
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
pub fn company_list() -> Snapshot {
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
            content: TableContent::Rows,
        }),
        actions: vec![action(Action::New, "New", true)],
    }
}

/// The sign-in form.
pub fn sign_in_form() -> Snapshot {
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
