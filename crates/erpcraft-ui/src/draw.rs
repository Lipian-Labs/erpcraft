// SPDX-License-Identifier: AGPL-3.0-only
//! Drawing one frame of the screens from a [`Snapshot`]: the title, the busy indicator, the
//! notice and the last refusal, the sections of fields, the table, and the actions. Elements
//! come out in the snapshot's order, so Tab moves through the fields, then the rows, then the
//! actions, as the snapshot lists them.

use erpcraft_ui_model::{
    Action, ActionState, Command, CommandError, FieldState, Notice, NoticeLevel, RowState,
    SectionState, Snapshot, TableContent, TableState,
};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, Textarea, TextareaState};
use gpui_kit::component::select::Select;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Context, Div, Entity, FontWeight, KeyDownEvent, Role, Stateful,
    TestSupportExt as _, div,
};
use serde_json::Value;

use crate::ids::{
    BUSY_ID, EMPTY_TABLE_ID, MORE_ROWS_ID, NOTICE_ID, REFUSAL_ID, ROW_ID, TITLE_ID, action_id,
    field_error_id, field_id,
};
use crate::qr;
use crate::screens::Screens;
use crate::text::{self, Editor};
use crate::widgets::{FieldWidgets, Widget};

/// The id of the scrolling area that holds the whole screen.
const SCREEN_ID: &str = "screen";
/// The key that opens a focused row, as GPUI names it.
const ENTER_KEY: &str = "enter";

/// One frame's drawing: the snapshot, the widgets holding its fields' editing state, and the
/// last refusal.
pub(crate) struct Painter<'frame> {
    snapshot: &'frame Snapshot,
    widgets: &'frame FieldWidgets,
    refusal: Option<&'frame CommandError>,
}

impl<'frame> Painter<'frame> {
    /// A painter for `snapshot`.
    pub(crate) fn new(
        snapshot: &'frame Snapshot,
        widgets: &'frame FieldWidgets,
        refusal: Option<&'frame CommandError>,
    ) -> Self {
        Self { snapshot, widgets, refusal }
    }

    /// The whole screen.
    pub(crate) fn screen(&self, cx: &Context<Screens>) -> Stateful<Div> {
        let theme = cx.theme();
        let (background, foreground) = (theme.background, theme.foreground);
        let snapshot = self.snapshot;
        div()
            .id(SCREEN_ID)
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(background)
            .text_color(foreground)
            .child(title(&snapshot.title))
            .when(snapshot.busy, |screen| screen.child(busy()))
            .when_some(snapshot.notice.as_ref(), |screen, notice| {
                screen.child(notice_line(notice, cx))
            })
            .when_some(self.refusal, |screen, refusal| screen.child(refusal_line(refusal, cx)))
            .children(snapshot.sections.iter().map(|section| self.section(section, cx)))
            .when_some(snapshot.table.as_ref(), |screen, table| screen.child(table_view(table, cx)))
            .child(toolbar(&snapshot.actions, cx))
    }

    /// A section: its heading, then its fields.
    fn section(&self, section: &SectionState, cx: &Context<Screens>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when_some(section.label.clone(), |heading, label| {
                heading.child(div().font_weight(FontWeight::SEMIBOLD).child(label))
            })
            .children(section.fields.iter().map(|field| self.field(field, cx)))
    }

    /// A field: its label (a checkbox carries its own), its input, the QR code of its value when
    /// it is `scannable` (the input stays, so the value can still be copied), and what is wrong
    /// with it.
    fn field(&self, field: &FieldState, cx: &Context<Screens>) -> Div {
        let danger = cx.theme().danger;
        let is_check = text::editor_for(&field.kind) == Editor::Check;
        let label = text::shown_label(&field.label, field.required);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when(!is_check, |column| column.child(div().text_sm().child(label)))
            .child(self.editor(field, cx))
            .when_some(qr::field_code(field), |column, code| column.child(code))
            .when_some(field.error.clone(), |column, error| {
                column.child(
                    div()
                        .id(field_error_id(&field.name))
                        .role(Role::Status)
                        .test_support()
                        .aria_label(error.clone())
                        .text_sm()
                        .text_color(danger)
                        .child(error),
                )
            })
    }

    /// A field's input, picked by its type: a checkbox, a select, a text input, or a text area
    /// for a read-only value of several lines. A read-only text input or area is drawn read-only,
    /// not disabled, so its text can still be selected and copied (a secret to put in an app,
    /// recovery codes to save); a checkbox or select that may not be changed is disabled.
    fn editor(&self, field: &FieldState, cx: &Context<Screens>) -> AnyElement {
        let read_only = field.read_only || text::always_read_only(&field.kind);
        let disabled = self.snapshot.busy || read_only;
        if text::editor_for(&field.kind) == Editor::Check {
            return checkbox(field, disabled, cx);
        }
        let id = field_id(&field.name);
        let name = text::accessible_name(&field.label, field.required);
        match self.widgets.widget(&field.name) {
            Some(Widget::Line(input)) => Input::new(input)
                .id(id)
                .aria_label(name)
                .readonly(read_only)
                .disabled(self.snapshot.busy && !read_only)
                .into_any_element(),
            Some(Widget::Lines(area)) => lines_view(area, id, name),
            Some(Widget::Choice(select)) => Select::new(select)
                .id(id)
                .accessibility_label(name)
                .disabled(disabled)
                .into_any_element(),
            // Not reached. `Screens::render` syncs the widgets with this very snapshot before it
            // makes the painter, and the sync keeps or makes a widget, by name, for every field
            // that is not a checkbox (`Held::new` gives one for every other editor). The arm
            // stays because the widgets are found by name in a map, which the type cannot rule
            // out; tying each field to its widget by type would cost more than this one arm.
            None => div().into_any_element(),
        }
    }
}

/// A read-only value of several lines: a read-only text area, inside a frame that carries the
/// field's id and accessible name (a text area takes no element id of its own).
fn lines_view(area: &Entity<TextareaState>, id: String, name: String) -> AnyElement {
    div()
        .id(id)
        .role(Role::Group)
        .test_support()
        .aria_label(name.clone())
        .child(Textarea::new(area).aria_label(name).readonly(true))
        .into_any_element()
}

/// The screen's title.
fn title(title: &str) -> impl IntoElement {
    div()
        .id(TITLE_ID)
        .role(Role::Heading)
        .test_support()
        .aria_label(title.to_owned())
        .text_xl()
        .font_weight(FontWeight::BOLD)
        .child(title.to_owned())
}

/// The busy indicator.
fn busy() -> impl IntoElement {
    div()
        .id(BUSY_ID)
        .role(Role::ProgressIndicator)
        .test_support()
        .aria_label(text::BUSY_TEXT)
        .text_sm()
        .child(text::BUSY_TEXT)
}

/// The snapshot's notice, coloured by its level.
fn notice_line(notice: &Notice, cx: &Context<Screens>) -> impl IntoElement {
    let theme = cx.theme();
    let (role, color) = match notice.level {
        NoticeLevel::Info => (Role::Status, theme.foreground),
        NoticeLevel::Error => (Role::Alert, theme.danger),
    };
    div()
        .id(NOTICE_ID)
        .role(role)
        .test_support()
        .aria_label(notice.text.clone())
        .text_color(color)
        .child(notice.text.clone())
}

/// Why the last command was refused.
fn refusal_line(refusal: &CommandError, cx: &Context<Screens>) -> impl IntoElement {
    let danger = cx.theme().danger;
    let text = refusal.to_string();
    div()
        .id(REFUSAL_ID)
        .role(Role::Alert)
        .test_support()
        .aria_label(text.clone())
        .text_color(danger)
        .child(text)
}

/// A checkbox for `field`, carrying its own label (marked, and named as required, when it must
/// be filled): a click asks for the other value, sent as a `SetField`.
fn checkbox(field: &FieldState, disabled: bool, cx: &Context<Screens>) -> AnyElement {
    let name = field.name.clone();
    Checkbox::new(field_id(&field.name))
        .label(text::shown_label(&field.label, field.required))
        .accessibility_label(text::accessible_name(&field.label, field.required))
        .checked(field.value.as_bool().unwrap_or(false))
        .disabled(disabled)
        .on_change(cx.listener(move |screens, checked: &bool, _, cx| {
            let value = Value::Bool(*checked);
            screens.dispatch(Command::SetField { name: name.clone(), value }, cx);
        }))
        .into_any_element()
}

/// The table: a heading row, then a row per record, each opened by a click or by Enter. It says
/// it is empty only when the model says a load finished with no rows: while the rows are still
/// coming the busy indicator speaks for it, and after a failed load the notice does. Under the
/// rows it says so when the model has more than it shows.
fn table_view(table: &TableState, cx: &Context<Screens>) -> Div {
    let border = cx.theme().border;
    let heading = div()
        .flex()
        .gap_4()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(border)
        .font_weight(FontWeight::SEMIBOLD)
        .children(table.columns.iter().map(|column| cell(column.label.clone())));
    div()
        .flex()
        .flex_col()
        .child(heading)
        .children(table.rows.iter().enumerate().map(|(index, row)| table_row(index, row, cx)))
        .when(table.content == TableContent::Empty, |rows| rows.child(empty_table()))
        .when(table.has_more, |rows| rows.child(more_rows()))
}

/// What an empty table says.
fn empty_table() -> impl IntoElement {
    div()
        .id(EMPTY_TABLE_ID)
        .role(Role::Status)
        .test_support()
        .aria_label(text::EMPTY_TABLE_TEXT)
        .px_2()
        .child(text::EMPTY_TABLE_TEXT)
}

/// What a table says when the model has more rows than it shows, beside the Load more action.
fn more_rows() -> impl IntoElement {
    div()
        .id(MORE_ROWS_ID)
        .role(Role::Status)
        .test_support()
        .aria_label(text::MORE_ROWS_TEXT)
        .px_2()
        .text_sm()
        .child(text::MORE_ROWS_TEXT)
}

/// One row of the table. It is a tab stop; a click or Enter sends `OpenRow` with its key.
fn table_row(index: usize, row: &RowState, cx: &Context<Screens>) -> impl IntoElement {
    let hover = cx.theme().list_hover;
    let clicked = row.key.clone();
    let entered = row.key.clone();
    div()
        .id((ROW_ID, index))
        .role(Role::Row)
        .test_support()
        .tab_index(0)
        .aria_label(row.key.clone())
        .flex()
        .gap_4()
        .px_2()
        .py_1()
        .cursor_pointer()
        .hover(|style| style.bg(hover))
        .focus(|style| style.bg(hover))
        .on_click(cx.listener(move |screens, _: &ClickEvent, _, cx| {
            screens.dispatch(Command::OpenRow { key: clicked.clone() }, cx);
        }))
        .on_key_down(cx.listener(move |screens, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == ENTER_KEY {
                screens.dispatch(Command::OpenRow { key: entered.clone() }, cx);
            }
        }))
        .children(row.cells.iter().map(|value| cell(text::cell_text(value))))
}

/// A cell of the table, sharing the row's width with the others.
fn cell(text: String) -> Div {
    div().flex_1().min_w_0().overflow_hidden().child(text)
}

/// The actions, in the snapshot's order; one that is not enabled is drawn disabled. Save is the
/// primary button, and so is the first way of signing in the screen lists (the password, or the
/// provider when the tenant puts it first), and the two-factor screen's sending actions.
fn toolbar(actions: &[ActionState], cx: &Context<Screens>) -> Div {
    let first_sign_in = actions.iter().map(|state| state.action).find(|action| is_sign_in(*action));
    div().flex().gap_2().children(actions.iter().map(|state| {
        let primary = state.action == Action::Save
            || Some(state.action) == first_sign_in
            || sends_two_factor(state.action);
        action_button(state, primary, cx)
    }))
}

/// Whether `action` sends the two-factor screen's form to set the factor up, confirm it or get
/// new recovery codes. Turning it off is drawn as a danger, as Delete is.
fn sends_two_factor(action: Action) -> bool {
    matches!(action, Action::SetUpTwoFactor | Action::ConfirmTwoFactor | Action::NewRecoveryCodes)
}

/// Whether `action` signs in.
fn is_sign_in(action: Action) -> bool {
    matches!(action, Action::SignIn | Action::SignInWithProvider | Action::SignInWithDirectory)
}

/// The button of one action: a click sends `Invoke`.
fn action_button(state: &ActionState, primary: bool, cx: &Context<Screens>) -> Button {
    let action = state.action;
    Button::new(action_id(action))
        .label(state.label.clone())
        .disabled(!state.enabled)
        .when(primary, |button| button.primary())
        .when(matches!(action, Action::Delete | Action::TurnOffTwoFactor), |button| button.danger())
        .on_click(cx.listener(move |screens, _: &ClickEvent, _, cx| {
            screens.dispatch(Command::Invoke { action }, cx);
        }))
}
