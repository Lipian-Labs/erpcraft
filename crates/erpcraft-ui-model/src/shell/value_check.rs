// SPDX-License-Identifier: AGPL-3.0-only
//! Whether a value fits a field's type, before it goes into a form. What can be checked here is
//! checked exactly (lengths, whole numbers, money, dates, options); what only the server knows
//! (whether a linked record exists) is left to it, and the value need only be of the JSON type
//! the server takes. An empty string is stored as `null`, so an emptied field is empty.

use erpcraft_api::FieldKind;
use serde_json::Value;

/// Days in each month of a common year, January first.
const DAYS_IN_MONTH: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
/// February's number.
const FEBRUARY: u32 = 2;
/// Every fourth year is a leap year...
const LEAP_EVERY: u32 = 4;
/// ...except a century...
const CENTURY: u32 = 100;
/// ...unless it is a fourth century.
const LEAP_CENTURY_EVERY: u32 = 400;
/// The digits of a date's year, month and day (`YYYY-MM-DD`).
const DATE_PART_LENGTHS: [usize; 3] = [4, 2, 2];

/// `value` as the field keeps it, or `None` when the field's type does not take it.
pub(super) fn accept(kind: &FieldKind, value: Value) -> Option<Value> {
    match kind {
        FieldKind::Data { max_length } => {
            text(value).filter(|value| fits(value, usize::from(*max_length)))
        }
        FieldKind::Text | FieldKind::Link { .. } => text(value),
        FieldKind::Int => whole_number(value),
        FieldKind::Currency { .. } => text(value).filter(|value| on_text(value, is_minor_units)),
        FieldKind::Date => text(value).filter(|value| on_text(value, is_date)),
        FieldKind::Check { .. } => value.is_boolean().then_some(value),
        FieldKind::Select { options } => {
            text(value).filter(|value| on_text(value, |text| options.iter().any(|o| o == text)))
        }
        // Grids are shown read-only for now; a type this client does not know is never edited.
        FieldKind::Table { .. } | FieldKind::Unknown => None,
    }
}

/// Whether a field's value counts as filled: not `null`, not an empty string or grid.
pub(super) fn is_filled(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(rows) => !rows.is_empty(),
        _ => true,
    }
}

/// A string or `null`, the empty string as `null`.
fn text(value: Value) -> Option<Value> {
    match value {
        Value::Null => Some(Value::Null),
        Value::String(text) if text.is_empty() => Some(Value::Null),
        Value::String(text) => Some(Value::String(text)),
        _ => None,
    }
}

/// A whole number the server's integers hold, or `null`.
fn whole_number(value: Value) -> Option<Value> {
    let whole = match &value {
        Value::Null => true,
        Value::Number(number) => number.is_i64(),
        _ => false,
    };
    whole.then_some(value)
}

/// True for `null`, else what `check` says of the string.
fn on_text(value: &Value, check: impl Fn(&str) -> bool) -> bool {
    value.as_str().is_none_or(check)
}

/// Whether a string or `null` is at most `max_length` characters.
fn fits(value: &Value, max_length: usize) -> bool {
    value.as_str().is_none_or(|text| text.chars().count() <= max_length)
}

/// An amount in minor units as the wire writes money: an optional minus and digits that fit
/// a 64-bit integer (`"12050"`, `"-5"`).
fn is_minor_units(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && text.parse::<i64>().is_ok()
}

/// A calendar date written `YYYY-MM-DD`, year 1 or later.
fn is_date(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    let shaped = parts.len() == DATE_PART_LENGTHS.len()
        && parts.iter().zip(DATE_PART_LENGTHS).all(|(part, length)| {
            part.len() == length && part.bytes().all(|byte| byte.is_ascii_digit())
        });
    if !shaped {
        return false;
    }
    let numbers: Vec<u32> = parts.iter().filter_map(|part| part.parse().ok()).collect();
    match numbers.as_slice() {
        [year, month, day] => {
            *year > 0 && *day > 0 && days_in(*year, *month).is_some_and(|days| *day <= days)
        }
        _ => false,
    }
}

/// The number of days of `month` (1 to 12) in `year`; `None` for no such month.
fn days_in(year: u32, month: u32) -> Option<u32> {
    let index = usize::try_from(month.checked_sub(1)?).ok()?;
    let days = *DAYS_IN_MONTH.get(index)?;
    let leap = year.is_multiple_of(LEAP_EVERY)
        && (!year.is_multiple_of(CENTURY) || year.is_multiple_of(LEAP_CENTURY_EVERY));
    Some(if month == FEBRUARY && leap { days.saturating_add(1) } else { days })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn data(max_length: u16) -> FieldKind {
        FieldKind::Data { max_length }
    }

    #[test]
    fn data_takes_strings_up_to_its_length_in_characters() {
        assert_eq!(accept(&data(3), json!("épé")), Some(json!("épé")));
        assert_eq!(accept(&data(3), json!("abcd")), None);
        assert_eq!(accept(&data(3), json!(12)), None);
    }

    #[test]
    fn an_empty_string_is_kept_as_null() {
        assert_eq!(accept(&FieldKind::Text, json!("")), Some(Value::Null));
        assert_eq!(accept(&FieldKind::Date, json!("")), Some(Value::Null));
    }

    #[test]
    fn int_takes_whole_numbers_only() {
        assert_eq!(accept(&FieldKind::Int, json!(-7)), Some(json!(-7)));
        assert_eq!(accept(&FieldKind::Int, json!(1.5)), None);
        assert_eq!(accept(&FieldKind::Int, json!("7")), None);
        assert_eq!(accept(&FieldKind::Int, json!(u64::MAX)), None);
    }

    #[test]
    fn currency_takes_minor_units_as_a_decimal_string() {
        let kind = FieldKind::Currency { currency_field: "currency".to_owned() };
        assert_eq!(accept(&kind, json!("12050")), Some(json!("12050")));
        assert_eq!(accept(&kind, json!("-5")), Some(json!("-5")));
        for refused in [json!("120.50"), json!("+5"), json!("-"), json!(12050), json!("1e3")] {
            assert_eq!(accept(&kind, refused.clone()), None, "{refused}");
        }
        assert_eq!(accept(&kind, json!("99999999999999999999")), None);
    }

    #[test]
    fn date_takes_real_calendar_days() {
        for good in ["2026-12-12", "2024-02-29", "2000-02-29", "0001-01-01"] {
            assert_eq!(accept(&FieldKind::Date, json!(good)), Some(json!(good)), "{good}");
        }
        for bad in [
            "2026-02-29",
            "1900-02-29",
            "2026-13-01",
            "2026-00-10",
            "2026-04-31",
            "0000-01-01",
            "2026-1-01",
            "2026-01-01T00:00:00",
            "26-01-01",
        ] {
            assert_eq!(accept(&FieldKind::Date, json!(bad)), None, "{bad}");
        }
    }

    #[test]
    fn check_takes_booleans_and_never_null() {
        let kind = FieldKind::Check { default: false };
        assert_eq!(accept(&kind, json!(true)), Some(json!(true)));
        assert_eq!(accept(&kind, Value::Null), None);
    }

    #[test]
    fn select_takes_its_options_or_null() {
        let kind = FieldKind::Select { options: vec!["Open".to_owned(), "Closed".to_owned()] };
        assert_eq!(accept(&kind, json!("Closed")), Some(json!("Closed")));
        assert_eq!(accept(&kind, Value::Null), Some(Value::Null));
        assert_eq!(accept(&kind, json!("closed")), None);
    }

    #[test]
    fn links_take_any_name_and_grids_and_unknown_kinds_nothing() {
        let link = FieldKind::Link { target: "country".to_owned() };
        assert_eq!(accept(&link, json!("Spain")), Some(json!("Spain")));
        assert_eq!(accept(&FieldKind::Table { child: "row".to_owned() }, json!([])), None);
        assert_eq!(accept(&FieldKind::Unknown, json!("x")), None);
    }

    #[test]
    fn filled_means_not_null_and_not_empty() {
        assert!(!is_filled(&Value::Null));
        assert!(!is_filled(&json!("")));
        assert!(!is_filled(&json!([])));
        assert!(is_filled(&json!(false)));
        assert!(is_filled(&json!(0)));
    }
}
