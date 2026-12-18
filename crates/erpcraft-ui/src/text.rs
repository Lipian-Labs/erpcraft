// SPDX-License-Identifier: AGPL-3.0-only
//! The words the screens draw beyond the snapshot's own, which input a field gets, how its
//! value is shown as text, and how the text typed into it becomes the JSON value
//! [`erpcraft_ui_model::Command::SetField`] carries. Pure functions: no window, no state.

use erpcraft_api::FieldKind;
use erpcraft_ui_model::FieldState;
use serde_json::Value;

/// What the busy indicator says.
pub(crate) const BUSY_TEXT: &str = "Working…";
/// What a table says when a load of it finished with no rows.
pub(crate) const EMPTY_TABLE_TEXT: &str = "Nothing here yet.";
/// What a table says when the model has more rows than it shows.
pub(crate) const MORE_ROWS_TEXT: &str = "There are more rows to load.";
/// The accessible name of the QR code drawn under a scannable field.
pub(crate) const QR_CODE_TEXT: &str = "QR code to scan with your authenticator app";
/// What follows the visible label of a field that must be filled.
const REQUIRED_MARK: &str = " *";
/// What follows the accessible name of a field that must be filled.
const REQUIRED_NAME: &str = ", required";

/// The label drawn for a field: its label, marked when it must be filled.
pub(crate) fn shown_label(label: &str, required: bool) -> String {
    if required { format!("{label}{REQUIRED_MARK}") } else { label.to_owned() }
}

/// The name assistive technology announces for a field's input: its label, saying when it must
/// be filled. GPUI Kit 0.13.0 has no "required" property for any element, and its input and
/// select take no accessible description, so the name says it, as the visible mark does; a
/// checkbox's name says it the same way, so every kind reads alike.
pub(crate) fn accessible_name(label: &str, required: bool) -> String {
    if required { format!("{label}{REQUIRED_NAME}") } else { label.to_owned() }
}

/// The input a field is drawn with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Editor {
    /// A one-line text input whose text is read in the given form.
    Line(TextForm),
    /// A choice among fixed values.
    Choice(Vec<String>),
    /// A checkbox.
    Check,
}

/// How the text of a [`Editor::Line`] becomes a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextForm {
    /// The text itself, as a JSON string.
    Plain,
    /// A whole number; text that is not one is sent as typed, for the screen to refuse.
    Integer,
    /// JSON, for the kinds with no widget of their own yet (child rows, unknown kinds); text
    /// that is not JSON is sent as a string, for the screen to refuse.
    Json,
}

/// The input for a field of `kind`.
pub(crate) fn editor_for(kind: &FieldKind) -> Editor {
    match kind {
        FieldKind::Data { .. }
        | FieldKind::Text
        | FieldKind::Link { .. }
        | FieldKind::Currency { .. }
        | FieldKind::Date => Editor::Line(TextForm::Plain),
        FieldKind::Int => Editor::Line(TextForm::Integer),
        FieldKind::Check { .. } => Editor::Check,
        FieldKind::Select { options } => Editor::Choice(options.clone()),
        FieldKind::Table { .. } | FieldKind::Unknown => Editor::Line(TextForm::Json),
    }
}

/// Whether a field of `kind` is shown read-only whatever the snapshot says: a kind this
/// client does not know is shown, never edited.
pub(crate) fn always_read_only(kind: &FieldKind) -> bool {
    matches!(kind, FieldKind::Unknown)
}

/// The hint an empty input of `kind` shows, if any.
pub(crate) fn placeholder(kind: &FieldKind) -> Option<&'static str> {
    match kind {
        FieldKind::Date => Some("YYYY-MM-DD"),
        // The model takes an amount as a whole number of minor units (cents), as a string.
        FieldKind::Currency { .. } => Some("0 (minor units)"),
        FieldKind::Table { .. } => Some("JSON rows"),
        _ => None,
    }
}

/// A value as an input shows it: nothing for `null`, a string as itself, anything else as JSON.
pub(crate) fn shown_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Whether `field` is drawn as several lines of read-only text (the recovery codes): a read-only
/// text field, not a secret, whose value is a string holding a line break or a list of strings.
/// A one-line input would drop the line breaks.
pub(crate) fn is_multi_line(field: &FieldState) -> bool {
    let is_text = matches!(editor_for(&field.kind), Editor::Line(_));
    let has_lines = match &field.value {
        Value::String(text) => text.contains('\n'),
        Value::Array(items) => !items.is_empty() && items.iter().all(Value::is_string),
        _ => false,
    };
    field.read_only && !field.secret && is_text && has_lines
}

/// A value as several lines of text show it: a list of strings one per line, anything else as
/// [`shown_text`].
pub(crate) fn lines_text(value: &Value) -> String {
    match value {
        Value::Array(items) if items.iter().all(Value::is_string) => {
            items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")
        }
        other => shown_text(other),
    }
}

/// A value as a table cell shows it: as [`shown_text`], with yes and no for a checkbox.
pub(crate) fn cell_text(value: &Value) -> String {
    match value {
        Value::Bool(true) => "Yes".to_owned(),
        Value::Bool(false) => "No".to_owned(),
        other => shown_text(other),
    }
}

/// The value of the text typed into an input read in `form`. Empty text is `null`.
pub(crate) fn typed_value(form: TextForm, text: &str) -> Value {
    if text.is_empty() {
        return Value::Null;
    }
    match form {
        TextForm::Plain => Value::String(text.to_owned()),
        TextForm::Integer => {
            text.trim().parse::<i64>().map_or_else(|_| Value::String(text.to_owned()), Value::from)
        }
        TextForm::Json => {
            serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_field_kind_gets_its_input() {
        let table = [
            (FieldKind::Data { max_length: 140 }, Editor::Line(TextForm::Plain)),
            (FieldKind::Text, Editor::Line(TextForm::Plain)),
            (FieldKind::Link { target: "country".to_owned() }, Editor::Line(TextForm::Plain)),
            (FieldKind::Int, Editor::Line(TextForm::Integer)),
            (
                FieldKind::Currency { currency_field: "currency".to_owned() },
                Editor::Line(TextForm::Plain),
            ),
            (FieldKind::Date, Editor::Line(TextForm::Plain)),
            (FieldKind::Check { default: false }, Editor::Check),
            (
                FieldKind::Select { options: vec!["A".to_owned(), "B".to_owned()] },
                Editor::Choice(vec!["A".to_owned(), "B".to_owned()]),
            ),
            (FieldKind::Table { child: "has_role".to_owned() }, Editor::Line(TextForm::Json)),
            (FieldKind::Unknown, Editor::Line(TextForm::Json)),
        ];
        for (kind, editor) in table {
            assert_eq!(editor_for(&kind), editor, "{kind:?}");
        }
    }

    #[test]
    fn hints_say_what_the_model_takes() {
        let currency = FieldKind::Currency { currency_field: "currency".to_owned() };
        assert_eq!(placeholder(&currency), Some("0 (minor units)"));
        assert_eq!(placeholder(&FieldKind::Date), Some("YYYY-MM-DD"));
        assert_eq!(placeholder(&FieldKind::Text), None);
    }

    #[test]
    fn a_required_fields_label_is_marked() {
        assert_eq!(shown_label("Company name", true), "Company name *");
        assert_eq!(shown_label("Company name", false), "Company name");
    }

    #[test]
    fn a_required_fields_accessible_name_says_it_is_required() {
        assert_eq!(accessible_name("Company name", true), "Company name, required");
        assert_eq!(accessible_name("Company name", false), "Company name");
    }

    #[test]
    fn only_an_unknown_kind_is_always_read_only() {
        assert!(always_read_only(&FieldKind::Unknown));
        assert!(!always_read_only(&FieldKind::Text));
    }

    #[test]
    fn values_show_as_text() {
        assert_eq!(shown_text(&Value::Null), "");
        assert_eq!(shown_text(&json!("Acme Ltd")), "Acme Ltd");
        assert_eq!(shown_text(&json!(42)), "42");
        assert_eq!(shown_text(&json!([{"role": "Admin"}])), r#"[{"role":"Admin"}]"#);
        assert_eq!(cell_text(&json!(true)), "Yes");
        assert_eq!(cell_text(&json!(false)), "No");
        assert_eq!(cell_text(&json!("EUR")), "EUR");
    }

    /// A read-only text field holding `value`.
    fn read_only(value: Value) -> FieldState {
        FieldState {
            name: "recovery_codes".to_owned(),
            label: "Recovery codes".to_owned(),
            kind: FieldKind::Text,
            value,
            required: false,
            read_only: true,
            secret: false,
            sensitive: false,
            scannable: false,
            error: None,
        }
    }

    #[test]
    fn only_a_read_only_value_of_several_lines_is_drawn_as_lines() {
        assert!(is_multi_line(&read_only(json!("AAAA-BBBB\nCCCC-DDDD"))));
        assert!(is_multi_line(&read_only(json!(["AAAA-BBBB", "CCCC-DDDD"]))));
        assert!(!is_multi_line(&read_only(json!("AAAA-BBBB"))));
        assert!(!is_multi_line(&read_only(json!([]))));
        let editable = FieldState { read_only: false, ..read_only(json!("a\nb")) };
        assert!(!is_multi_line(&editable));
        let secret = FieldState { secret: true, ..read_only(json!("a\nb")) };
        assert!(!is_multi_line(&secret));
    }

    #[test]
    fn a_list_of_strings_shows_one_per_line() {
        assert_eq!(lines_text(&json!(["AAAA-BBBB", "CCCC-DDDD"])), "AAAA-BBBB\nCCCC-DDDD");
        assert_eq!(lines_text(&json!("a\nb")), "a\nb");
    }

    #[test]
    fn typed_text_becomes_the_value_of_its_form() {
        assert_eq!(typed_value(TextForm::Plain, ""), Value::Null);
        assert_eq!(typed_value(TextForm::Plain, " Acme "), json!(" Acme "));
        assert_eq!(typed_value(TextForm::Integer, "-12"), json!(-12));
        assert_eq!(typed_value(TextForm::Integer, "12a"), json!("12a"));
        assert_eq!(typed_value(TextForm::Integer, ""), Value::Null);
        assert_eq!(
            typed_value(TextForm::Json, r#"[{"role":"Admin"}]"#),
            json!([{"role": "Admin"}])
        );
        assert_eq!(typed_value(TextForm::Json, "[{"), json!("[{"));
    }
}
