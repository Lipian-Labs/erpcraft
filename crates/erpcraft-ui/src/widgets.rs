// SPDX-License-Identifier: AGPL-3.0-only
//! The input widgets the open screen's fields need, kept between frames, since a GPUI text
//! input or select holds its own editing state (the text being typed, the caret, the open
//! menu). That editing state is all they keep: every edit is sent at once as a
//! [`erpcraft_ui_model::Command::SetField`], and the field's value is always the snapshot's.
//!
//! A widget is made when its field first appears, made again when its field's kind or `secret`
//! flag changes (a text input's masking is set when it is made), and all are dropped when the
//! screen changes. When every field of the open screen gives way to others on the same screen
//! (the sign-in form's code step, and Cancel back from it, the two-factor screen's steps), the
//! first new text input the user may type into is focused. A read-only value of several lines
//! (the recovery codes) gets a read-only text area, made again when the field stops being one.
//! Each widget remembers the value the model is known to hold for its field: the snapshot's
//! value when the widget was made or last filled, and the snapshot's value right after each of
//! the user's edits the model took. The snapshot's value is put into the widget whenever it
//! differs from that remembered value (a Discard, a record loaded again), and never while it
//! equals it, so typing is not overwritten mid-edit. Before putting it in, the widget's text is
//! read back through the same text-to-value mapping the edits use: text that already means
//! that value (`012` for 12) is left alone.
//!
//! A secret's value never comes back in a snapshot, so the model cannot say when it dropped
//! one. A secret input is emptied whenever the screen takes a command other than an edit or
//! leaving a field (sending the sign-in form takes the password with it), as the model's own
//! form is.

use std::collections::HashMap;

use erpcraft_api::FieldKind;
use erpcraft_ui_model::{FieldState, Route, Snapshot};
use gpui_kit::component::IndexPath;
use gpui_kit::component::input::{InputEditsEvent, InputEvent, InputState, TextareaState};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Subscription, Window};
use serde_json::Value;

use crate::screens::Screens;
use crate::text::{self, Editor, TextForm};

/// The values of a choice, as the select widget holds them.
pub(crate) type Choices = Vec<String>;

/// The fewest and the most lines a read-only text area of several lines shows at once; past the
/// most it scrolls. Ten recovery codes fit.
const LINES_MIN_ROWS: usize = 2;
const LINES_MAX_ROWS: usize = 12;

/// A field's widget.
pub(crate) enum Widget {
    /// A one-line text input.
    Line(Entity<InputState>),
    /// A read-only text area for a value of several lines, its text selectable and copyable.
    Lines(Entity<TextareaState>),
    /// A select among fixed values.
    Choice(Entity<SelectState<Choices>>),
}

/// A widget, the field it was made for, and the value the model is known to hold for it.
struct Held {
    widget: Widget,
    kind: FieldKind,
    /// Whether the field is a secret, whose value the snapshot never carries.
    secret: bool,
    /// The value the model is known to hold for the field.
    known: Value,
    /// Send the widget's edits (and Enter) as commands while the widget lives.
    _subscriptions: Vec<Subscription>,
}

/// The widgets of the open screen's fields, by field name.
#[derive(Default)]
pub(crate) struct FieldWidgets {
    /// The screen they belong to.
    route: Option<Route>,
    held: HashMap<String, Held>,
    /// Set when the screen took a command that consumes or drops secrets; the next frame
    /// empties the secret inputs.
    secrets_dropped: bool,
}

impl FieldWidgets {
    /// The widget of the field `name`; `None` for a checkbox, which needs none.
    pub(crate) fn widget(&self, name: &str) -> Option<&Widget> {
        self.held.get(name).map(|held| &held.widget)
    }

    /// Remembers that the model holds `value` for the field `name`, after an edit it took.
    pub(crate) fn know(&mut self, name: &str, value: Value) {
        if let Some(held) = self.held.get_mut(name) {
            held.known = value;
        }
    }

    /// Notes that the screen took a command that consumes or drops what secret inputs hold.
    pub(crate) fn drop_secrets(&mut self) {
        self.secrets_dropped = true;
    }

    /// Makes, keeps or drops widgets so there is one for each field of `snapshot` that needs
    /// one, holding the snapshot's value. When the open screen's fields were all replaced by
    /// others (the sign-in form turning to its code step, and back), the first new text input
    /// the user may type into takes the focus, so the user types on without reaching for the
    /// mouse.
    pub(crate) fn sync(
        &mut self,
        snapshot: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Screens>,
    ) {
        if self.route.as_ref() != Some(&snapshot.route) {
            self.held.clear();
            self.route = Some(snapshot.route.clone());
        }
        let fields: Vec<&FieldState> =
            snapshot.sections.iter().flat_map(|section| section.fields.iter()).collect();
        let had_widgets = !self.held.is_empty();
        self.held.retain(|name, held| fields.iter().any(|field| held.is_for(name, field)));
        let mut should_focus = had_widgets && self.held.is_empty();
        if std::mem::take(&mut self.secrets_dropped) {
            for held in self.held.values_mut().filter(|held| held.secret) {
                held.empty(window, cx);
            }
        }
        for field in fields {
            if let Some(held) = self.held.get_mut(&field.name) {
                held.show(&field.value, window, cx);
            } else if let Some(held) = Held::new(field, window, cx) {
                if should_focus
                    && !field.read_only
                    && let Widget::Line(input) = &held.widget
                {
                    input.update(cx, |input, cx| input.focus(window, cx));
                    should_focus = false;
                }
                self.held.insert(field.name.clone(), held);
            }
        }
    }
}

impl Held {
    /// Whether this widget, kept for the field `name`, still fits `field`: the same name, kind
    /// and `secret` flag, and several lines or one. A field that turns secret, or stops being
    /// one, needs a widget made with the other masking. Another greatest length changes nothing
    /// of the widget, and must not empty it: the password field's grows once the tenant is known
    /// to have a directory.
    fn is_for(&self, name: &str, field: &FieldState) -> bool {
        let is_same_kind = match (&field.kind, &self.kind) {
            (FieldKind::Data { .. }, FieldKind::Data { .. }) => true,
            (new, held) => new == held,
        };
        let is_lines = matches!(self.widget, Widget::Lines(_));
        let is_same_shape = text::is_multi_line(field) == is_lines;
        field.name == name && is_same_kind && field.secret == self.secret && is_same_shape
    }

    /// The widget for `field`, holding its value; `None` when its input is a checkbox.
    fn new(field: &FieldState, window: &mut Window, cx: &mut Context<Screens>) -> Option<Self> {
        match text::editor_for(&field.kind) {
            Editor::Check => None,
            Editor::Line(_) if text::is_multi_line(field) => Some(lines(field, window, cx)),
            Editor::Line(_) => Some(line(field, window, cx)),
            Editor::Choice(_) => Some(choice(field, window, cx)),
        }
    }

    /// Puts the snapshot's `value` into the widget if it is not what the model is known to
    /// hold, unless the widget's text already means it.
    fn show(&mut self, value: &Value, window: &mut Window, cx: &mut Context<Screens>) {
        if *value == self.known {
            return;
        }
        match &self.widget {
            Widget::Line(input) => {
                let typed = text::typed_value(line_form(&self.kind), &input.read(cx).value());
                if typed != *value {
                    let text = text::shown_text(value);
                    input.update(cx, |input, cx| input.set_value(text.as_str(), window, cx));
                }
            }
            Widget::Lines(area) => {
                let text = text::lines_text(value);
                area.update(cx, |area, cx| area.set_value(text.as_str(), window, cx));
            }
            Widget::Choice(select) => {
                let index = match &self.kind {
                    FieldKind::Select { options } => selected_index(options, value),
                    _ => None,
                };
                select.update(cx, |select, cx| select.set_selected_index(index, window, cx));
            }
        }
        self.known = value.clone();
    }

    /// Empties a text input: a secret the model no longer holds.
    fn empty(&mut self, window: &mut Window, cx: &mut Context<Screens>) {
        if let Widget::Line(input) = &self.widget
            && !input.read(cx).value().is_empty()
        {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.known = Value::Null;
    }
}

/// How the text of a text input for a field of `kind` becomes a value.
fn line_form(kind: &FieldKind) -> TextForm {
    match text::editor_for(kind) {
        Editor::Line(form) => form,
        Editor::Choice(_) | Editor::Check => TextForm::Plain,
    }
}

/// A text input for `field`, read in its type's text form: each edit is a `SetField`, Enter
/// submits the screen's form, and losing the focus is a `LeaveField`.
fn line(field: &FieldState, window: &mut Window, cx: &mut Context<Screens>) -> Held {
    let form = line_form(&field.kind);
    let initial = text::shown_text(&field.value);
    let secret = field.secret;
    let hint = text::placeholder(&field.kind);
    let input = cx.new(|cx| {
        let state = InputState::new(window, cx).masked(secret).default_value(initial);
        match hint {
            Some(hint) => state.placeholder(hint),
            None => state,
        }
    });
    let name = field.name.clone();
    let edits = cx.subscribe_in(
        &input,
        window,
        move |screens: &mut Screens, input: &Entity<InputState>, event: &InputEditsEvent, _, cx| {
            let value = text::typed_value(form, &edited_text(event, input, cx));
            screens.set_field(name.clone(), value, cx);
        },
    );
    let enter = enter_and_blur(&input, field.name.clone(), window, cx);
    Held {
        widget: Widget::Line(input),
        kind: field.kind.clone(),
        secret,
        known: field.value.clone(),
        _subscriptions: vec![edits, enter],
    }
}

/// A read-only text area for `field`, a value of several lines: nothing typed into it is
/// taken, so it sends nothing, but its text can be selected and copied (the recovery codes, to
/// be saved).
fn lines(field: &FieldState, window: &mut Window, cx: &mut Context<Screens>) -> Held {
    let initial = text::lines_text(&field.value);
    let area = cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(LINES_MIN_ROWS, LINES_MAX_ROWS)
            .default_value(initial)
    });
    Held {
        widget: Widget::Lines(area),
        kind: field.kind.clone(),
        secret: false,
        known: field.value.clone(),
        _subscriptions: Vec::new(),
    }
}

/// The text right after the edits of `event`, not the input's text now. When updates are
/// queued (several keys within one update), the later edits are already applied by the time an
/// event is handled, and reading the input would send the final text for every edit
/// (`InputEditsEvent`'s documentation, gpui-base `src/input/base/state.rs`). An event with no
/// edits falls back to the input's text.
fn edited_text(
    event: &InputEditsEvent,
    input: &Entity<InputState>,
    cx: &Context<Screens>,
) -> String {
    match event.edits().last() {
        Some((_, after)) => after.to_string(),
        None => input.read(cx).value().to_string(),
    }
}

/// Enter in `input` submits the screen's form; `input` losing the focus is a `LeaveField` for
/// the field `name`.
fn enter_and_blur(
    input: &Entity<InputState>,
    name: String,
    window: &Window,
    cx: &mut Context<Screens>,
) -> Subscription {
    cx.subscribe_in(
        input,
        window,
        move |screens: &mut Screens, _: &Entity<InputState>, event: &InputEvent, _, cx| match event
        {
            InputEvent::PressEnter { .. } => screens.submit(cx),
            InputEvent::Blur => screens.leave_field(name.clone(), cx),
            InputEvent::Change | InputEvent::Focus => {}
        },
    )
}

/// A select for `field` among its type's options: a confirmed choice is a `SetField`, clearing
/// it sends `null`.
fn choice(field: &FieldState, window: &mut Window, cx: &mut Context<Screens>) -> Held {
    let choices = match &field.kind {
        FieldKind::Select { options } => options.clone(),
        _ => Choices::new(),
    };
    let selected = selected_index(&choices, &field.value);
    let select = cx.new(|cx| SelectState::new(choices, selected, window, cx));
    let name = field.name.clone();
    let edits = cx.subscribe_in(
        &select,
        window,
        move |screens: &mut Screens,
              _: &Entity<SelectState<Choices>>,
              event: &SelectEvent<Choices>,
              _,
              cx| {
            match event {
                SelectEvent::Confirm(choice) => {
                    let value = choice.clone().map_or(Value::Null, Value::String);
                    screens.set_field(name.clone(), value, cx);
                }
            }
        },
    );
    Held {
        widget: Widget::Choice(select),
        kind: field.kind.clone(),
        secret: field.secret,
        known: field.value.clone(),
        _subscriptions: vec![edits],
    }
}

/// Where `value` is among `choices`, if it is one of them.
fn selected_index(choices: &[String], value: &Value) -> Option<IndexPath> {
    let value = value.as_str()?;
    choices.iter().position(|choice| choice == value).map(IndexPath::new)
}
