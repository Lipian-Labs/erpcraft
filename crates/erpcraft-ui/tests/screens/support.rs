// SPDX-License-Identifier: AGPL-3.0-only
//! The scripted model and backend the views' tests open the screens on.

use std::cell::RefCell;
use std::rc::Rc;

use erpcraft_ui::{Backend, Outcome, PendingOutcome, ScreenModel, Screens};
use erpcraft_ui_model::{Action, Answer, Command, CommandError, Effect, Event, Snapshot};
use gpui_kit::base::Root;
use gpui_kit::{AppContext as _, TestAppContext, WindowHandle, px, size};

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
