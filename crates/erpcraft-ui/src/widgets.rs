// SPDX-License-Identifier: AGPL-3.0-only
//! The input widgets the open screen's fields need, kept between frames, since a GPUI text
//! input or select holds its own editing state (the text being typed, the caret, the open
//! menu). That editing state is all they keep: every edit is sent at once as a
//! [`Command::SetField`], and the field's value is always the snapshot's.
//!
//! A widget is made when its field first appears, and all are dropped when the screen changes.
//! The snapshot's value is put into a widget only when it differs from the value last put
//! there, so text the screen refused (a number half typed) stays where the user is typing
//! instead of being overwritten on every frame.

use std::collections::HashMap;

use erpcraft_api::FieldKind;
use erpcraft_ui_model::{Command, FieldState, Route, Snapshot};
use gpui_kit::component::IndexPath;
use gpui_kit::component::input::{InputEditsEvent, InputEvent, InputState};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, Subscription, Window};
use serde_json::Value;

use crate::screens::Screens;
use crate::text::{self, Editor, TextForm};

/// The values of a choice, as the select widget holds them.
pub(crate) type Choices = Vec<String>;

/// A field's widget.
pub(crate) enum Widget {
    /// A one-line text input.
    Line(Entity<InputState>),
    /// A select among fixed values.
    Choice(Entity<SelectState<Choices>>),
}

/// A widget, the field type it was made for, and the value last put into it.
struct Held {
    widget: Widget,
    kind: FieldKind,
    /// The snapshot's value, as text, when it was last put into the widget.
    shown: String,
    /// Send the widget's edits (and Enter) as commands while the widget lives.
    _subscriptions: Vec<Subscription>,
}

/// The widgets of the open screen's fields, by field name.
#[derive(Default)]
pub(crate) struct FieldWidgets {
    /// The screen they belong to.
    route: Option<Route>,
    held: HashMap<String, Held>,
}

impl FieldWidgets {
    /// The widget of the field `name`; `None` for a checkbox, which needs none.
    pub(crate) fn widget(&self, name: &str) -> Option<&Widget> {
        self.held.get(name).map(|held| &held.widget)
    }

    /// Makes, keeps or drops widgets so there is one for each field of `snapshot` that needs
    /// one, holding the snapshot's value.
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
        self.held.retain(|name, held| {
            fields.iter().any(|field| &field.name == name && field.kind == held.kind)
        });
        for field in fields {
            if let Some(held) = self.held.get_mut(&field.name) {
                held.show(&field.value, window, cx);
            } else if let Some(held) = Held::new(field, window, cx) {
                self.held.insert(field.name.clone(), held);
            }
        }
    }
}

impl Held {
    /// The widget for `field`, holding its value; `None` when its input is a checkbox.
    fn new(field: &FieldState, window: &mut Window, cx: &mut Context<Screens>) -> Option<Self> {
        match text::editor_for(&field.kind) {
            Editor::Check => None,
            Editor::Line(_) => Some(line(field, window, cx)),
            Editor::Choice(_) => Some(choice(field, window, cx)),
        }
    }

    /// Puts `value` into the widget if it is not the value last put there.
    fn show(&mut self, value: &Value, window: &mut Window, cx: &mut Context<Screens>) {
        let text = text::shown_text(value);
        if text == self.shown {
            return;
        }
        match &self.widget {
            Widget::Line(input) => {
                // The user's own typing, taken by the screen, is already there: leave the caret.
                if input.read(cx).value() != text {
                    input.update(cx, |input, cx| input.set_value(text.as_str(), window, cx));
                }
            }
            Widget::Choice(select) => {
                let index = match &self.kind {
                    FieldKind::Select { options } => selected_index(options, value),
                    _ => None,
                };
                select.update(cx, |select, cx| select.set_selected_index(index, window, cx));
            }
        }
        self.shown = text;
    }
}

/// A text input for `field`, read in its type's text form: each edit is a `SetField`, and Enter
/// submits the screen's form.
fn line(field: &FieldState, window: &mut Window, cx: &mut Context<Screens>) -> Held {
    let form = match text::editor_for(&field.kind) {
        Editor::Line(form) => form,
        Editor::Choice(_) | Editor::Check => TextForm::Plain,
    };
    let shown = text::shown_text(&field.value);
    let initial = shown.clone();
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
            screens.dispatch(Command::SetField { name: name.clone(), value }, cx);
        },
    );
    let enter = submit_on_enter(&input, window, cx);
    let subscriptions = vec![edits, enter];
    Held {
        widget: Widget::Line(input),
        kind: field.kind.clone(),
        shown,
        _subscriptions: subscriptions,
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

/// Enter in `input` submits the screen's form.
fn submit_on_enter(
    input: &Entity<InputState>,
    window: &Window,
    cx: &mut Context<Screens>,
) -> Subscription {
    cx.subscribe_in(
        input,
        window,
        |screens: &mut Screens, _: &Entity<InputState>, event: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = event {
                screens.submit(cx);
            }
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
                    screens.dispatch(Command::SetField { name: name.clone(), value }, cx);
                }
            }
        },
    );
    Held {
        widget: Widget::Choice(select),
        kind: field.kind.clone(),
        shown: text::shown_text(&field.value),
        _subscriptions: vec![edits],
    }
}

/// Where `value` is among `choices`, if it is one of them.
fn selected_index(choices: &[String], value: &Value) -> Option<IndexPath> {
    let value = value.as_str()?;
    choices.iter().position(|choice| choice == value).map(IndexPath::new)
}
