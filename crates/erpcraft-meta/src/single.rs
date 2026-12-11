// SPDX-License-Identifier: AGPL-3.0-only
//! The checks that only single record types need.
//!
//! A single record type (Frappe's `issingle`) has exactly one record per tenant, keyed by the
//! tenant alone: its table has no `id` and no `name`. Everything that needs one of them is refused
//! here, each with its own [`MetaError`]: a link to a single (a link stores the target's id), a
//! table field on a single (child rows are keyed by their parent's id), `unique` on a single's
//! field (one record per tenant is unique already) and a plural (a single's API path is its name,
//! with no collection).

use crate::definition::{Field, FieldKind, RecordType};
use crate::error::MetaError;

/// Refuses what a single record type cannot hold; any other record type passes untouched.
pub(crate) fn check_record_type(record_type: &RecordType) -> Result<(), MetaError> {
    if !record_type.is_single() {
        return Ok(());
    }
    if record_type.plural.is_some() {
        return Err(MetaError::PluralOnSingle(record_type.name.clone()));
    }
    record_type.fields().try_for_each(|field| check_field(record_type, field))
}

/// Refuses a table field or a unique field on a single record type.
fn check_field(record_type: &RecordType, field: &Field) -> Result<(), MetaError> {
    let names = || (record_type.name.clone(), field.name.clone());
    if matches!(field.kind, FieldKind::Table { .. }) {
        let (record_type, field) = names();
        return Err(MetaError::TableOnSingle { record_type, field });
    }
    if field.unique {
        let (record_type, field) = names();
        return Err(MetaError::UniqueOnSingle { record_type, field });
    }
    Ok(())
}

/// Refuses a link from `field` of `record_type` to `target` when `target` is a single record type.
pub(crate) fn check_link_target(
    record_type: &RecordType,
    field: &Field,
    target: &RecordType,
) -> Result<(), MetaError> {
    if target.is_single() {
        return Err(MetaError::LinkToSingle {
            record_type: record_type.name.clone(),
            field: field.name.clone(),
            target: target.name.clone(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::NamingRule;

    fn settings(fields: Vec<Field>) -> RecordType {
        RecordType::single("settings", "Settings").section(None, fields)
    }

    #[test]
    fn should_pass_a_standalone_record_type_with_a_unique_field() {
        let standalone = RecordType::standalone("thing", "Thing", NamingRule::Custom)
            .plural("things")
            .section(None, vec![Field::data("code", "Code").unique()]);
        assert_eq!(check_record_type(&standalone), Ok(()));
    }

    #[test]
    fn should_pass_a_plain_single() {
        let single = settings(vec![Field::data("time_zone", "Time Zone").required()]);
        assert_eq!(check_record_type(&single), Ok(()));
    }

    #[test]
    fn should_refuse_a_table_field_on_a_single() {
        let single = settings(vec![Field::table("rows", "Rows", "row")]);
        assert_eq!(
            check_record_type(&single),
            Err(MetaError::TableOnSingle { record_type: "settings".into(), field: "rows".into() })
        );
    }

    #[test]
    fn should_refuse_a_unique_field_on_a_single() {
        let single = settings(vec![Field::data("code", "Code").unique()]);
        assert_eq!(
            check_record_type(&single),
            Err(MetaError::UniqueOnSingle { record_type: "settings".into(), field: "code".into() })
        );
    }

    #[test]
    fn should_refuse_a_plural_on_a_single() {
        let single = settings(vec![Field::int("n", "N")]).plural("settingses");
        assert_eq!(check_record_type(&single), Err(MetaError::PluralOnSingle("settings".into())));
    }
}
