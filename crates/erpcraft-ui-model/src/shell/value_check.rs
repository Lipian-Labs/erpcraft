// SPDX-License-Identifier: AGPL-3.0-only
//! Whether a value fits a field's type. A form keeps whatever was sent as the field's draft and
//! shows the [`Issue`] when the type does not take it; only a value over [`MAX_VALUE_BYTES`] or
//! nested deeper than [`MAX_NESTING`] is refused outright, checked before anything else looks at
//! it, and taken apart by [`release`] without recursion. What can be checked here is
//! checked exactly (lengths, whole numbers, money, dates, options); what only the server knows
//! (whether a linked record exists) is left to it, and the value need only be of the JSON type
//! the server takes. An empty string counts as `null`, so an emptied field is empty.

use erpcraft_api::FieldKind;
use serde_json::Value;

/// The most a value sent to any field may hold: 64 KiB, counting the bytes of every string and
/// key and one for every other element. Larger is refused before it is stored or scanned.
pub(super) const MAX_VALUE_BYTES: usize = 65_536;
/// The most levels of arrays and objects a value sent to any field may have (a field's value
/// needs one, a grid's rows two). serde_json refuses to parse JSON nested deeper than 128 levels,
/// but a host that builds `Value`s itself can send any depth, and a deep value would make the
/// recursive code that reads, compares and drops values overflow the stack.
pub(super) const MAX_NESTING: usize = 32;
/// The longest amount in minor units: an `i64`'s 19 digits and a minus sign.
const MAX_AMOUNT_CHARS: usize = 20;
/// The length of a date written `YYYY-MM-DD`.
const DATE_LENGTH: usize = 10;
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

/// Why a field's type does not take a value; `text::issue_text` says it to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Issue {
    /// Not a string.
    NotText,
    /// More characters than the field holds.
    TooLong(u16),
    /// Not a whole number a 64-bit integer holds.
    NotWholeNumber,
    /// Not an amount in minor units.
    NotAmount,
    /// Not a calendar date written `YYYY-MM-DD`.
    NotDate,
    /// Not yes or no.
    NotYesNo,
    /// Not one of the options.
    NotAnOption,
    /// A type that is not edited here (a grid, a type this client does not know).
    NotEditable,
}

/// Whether `value` is at most [`MAX_VALUE_BYTES`] and [`MAX_NESTING`] levels deep. Walks it
/// without recursion and stops as soon as either limit is passed, so a huge or deeply nested
/// value costs no more than the budget.
pub(super) fn within_cap(value: &Value) -> bool {
    let mut budget = MAX_VALUE_BYTES;
    // Each value with its level: the arrays and objects around it, itself included if it is one.
    let mut pending = vec![(value, 1_usize)];
    while let Some((next, level)) = pending.pop() {
        let cost = match next {
            Value::String(text) => text.len(),
            Value::Array(items) => items.len(),
            Value::Object(map) => {
                map.keys().map(String::len).fold(map.len(), usize::saturating_add)
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => 1,
        };
        let is_container = matches!(next, Value::Array(_) | Value::Object(_));
        if is_container && level > MAX_NESTING {
            return false;
        }
        let Some(left) = budget.checked_sub(cost) else { return false };
        budget = left;
        // Only once paid for: the elements queued are bounded by the budget.
        let inner = level.saturating_add(1);
        match next {
            Value::Array(items) => pending.extend(items.iter().map(|item| (item, inner))),
            Value::Object(map) => pending.extend(map.values().map(|item| (item, inner))),
            _ => {}
        }
    }
    true
}

/// Drops `value` without recursion: its arrays and objects are emptied one at a time, so a value
/// nested deeper than the stack allows (one [`within_cap`] refused) is released safely. Dropping
/// a `Value` the usual way recurses once per level.
pub(super) fn release(value: Value) {
    let mut pending = vec![value];
    while let Some(next) = pending.pop() {
        match next {
            Value::Array(items) => pending.extend(items),
            Value::Object(map) => pending.extend(map.into_iter().map(|(_, item)| item)),
            // Dropped here, with nothing left inside.
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
        }
    }
}

/// `value` as it is saved (an empty string as `null`), or why the field's type does not take it.
pub(super) fn check(kind: &FieldKind, value: &Value) -> Result<Value, Issue> {
    match kind {
        FieldKind::Data { max_length } => {
            let value = text(value)?;
            let too_long = value
                .as_str()
                .is_some_and(|text| text.chars().nth(usize::from(*max_length)).is_some());
            if too_long { Err(Issue::TooLong(*max_length)) } else { Ok(value) }
        }
        FieldKind::Text | FieldKind::Link { .. } => text(value),
        FieldKind::Int => whole_number(value),
        FieldKind::Currency { .. } => on_text(text(value)?, is_minor_units, Issue::NotAmount),
        FieldKind::Date => on_text(text(value)?, is_date, Issue::NotDate),
        FieldKind::Check { .. } => {
            if value.is_boolean() {
                Ok(value.clone())
            } else {
                Err(Issue::NotYesNo)
            }
        }
        FieldKind::Select { options } => {
            let is_option = |text: &str| options.iter().any(|option| option == text);
            on_text(text(value)?, is_option, Issue::NotAnOption)
        }
        FieldKind::Table { .. } | FieldKind::Unknown => Err(Issue::NotEditable),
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
fn text(value: &Value) -> Result<Value, Issue> {
    match value {
        Value::Null => Ok(Value::Null),
        Value::String(text) if text.is_empty() => Ok(Value::Null),
        Value::String(_) => Ok(value.clone()),
        _ => Err(Issue::NotText),
    }
}

/// A whole number the server's integers hold, or `null`.
fn whole_number(value: &Value) -> Result<Value, Issue> {
    let whole = match value {
        Value::Null => true,
        Value::Number(number) => number.is_i64(),
        _ => false,
    };
    if whole { Ok(value.clone()) } else { Err(Issue::NotWholeNumber) }
}

/// `value` if it is `null` or a string `test` takes, else `issue`.
fn on_text(value: Value, test: impl Fn(&str) -> bool, issue: Issue) -> Result<Value, Issue> {
    if value.as_str().is_none_or(test) { Ok(value) } else { Err(issue) }
}

/// An amount in minor units as the wire writes money: an optional minus and digits that fit
/// a 64-bit integer (`"12050"`, `"-5"`). Overlong text is refused before it is scanned.
fn is_minor_units(text: &str) -> bool {
    if text.len() > MAX_AMOUNT_CHARS {
        return false;
    }
    let digits = text.strip_prefix('-').unwrap_or(text);
    !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && text.parse::<i64>().is_ok()
}

/// A calendar date written `YYYY-MM-DD`, year 1 or later. Text of any other length is refused
/// before it is split.
fn is_date(text: &str) -> bool {
    if text.len() != DATE_LENGTH {
        return false;
    }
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
        assert_eq!(check(&data(3), &json!("épé")), Ok(json!("épé")));
        assert_eq!(check(&data(3), &json!("abcd")), Err(Issue::TooLong(3)));
        assert_eq!(check(&data(3), &json!(12)), Err(Issue::NotText));
    }

    #[test]
    fn an_empty_string_counts_as_null() {
        assert_eq!(check(&FieldKind::Text, &json!("")), Ok(Value::Null));
        assert_eq!(check(&FieldKind::Date, &json!("")), Ok(Value::Null));
    }

    #[test]
    fn int_takes_whole_numbers_only() {
        assert_eq!(check(&FieldKind::Int, &json!(-7)), Ok(json!(-7)));
        for refused in [json!(1.5), json!("7"), json!(u64::MAX)] {
            assert_eq!(check(&FieldKind::Int, &refused), Err(Issue::NotWholeNumber), "{refused}");
        }
    }

    #[test]
    fn currency_takes_minor_units_as_a_decimal_string() {
        let kind = FieldKind::Currency { currency_field: "currency".to_owned() };
        assert_eq!(check(&kind, &json!("12050")), Ok(json!("12050")));
        assert_eq!(check(&kind, &json!("-5")), Ok(json!("-5")));
        for refused in ["120.50", "+5", "-", "1e3", "99999999999999999999", "-9223372036854775809"]
        {
            assert_eq!(check(&kind, &json!(refused)), Err(Issue::NotAmount), "{refused}");
        }
        assert_eq!(check(&kind, &json!("-9223372036854775808")), Ok(json!("-9223372036854775808")));
        assert_eq!(check(&kind, &json!("1".repeat(1000))), Err(Issue::NotAmount));
        assert_eq!(check(&kind, &json!(12050)), Err(Issue::NotText));
    }

    #[test]
    fn date_takes_real_calendar_days() {
        for good in ["2026-12-12", "2024-02-29", "2000-02-29", "0001-01-01"] {
            assert_eq!(check(&FieldKind::Date, &json!(good)), Ok(json!(good)), "{good}");
        }
        let overlong = "2026-01-01".repeat(1000);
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
            "2026-01-1x",
            overlong.as_str(),
        ] {
            assert_eq!(check(&FieldKind::Date, &json!(bad)), Err(Issue::NotDate), "{bad}");
        }
    }

    #[test]
    fn check_takes_booleans_and_never_null() {
        let kind = FieldKind::Check { default: false };
        assert_eq!(check(&kind, &json!(true)), Ok(json!(true)));
        assert_eq!(check(&kind, &Value::Null), Err(Issue::NotYesNo));
    }

    #[test]
    fn select_takes_its_options_or_null() {
        let kind = FieldKind::Select { options: vec!["Open".to_owned(), "Closed".to_owned()] };
        assert_eq!(check(&kind, &json!("Closed")), Ok(json!("Closed")));
        assert_eq!(check(&kind, &Value::Null), Ok(Value::Null));
        assert_eq!(check(&kind, &json!("closed")), Err(Issue::NotAnOption));
    }

    #[test]
    fn links_take_any_name_and_grids_and_unknown_kinds_nothing() {
        let link = FieldKind::Link { target: "country".to_owned() };
        assert_eq!(check(&link, &json!("Spain")), Ok(json!("Spain")));
        let grid = FieldKind::Table { child: "row".to_owned() };
        assert_eq!(check(&grid, &json!([])), Err(Issue::NotEditable));
        assert_eq!(check(&FieldKind::Unknown, &json!("x")), Err(Issue::NotEditable));
    }

    #[test]
    fn the_cap_counts_every_string_key_and_element() {
        assert!(within_cap(&json!("x".repeat(MAX_VALUE_BYTES))));
        assert!(!within_cap(&json!("x".repeat(65_537))));
        // An array of 65,536 nulls costs 65,536 for its length and one per null.
        assert!(!within_cap(&Value::Array(vec![Value::Null; MAX_VALUE_BYTES])));
        assert!(within_cap(&Value::Array(vec![Value::Null; 32_768])));
        assert!(!within_cap(&json!({"k": "x".repeat(65_535)})));
    }

    /// `levels` arrays, one inside the other, around `null`.
    fn nested(levels: usize) -> Value {
        let mut value = Value::Null;
        for _ in 0..levels {
            value = Value::Array(vec![value]);
        }
        value
    }

    #[test]
    fn the_cap_allows_thirty_two_levels_and_no_more() {
        let at_limit = nested(MAX_NESTING);
        assert!(within_cap(&at_limit));
        release(at_limit);
        let over = nested(33);
        assert!(!within_cap(&over));
        release(over);
        let in_object = json!({"a": {"b": nested(31)}});
        assert!(!within_cap(&in_object));
        release(in_object);
    }

    #[test]
    fn a_value_too_deep_for_the_stack_is_refused_and_released() {
        let deep = nested(200_000);
        assert!(!within_cap(&deep));
        release(deep);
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
