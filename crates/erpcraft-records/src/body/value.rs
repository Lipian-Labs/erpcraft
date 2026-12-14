// SPDX-License-Identifier: AGPL-3.0-only
//! One field's value from a body, checked against its definition before the database sees it:
//! the JSON type, required, the data length, the select options, control characters, money as
//! a decimal string of minor units, dates as `YYYY-MM-DD`. A link is checked for shape only here;
//! its name becomes an id later (`store::links`), unless the body's `_links` names its id
//! (`super::links`).
//!
//! "No value" has one spelling once checked: an absent key, `null` and `""` all become empty
//! (a check field, which is never empty, takes its default when absent and refuses `null`).

use erpcraft_meta::{DEFAULT_DATA_LENGTH, Field, FieldKind};
use serde_json::Value;

use super::date::is_iso_date;
use crate::shape::{Column, ColumnKind};

/// The issue of a required field left empty.
pub(crate) const REQUIRED: &str = "is required";

/// A value checked against its field, in the shape of its column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Checked {
    /// Data, text and select fields.
    Text(Option<String>),
    /// Int fields.
    Int(Option<i64>),
    /// Money, in minor units.
    Money(Option<i64>),
    /// Check fields.
    Bool(bool),
    /// Date fields, as `YYYY-MM-DD`.
    Date(Option<String>),
    /// Link fields, as the target's name, looked up by that name (empty when `None`).
    Link(Option<String>),
    /// A link field the body names by the target's id (`_links`, `super::links`), with the
    /// name it shows: the name sent until the link is resolved, the target's own after.
    LinkById {
        /// The target's id.
        id: i64,
        /// The target's name, as display text.
        name: String,
    },
}

impl Checked {
    /// The value as it travels, the same as a stored record gives it back.
    pub(crate) fn to_json(&self) -> Value {
        match self {
            Self::Text(text) | Self::Date(text) | Self::Link(text) => {
                text.clone().map_or(Value::Null, Value::String)
            }
            Self::LinkById { name, .. } => Value::String(name.clone()),
            Self::Int(number) => number.map_or(Value::Null, Value::from),
            Self::Money(amount) => amount.map_or(Value::Null, |amount| amount.to_string().into()),
            Self::Bool(flag) => Value::Bool(*flag),
        }
    }

    /// `true` when the field holds no value.
    pub(crate) fn is_empty(&self) -> bool {
        match self {
            Self::Text(text) | Self::Date(text) | Self::Link(text) => text.is_none(),
            Self::Int(number) | Self::Money(number) => number.is_none(),
            Self::Bool(_) | Self::LinkById { .. } => false,
        }
    }
}

/// The empty value of `column`: nothing, or a check field's default.
pub(crate) fn empty(column: &Column<'_>) -> Checked {
    match &column.kind {
        ColumnKind::Text => Checked::Text(None),
        ColumnKind::Int => Checked::Int(None),
        ColumnKind::Money => Checked::Money(None),
        ColumnKind::Bool => Checked::Bool(check_default(column.field)),
        ColumnKind::Date => Checked::Date(None),
        ColumnKind::Link(_) => Checked::Link(None),
    }
}

/// Checks `value` (`None` when the key is absent) for `column`.
///
/// # Errors
/// What is wrong with the value, as the issue of an `ErrorDetail`.
pub(crate) fn check_value(column: &Column<'_>, value: Option<&Value>) -> Result<Checked, String> {
    if matches!(column.kind, ColumnKind::Bool) {
        return match value {
            None => Ok(empty(column)),
            Some(Value::Bool(flag)) => Ok(Checked::Bool(*flag)),
            Some(_) => Err("must be true or false".to_owned()),
        };
    }
    let checked = match value {
        None | Some(Value::Null) => empty(column),
        Some(given) => check_given(column, given)?,
    };
    if column.field.required && checked.is_empty() {
        return Err(REQUIRED.to_owned());
    }
    Ok(checked)
}

/// Checks a value that is neither absent nor `null`.
fn check_given(column: &Column<'_>, given: &Value) -> Result<Checked, String> {
    match &column.kind {
        ColumnKind::Text => check_text(column.field, given).map(Checked::Text),
        ColumnKind::Int => match given.as_i64() {
            Some(number) => Ok(Checked::Int(Some(number))),
            None => Err("must be a whole number".to_owned()),
        },
        ColumnKind::Money => check_money(given).map(Checked::Money),
        ColumnKind::Date => check_date(given).map(Checked::Date),
        ColumnKind::Link(_) => check_link(given).map(Checked::Link),
        ColumnKind::Bool => Err("must be true or false".to_owned()),
    }
}

/// A data, text or select value: a string, `""` meaning none.
fn check_text(field: &Field, given: &Value) -> Result<Option<String>, String> {
    let Value::String(text) = given else {
        return Err("must be text".to_owned());
    };
    if text.is_empty() {
        return Ok(None);
    }
    match &field.kind {
        FieldKind::Data { max_length } => {
            check_line(text)?;
            check_length(text, *max_length)?;
        }
        FieldKind::Select { options } => {
            if !options.iter().any(|option| option == text) {
                return Err("is not one of the field's options".to_owned());
            }
        }
        _ => {
            if text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
                return Err("holds a control character".to_owned());
            }
        }
    }
    Ok(Some(text.clone()))
}

/// One line of text: no control character at all.
fn check_line(text: &str) -> Result<(), String> {
    if text.chars().any(char::is_control) {
        return Err("holds a control character".to_owned());
    }
    Ok(())
}

/// At most `max_length` characters.
fn check_length(text: &str, max_length: u16) -> Result<(), String> {
    if text.chars().count() > usize::from(max_length) {
        return Err(format!("is longer than {max_length} characters"));
    }
    Ok(())
}

/// Money: a decimal string of minor units (`"1050"` is 10.50 in a currency with two), an
/// optional `-` and digits, within a `bigint`. Never a JSON number, which a client may have
/// read through floating point.
fn check_money(given: &Value) -> Result<Option<i64>, String> {
    const ISSUE: &str = "must be a decimal string of minor units, such as \"1050\"";
    let Value::String(text) = given else {
        return Err(ISSUE.to_owned());
    };
    if text.is_empty() {
        return Ok(None);
    }
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ISSUE.to_owned());
    }
    match text.parse::<i64>() {
        Ok(amount) => Ok(Some(amount)),
        Err(_) => Err("is too large an amount".to_owned()),
    }
}

/// A date: `YYYY-MM-DD`, `""` meaning none.
fn check_date(given: &Value) -> Result<Option<String>, String> {
    match given {
        Value::String(text) if text.is_empty() => Ok(None),
        Value::String(text) if is_iso_date(text) => Ok(Some(text.clone())),
        _ => Err("must be a date written YYYY-MM-DD".to_owned()),
    }
}

/// A link: the target's name, at most as long as a name can be, `""` meaning none.
fn check_link(given: &Value) -> Result<Option<String>, String> {
    let Value::String(name) = given else {
        return Err("must be the linked record's name".to_owned());
    };
    if name.is_empty() {
        return Ok(None);
    }
    check_length(name, DEFAULT_DATA_LENGTH)?;
    Ok(Some(name.clone()))
}

/// A check field's default; `false` for any other field (never asked).
fn check_default(field: &Field) -> bool {
    matches!(field.kind, FieldKind::Check { default: true })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::shape::Shape;
    use crate::shape::tests::sample_schema;

    fn check(field: &str, value: Option<Value>) -> Result<Checked, String> {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let column = shape.columns.iter().find(|c| c.field.name == field).unwrap();
        check_value(column, value.as_ref())
    }

    #[test]
    fn data_is_text_within_its_length_on_one_line() {
        assert_eq!(check("code", Some(json!("AB-12"))), Ok(Checked::Text(Some("AB-12".into()))));
        let too_long: Result<Checked, String> = Err("is longer than 5 characters".into());
        assert_eq!(check("code", Some(json!("ABCDEF"))), too_long);
        assert_eq!(check("code", Some(json!("A\nB"))), Err("holds a control character".into()));
        assert_eq!(check("code", Some(json!(12))), Err("must be text".into()));
    }

    #[test]
    fn a_required_field_refuses_absent_null_and_empty() {
        for value in [None, Some(Value::Null), Some(json!(""))] {
            assert_eq!(check("code", value), Err(REQUIRED.into()));
        }
        assert_eq!(check("kind", None), Ok(Checked::Text(None)));
    }

    #[test]
    fn select_takes_only_its_options() {
        assert_eq!(check("kind", Some(json!("In"))), Ok(Checked::Text(Some("In".into()))));
        assert!(check("kind", Some(json!("in"))).is_err());
    }

    #[test]
    fn text_keeps_line_breaks_but_no_other_control_character() {
        assert!(check("notes", Some(json!("one\ntwo\tthree"))).is_ok());
        assert!(check("notes", Some(json!("nul\u{0}"))).is_err());
    }

    #[test]
    fn money_is_a_decimal_string_of_minor_units() {
        assert_eq!(check("total", Some(json!("1050"))), Ok(Checked::Money(Some(1050))));
        assert_eq!(check("total", Some(json!("-7"))), Ok(Checked::Money(Some(-7))));
        assert_eq!(Checked::Money(Some(-7)).to_json(), json!("-7"));
        let refused = [json!(1050), json!(10.5), json!("10.50"), json!("+5"), json!("-")];
        for value in refused {
            assert!(check("total", Some(value.clone())).is_err(), "{value}");
        }
        // One past i64::MAX (9223372036854775807).
        assert_eq!(
            check("total", Some(json!("9223372036854775808"))),
            Err("is too large an amount".into())
        );
    }

    #[test]
    fn int_is_a_whole_json_number() {
        assert_eq!(check("seen", Some(json!(3))), Ok(Checked::Int(Some(3))));
        assert!(check("seen", Some(json!(3.5))).is_err());
        assert!(check("seen", Some(json!("3"))).is_err());
    }

    #[test]
    fn a_check_field_takes_its_default_when_absent_and_refuses_null() {
        assert_eq!(check("paid", None), Ok(Checked::Bool(false)));
        assert_eq!(check("paid", Some(json!(true))), Ok(Checked::Bool(true)));
        assert!(check("paid", Some(Value::Null)).is_err());
    }

    #[test]
    fn dates_and_links_have_their_shapes() {
        let due = Checked::Date(Some("2026-12-11".into()));
        assert_eq!(check("due", Some(json!("2026-12-11"))), Ok(due));
        assert!(check("due", Some(json!("11.12.2026"))).is_err());
        assert_eq!(check("party", Some(json!("Acme"))), Ok(Checked::Link(Some("Acme".into()))));
        assert!(check("party", Some(json!(4))).is_err());
        assert!(check("currency", Some(json!("x".repeat(141)))).is_err());
    }
}
