// SPDX-License-Identifier: AGPL-3.0-only
//! [`Screens`]: the root view. It holds the screen model and the backend, draws the model's
//! snapshot on every frame, sends every interaction through [`Screens::dispatch`], and runs the
//! effects the model asks for on GPUI's foreground executor, feeding each outcome back.

use erpcraft_ui_model::{
    Action, ActionState, Command, CommandError, Effect, Event, Route, Snapshot,
};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Window};
use serde_json::Value;

use crate::backend::Backend;
use crate::draw::Painter;
use crate::model::ScreenModel;
use crate::widgets::FieldWidgets;

/// The root view of ERPCraft's screens. Open it in a window (inside the library's root, as
/// `gpui_kit::open_window` does) after `gpui_kit::init`.
///
/// It keeps no application state of its own: what it draws is the model's snapshot, and what
/// it holds besides is the text inputs' editing state, the title last given to the window, and
/// the last refused command, shown until the next command is taken (the snapshot has no place
/// for a refusal, since a refused command changes nothing in the model).
pub struct Screens {
    model: Box<dyn ScreenModel>,
    backend: Box<dyn Backend>,
    widgets: FieldWidgets,
    refusal: Option<CommandError>,
    window_title: Option<String>,
}

impl Screens {
    /// Screens drawn from `model` (the application's [`erpcraft_ui_model::Shell`]), whose
    /// requests `backend` makes.
    pub fn new(model: impl ScreenModel, backend: impl Backend) -> Self {
        Self {
            model: Box::new(model),
            backend: Box::new(backend),
            widgets: FieldWidgets::default(),
            refusal: None,
            window_title: None,
        }
    }

    /// What the open screen shows now.
    pub fn snapshot(&self) -> Snapshot {
        self.model.snapshot()
    }

    /// Sends `command` to the model: the one way in for buttons, keys, typing and rows. Its
    /// effects are run; a refusal is shown, and stays until a later command is taken.
    pub fn dispatch(&mut self, command: Command, cx: &mut Context<Self>) {
        self.take(command, cx);
    }

    /// An edit typed or chosen in a field's widget: sent as `SetField`, and when the model takes
    /// it, the widget remembers the value the model now holds, so the snapshot's value is not
    /// pushed back over what the user is typing.
    pub(crate) fn set_field(&mut self, name: String, value: Value, cx: &mut Context<Self>) {
        let command = Command::SetField { name: name.clone(), value };
        if self.take(command, cx) {
            let held = field_value(&self.model.snapshot(), &name).unwrap_or(Value::Null);
            self.widgets.know(&name, held);
        }
    }

    /// The user left the field `name` (its input lost the focus): sent as `LeaveField`, whose
    /// effects are run (the sign-in form asks which ways the tenant signs in). A refusal is not
    /// shown: leaving a field is not something the user asked for, so it is no error of theirs,
    /// and a refusal changes nothing in the model. What the inputs hold is kept.
    pub(crate) fn leave_field(&mut self, name: String, cx: &mut Context<Self>) {
        if let Ok(effects) = self.model.dispatch(Command::LeaveField { name }) {
            self.run(effects, cx);
            cx.notify();
        }
    }

    /// Sends `command` to the model and runs its effects; shows a refusal. True when the model
    /// took it. Any command taken other than an edit or leaving a field consumes or drops what
    /// secret inputs hold.
    fn take(&mut self, command: Command, cx: &mut Context<Self>) -> bool {
        let is_edit = matches!(command, Command::SetField { .. } | Command::LeaveField { .. });
        let taken = match self.model.dispatch(command) {
            Ok(effects) => {
                self.refusal = None;
                self.run(effects, cx);
                true
            }
            Err(refusal) => {
                self.refusal = Some(refusal);
                false
            }
        };
        if taken && !is_edit {
            self.widgets.drop_secrets();
        }
        cx.notify();
        taken
    }

    /// Gives `event` to the model (an outcome, or a change the server announced) and runs the
    /// effects that follow.
    pub fn handle(&mut self, event: Event, cx: &mut Context<Self>) {
        let effects = self.model.handle(event);
        self.run(effects, cx);
        cx.notify();
    }

    /// Enter in an input: on the sign-in form it sends the form, with the directory when the
    /// form offers that enabled, else with the password; at a two-factor sign-in's code step,
    /// the code, the way the form offers. On the two-factor screen it sends the step's set-up or
    /// confirm, and does nothing where the step offers no single sending action.
    pub(crate) fn submit(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.model.snapshot();
        let action = match snapshot.route {
            Route::SignIn => Some(enter_action(&snapshot.actions)),
            Route::TwoFactor => two_factor_enter_action(&snapshot.actions),
            _ => None,
        };
        if let Some(action) = action {
            self.dispatch(Command::Invoke { action }, cx);
        }
    }

    /// Starts each effect through the backend; each outcome comes back through
    /// [`Screens::handle`] on the foreground executor. An outcome that arrives after the view
    /// was closed is dropped.
    fn run(&mut self, effects: Vec<Effect>, cx: &mut Context<Self>) {
        for effect in effects {
            let id = effect.id;
            let pending = self.backend.run(effect);
            cx.spawn(async move |screens, cx| {
                let outcome = pending.await;
                let event = Event::Answered { id, outcome };
                // An error here means the view is gone, and nobody waits for the outcome.
                let _closed = screens.update(cx, |screens, cx| screens.handle(event, cx));
            })
            .detach();
        }
    }
}

impl Render for Screens {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.model.snapshot();
        self.widgets.sync(&snapshot, window, cx);
        if self.window_title.as_deref() != Some(snapshot.title.as_str()) {
            window.set_window_title(&snapshot.title);
            self.window_title = Some(snapshot.title.clone());
        }
        let painter = Painter::new(&snapshot, &self.widgets, self.refusal.as_ref());
        painter.screen(cx)
    }
}

/// What Enter does on the sign-in form: the directory's button when it is drawn enabled (the
/// user name and password are filled), otherwise the password's, as before directories. At the
/// code step of a two-factor sign-in only one of the two is listed (as Continue, sending the
/// code the way the password went): that one, enabled or not, so a code not filled yet is
/// refused as the form's own action rather than as one it does not offer.
fn enter_action(actions: &[ActionState]) -> Action {
    let is_listed = |action: Action| actions.iter().any(|state| state.action == action);
    let has_directory =
        actions.iter().any(|state| state.action == Action::SignInWithDirectory && state.enabled);
    let only_directory = is_listed(Action::SignInWithDirectory) && !is_listed(Action::SignIn);
    if has_directory || only_directory { Action::SignInWithDirectory } else { Action::SignIn }
}

/// What Enter does on the two-factor screen: the step's sending action when it lists exactly one
/// of set-up and confirm, enabled or not (as at the sign-in form's code step, so a step not
/// filled yet is refused as its own action); nothing otherwise, as where the step offers new
/// recovery codes and turning the factor off, since Enter could not know which was meant.
fn two_factor_enter_action(actions: &[ActionState]) -> Option<Action> {
    let mut sending = actions
        .iter()
        .map(|state| state.action)
        .filter(|action| matches!(action, Action::SetUpTwoFactor | Action::ConfirmTwoFactor));
    let first = sending.next()?;
    sending.next().is_none().then_some(first)
}

/// The value `snapshot` shows for the field `name`, if it has one.
fn field_value(snapshot: &Snapshot, name: &str) -> Option<Value> {
    snapshot
        .sections
        .iter()
        .flat_map(|section| section.fields.iter())
        .find(|field| field.name == name)
        .map(|field| field.value.clone())
}
