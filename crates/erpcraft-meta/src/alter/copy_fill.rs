// SPDX-License-Identifier: AGPL-3.0-only
//! [`FillValue::CopyFrom`](crate::FillValue::CopyFrom): filling a column from another column of
//! the same row, checked against both versions of the table.
//!
//! The source is named by its field name and looked up in the new schema; the identifier written
//! into SQL is that field's name from the schema, checked by [`SqlIdent`], never the option's
//! text. Only a column of the same table is accepted: free SQL expressions are not, since nothing
//! could check what they do.

use crate::alter::field_sql::is_not_null;
use crate::alter::kind_change::kind_change;
use crate::alter::renames::Renames;
use crate::alter::tables::TableSpec;
use crate::ddl::column_type;
use crate::definition::{DEFAULT_DATA_LENGTH, Field, FieldKind};
use crate::error::MetaError;
use crate::ident::SqlIdent;

/// The column `source` names, to copy into `target`'s column on the table `tables.1` (in the new
/// schema) that was `tables.0` (in the old one).
///
/// # Errors
/// [`MetaError::InvalidFill`] if `source` is the target itself, not a field of the record type,
/// not a column the table already holds, may be empty, loses values in this migration, or holds
/// values that do not all fit the target.
pub(crate) fn copy_source(
    (old, new): (&TableSpec<'_>, &TableSpec<'_>),
    renames: &Renames<'_>,
    (target, source): (&Field, &str),
) -> Result<SqlIdent, MetaError> {
    let record_type = new.columns_from.name.as_str();
    let invalid = |reason| MetaError::InvalidFill {
        record_type: record_type.to_owned(),
        field: target.name.clone(),
        reason,
    };
    if source == target.name {
        return Err(invalid("copies the field it fills"));
    }
    let Some(new_source) = new.columns_from.field(source) else {
        return Err(invalid("copies a field the record type does not have"));
    };
    if column_type(&new_source.kind).is_none() {
        return Err(invalid("copies a table field, which has no column"));
    }
    let old_source = old
        .columns_from
        .field(renames.field_from(record_type, source))
        .filter(|field| column_type(&field.kind).is_some())
        .ok_or_else(|| invalid("copies a column the table does not hold yet"))?;
    if !is_not_null(old_source) {
        return Err(invalid("copies a column that may be empty"));
    }
    let old_kind = renames.kind_to(record_type, &old_source.kind);
    if !kind_change(&old_kind, &new_source.kind).keeps_values() {
        return Err(invalid("copies a column whose values this migration changes"));
    }
    if !fits(&old_kind, &target.kind) {
        return Err(invalid("copies a column whose values do not all fit the field"));
    }
    SqlIdent::new("field", &new_source.name)
}

/// `true` if every value a column of kind `source` can hold is a value of kind `target`: the same
/// kind (money in the same currency field, a link to the same record type), text into longer or
/// unbounded text, a select into a select with all its options or into text long enough, and a
/// check into a check whatever their defaults.
fn fits(source: &FieldKind, target: &FieldKind) -> bool {
    match (source, target) {
        _ if source == target => true,
        (FieldKind::Data { max_length: from }, FieldKind::Data { max_length: to }) => from <= to,
        (FieldKind::Data { .. } | FieldKind::Select { .. }, FieldKind::Text)
        | (FieldKind::Check { .. }, FieldKind::Check { .. }) => true,
        (FieldKind::Select { options: from }, FieldKind::Select { options: to }) => {
            from.iter().all(|option| to.contains(option))
        }
        (FieldKind::Select { .. }, FieldKind::Data { max_length }) => {
            *max_length >= DEFAULT_DATA_LENGTH
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(max_length: u16) -> FieldKind {
        FieldKind::Data { max_length }
    }

    fn select(options: &[&str]) -> FieldKind {
        FieldKind::Select { options: options.iter().map(|option| (*option).to_owned()).collect() }
    }

    #[test]
    fn values_fit_a_kind_at_least_as_wide() {
        assert!(fits(&data(10), &data(10)));
        assert!(fits(&data(10), &data(20)));
        assert!(fits(&data(10), &FieldKind::Text));
        assert!(fits(&select(&["A"]), &select(&["A", "B"])));
        assert!(fits(&select(&["A"]), &data(DEFAULT_DATA_LENGTH)));
        assert!(fits(&FieldKind::Check { default: true }, &FieldKind::Check { default: false }));
    }

    #[test]
    fn values_do_not_fit_a_narrower_or_other_kind() {
        assert!(!fits(&data(20), &data(10)));
        assert!(!fits(&FieldKind::Text, &data(DEFAULT_DATA_LENGTH)));
        assert!(!fits(&select(&["A", "B"]), &select(&["A"])));
        assert!(!fits(&FieldKind::Int, &FieldKind::Currency { currency_field: "c".to_owned() }));
        let link = |target: &str| FieldKind::Link { target: target.to_owned() };
        assert!(!fits(&link("a"), &link("b")));
    }
}
