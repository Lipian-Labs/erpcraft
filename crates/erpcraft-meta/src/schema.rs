// SPDX-License-Identifier: AGPL-3.0-only
//! A checked set of record types: the only input the generators accept.

use std::collections::HashSet;

use crate::ddl::TENANTS_TABLE;
use crate::definition::{
    DEFAULT_DATA_LENGTH, Field, FieldKind, NamingRule, RecordKind, RecordType,
};
use crate::error::MetaError;
use crate::ident::{SqlIdent, is_safe_name};
use crate::naming::check_series;
use crate::permissions::check_rules;
use crate::single;

/// Columns every generated table may carry, and Postgres's system columns (which it refuses as
/// column names even when quoted); no field may use these names.
pub(crate) const RESERVED_COLUMNS: [&str; 13] = [
    "tenant_id",
    "id",
    "name",
    "created_at",
    "modified_at",
    "parent",
    "idx",
    "tableoid",
    "xmin",
    "cmin",
    "xmax",
    "cmax",
    "ctid",
];

/// Record types that have been checked against each other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schema {
    record_types: Vec<RecordType>,
}

impl Schema {
    /// Checks every record type and every reference between them.
    ///
    /// # Errors
    /// The first problem found, as a [`MetaError`] naming the record type and field.
    pub fn new(record_types: Vec<RecordType>) -> Result<Self, MetaError> {
        let mut seen = HashSet::new();
        for record_type in &record_types {
            SqlIdent::new("record type", &record_type.name)?;
            // Every standalone table references the tenants table, so no record type may be it.
            if record_type.name == TENANTS_TABLE {
                return Err(MetaError::ReservedRecordType(record_type.name.clone()));
            }
            if !seen.insert(record_type.name.as_str()) {
                return Err(MetaError::DuplicateRecordType(record_type.name.clone()));
            }
        }
        let schema = Self { record_types };
        for record_type in &schema.record_types {
            schema.check_record_type(record_type)?;
        }
        schema.check_plurals()?;
        Ok(schema)
    }

    /// The record types, in the order given.
    pub fn record_types(&self) -> &[RecordType] {
        &self.record_types
    }

    /// The record type called `name`.
    pub fn get(&self, name: &str) -> Option<&RecordType> {
        self.record_types.iter().find(|record_type| record_type.name == name)
    }

    /// The record type called `name`, or an error naming it.
    pub(crate) fn require(&self, name: &str) -> Result<&RecordType, MetaError> {
        self.get(name).ok_or_else(|| MetaError::UnknownRecordType(name.to_owned()))
    }

    /// Every standalone record type's resolved plural (its route path) is a safe name and unique,
    /// default plurals and explicit ones alike, and no single record type's name (its path) is one.
    fn check_plurals(&self) -> Result<(), MetaError> {
        let mut seen = HashSet::new();
        for record_type in self.record_types.iter().filter(|record_type| !record_type.is_child()) {
            let plural = record_type.path_name();
            SqlIdent::new("plural", &plural)?;
            if !seen.insert(plural.clone()) {
                return Err(MetaError::DuplicatePlural {
                    record_type: record_type.name.clone(),
                    plural,
                });
            }
        }
        Ok(())
    }

    fn check_record_type(&self, record_type: &RecordType) -> Result<(), MetaError> {
        if let Some(plural) = &record_type.plural {
            SqlIdent::new("plural", plural)?;
        }
        if record_type.fields().next().is_none() {
            return Err(MetaError::NoFields(record_type.name.clone()));
        }
        single::check_record_type(record_type)?;
        let mut seen = HashSet::new();
        for field in record_type.fields() {
            SqlIdent::new("field", &field.name)?;
            if RESERVED_COLUMNS.contains(&field.name.as_str()) {
                return Err(field_error(record_type, field, Problem::Reserved));
            }
            if !seen.insert(field.name.as_str()) {
                return Err(field_error(record_type, field, Problem::Duplicate));
            }
            self.check_field(record_type, field)?;
        }
        check_naming(record_type)?;
        check_rules(record_type)
    }

    fn check_field(&self, record_type: &RecordType, field: &Field) -> Result<(), MetaError> {
        match &field.kind {
            FieldKind::Data { max_length } => check_data_length(record_type, field, *max_length),
            FieldKind::Link { target } => self.check_link(record_type, field, target),
            FieldKind::Currency { currency_field } => {
                check_currency(record_type, field, currency_field)
            }
            FieldKind::Select { options } => check_select(record_type, field, options),
            FieldKind::Table { child } => self.check_table(record_type, field, child),
            FieldKind::Text | FieldKind::Int | FieldKind::Date | FieldKind::Check { .. } => Ok(()),
        }
    }

    fn check_link(
        &self,
        record_type: &RecordType,
        field: &Field,
        target: &str,
    ) -> Result<(), MetaError> {
        let unknown = || MetaError::UnknownLinkTarget {
            record_type: record_type.name.clone(),
            field: field.name.clone(),
            target: target.to_owned(),
        };
        let linked = self.get(target).ok_or_else(unknown)?;
        if linked.is_child() {
            return Err(MetaError::LinkToChild {
                record_type: record_type.name.clone(),
                field: field.name.clone(),
                target: target.to_owned(),
            });
        }
        single::check_link_target(record_type, field, linked)
    }

    fn check_table(
        &self,
        record_type: &RecordType,
        field: &Field,
        child: &str,
    ) -> Result<(), MetaError> {
        let invalid = |reason| MetaError::InvalidTableTarget {
            record_type: record_type.name.clone(),
            field: field.name.clone(),
            target: child.to_owned(),
            reason,
        };
        if record_type.is_child() {
            return Err(field_error(record_type, field, Problem::NestedTable));
        }
        if field.unique {
            return Err(field_error(record_type, field, Problem::Flag("unique")));
        }
        if field.required {
            return Err(field_error(record_type, field, Problem::Flag("required")));
        }
        let target = self.get(child).ok_or_else(|| invalid("is not a defined record type"))?;
        if !target.is_child() {
            return Err(invalid("is not a child record type"));
        }
        let parent = SqlIdent::new("record type", &record_type.name)?;
        SqlIdent::child_table(&parent, &SqlIdent::new("field", &field.name)?)?;
        Ok(())
    }
}

/// Field problems that carry only the record type and field.
enum Problem {
    Reserved,
    Duplicate,
    NestedTable,
    Flag(&'static str),
}

fn field_error(record_type: &RecordType, field: &Field, problem: Problem) -> MetaError {
    let record_type = record_type.name.clone();
    let field = field.name.clone();
    match problem {
        Problem::Reserved => MetaError::ReservedField { record_type, field },
        Problem::Duplicate => MetaError::DuplicateField { record_type, field },
        Problem::NestedTable => MetaError::NestedTable { record_type, field },
        Problem::Flag(flag) => MetaError::UnsupportedFlag { record_type, field, flag },
    }
}

fn check_data_length(
    record_type: &RecordType,
    field: &Field,
    max_length: u16,
) -> Result<(), MetaError> {
    if max_length == 0 || max_length > DEFAULT_DATA_LENGTH {
        return Err(MetaError::InvalidDataLength {
            record_type: record_type.name.clone(),
            field: field.name.clone(),
            max: DEFAULT_DATA_LENGTH,
        });
    }
    Ok(())
}

fn check_currency(
    record_type: &RecordType,
    field: &Field,
    currency_field: &str,
) -> Result<(), MetaError> {
    let is_link = record_type
        .field(currency_field)
        .is_some_and(|candidate| matches!(candidate.kind, FieldKind::Link { .. }));
    if is_link {
        Ok(())
    } else {
        Err(MetaError::InvalidCurrencyField {
            record_type: record_type.name.clone(),
            field: field.name.clone(),
            currency_field: currency_field.to_owned(),
        })
    }
}

fn check_select(
    record_type: &RecordType,
    field: &Field,
    options: &[String],
) -> Result<(), MetaError> {
    if options.is_empty() {
        return Err(MetaError::EmptySelect {
            record_type: record_type.name.clone(),
            field: field.name.clone(),
        });
    }
    let mut seen = HashSet::new();
    for option in options {
        let too_long = option.chars().count() > usize::from(DEFAULT_DATA_LENGTH);
        let bad = option.trim().is_empty() || too_long || option.chars().any(char::is_control);
        if bad || !seen.insert(option.as_str()) {
            return Err(MetaError::InvalidSelectOption {
                record_type: record_type.name.clone(),
                field: field.name.clone(),
                option: option.clone(),
            });
        }
    }
    Ok(())
}

fn check_naming(record_type: &RecordType) -> Result<(), MetaError> {
    match &record_type.kind {
        RecordKind::Child | RecordKind::Single => Ok(()),
        RecordKind::Standalone { naming: NamingRule::Custom } => Ok(()),
        RecordKind::Standalone { naming: NamingRule::Field { field } } => {
            let fits = record_type.field(field).is_some_and(|named| {
                named.required && matches!(named.kind, FieldKind::Data { .. })
            });
            if fits && is_safe_name(field) {
                Ok(())
            } else {
                Err(MetaError::InvalidNamingField {
                    record_type: record_type.name.clone(),
                    field: field.clone(),
                })
            }
        }
        RecordKind::Standalone { naming: NamingRule::Series { prefix } } => {
            check_series(record_type, prefix).map_err(|reason| MetaError::InvalidSeries {
                record_type: record_type.name.clone(),
                prefix: prefix.clone(),
                reason,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::naming::PatternError;

    fn named(name: &str) -> NamingRule {
        NamingRule::Field { field: name.to_owned() }
    }

    fn company() -> RecordType {
        RecordType::standalone("company", "Company", named("company_name"))
            .section(None, vec![Field::data("company_name", "Company").required().unique()])
    }

    fn with_fields(fields: Vec<Field>) -> RecordType {
        RecordType::standalone("thing", "Thing", NamingRule::Custom).section(None, fields)
    }

    fn check(record_types: Vec<RecordType>) -> MetaError {
        Schema::new(record_types).unwrap_err()
    }

    fn standalone(name: &str) -> RecordType {
        RecordType::standalone(name, "Thing", NamingRule::Custom)
            .section(None, vec![Field::data("title", "Title")])
    }

    #[test]
    fn refuses_postgres_system_column_names() {
        for name in ["xmin", "ctid", "tableoid"] {
            let error = check(vec![
                standalone("thing").section(Some("More"), vec![Field::int(name, "System")]),
            ]);
            assert!(matches!(error, MetaError::ReservedField { .. }), "{name}: {error:?}");
        }
    }

    #[test]
    fn refuses_two_record_types_with_the_same_route_plural() {
        let error = check(vec![standalone("cat"), standalone("dog").plural("cats")]);
        assert_eq!(
            error,
            MetaError::DuplicatePlural { record_type: "dog".into(), plural: "cats".into() }
        );
    }

    #[test]
    fn refuses_a_default_plural_too_long_but_keeps_an_explicit_short_one() {
        let long = "a".repeat(63);
        let error = check(vec![standalone(&long)]);
        assert!(matches!(error, MetaError::InvalidIdentifier { what: "plural", .. }), "{error:?}");
        assert!(Schema::new(vec![standalone(&long).plural("items")]).is_ok());
    }

    #[test]
    fn accepts_links_and_child_tables() {
        let row = RecordType::child("thing_row", "Thing Row")
            .section(None, vec![Field::link("company", "Company", "company")]);
        let thing = with_fields(vec![
            Field::link("company", "Company", "company").required(),
            Field::table("rows", "Rows", "thing_row"),
        ]);
        let schema = Schema::new(vec![company(), thing, row]).unwrap();
        assert_eq!(schema.record_types().len(), 3);
        assert!(schema.get("thing_row").is_some_and(RecordType::is_child));
    }

    #[test]
    fn refuses_unsafe_record_type_name() {
        let mut record_type = company();
        record_type.name = "company\"; drop table x; --".to_owned();
        assert!(matches!(
            check(vec![record_type]),
            MetaError::InvalidIdentifier { what: "record type", .. }
        ));
    }

    #[test]
    fn refuses_unsafe_field_name() {
        let error = check(vec![with_fields(vec![Field::int("Bad Name", "Bad")])]);
        assert!(matches!(error, MetaError::InvalidIdentifier { what: "field", .. }));
    }

    #[test]
    fn refuses_unsafe_plural() {
        let error = check(vec![company().plural("compa-nies")]);
        assert!(matches!(error, MetaError::InvalidIdentifier { what: "plural", .. }));
    }

    #[test]
    fn refuses_duplicate_record_type() {
        assert_eq!(
            check(vec![company(), company()]),
            MetaError::DuplicateRecordType("company".into())
        );
    }

    #[test]
    fn refuses_a_record_type_named_like_the_tenants_table() {
        let tenants = RecordType::standalone("tenants", "Tenants", NamingRule::Custom)
            .section(None, vec![Field::data("title", "Title")]);
        assert_eq!(check(vec![tenants]), MetaError::ReservedRecordType("tenants".into()));
    }

    #[test]
    fn refuses_duplicate_field_across_sections() {
        let thing = RecordType::standalone("thing", "Thing", NamingRule::Custom)
            .section(None, vec![Field::int("count", "Count")])
            .section(Some("More"), vec![Field::int("count", "Count again")]);
        assert!(matches!(check(vec![thing]), MetaError::DuplicateField { .. }));
    }

    #[test]
    fn refuses_reserved_field_name() {
        for name in ["id", "name", "parent"] {
            let error = check(vec![with_fields(vec![Field::data(name, "Reserved")])]);
            assert!(matches!(error, MetaError::ReservedField { .. }), "{name}: {error:?}");
        }
    }

    #[test]
    fn refuses_record_type_without_fields() {
        let empty = RecordType::standalone("thing", "Thing", NamingRule::Custom);
        assert_eq!(check(vec![empty]), MetaError::NoFields("thing".into()));
    }

    #[test]
    fn refuses_unknown_link_target() {
        let error = check(vec![with_fields(vec![Field::link("company", "Company", "company")])]);
        assert!(
            matches!(error, MetaError::UnknownLinkTarget { target, .. } if target == "company")
        );
    }

    #[test]
    fn refuses_link_to_child() {
        let row = RecordType::child("row", "Row").section(None, vec![Field::int("n", "N")]);
        let error = check(vec![row, with_fields(vec![Field::link("row", "Row", "row")])]);
        assert!(matches!(error, MetaError::LinkToChild { .. }));
    }

    #[test]
    fn refuses_table_of_standalone_record_type() {
        let error =
            check(vec![company(), with_fields(vec![Field::table("rows", "Rows", "company")])]);
        assert!(matches!(
            error,
            MetaError::InvalidTableTarget { reason: "is not a child record type", .. }
        ));
    }

    #[test]
    fn refuses_table_of_unknown_record_type() {
        let error = check(vec![with_fields(vec![Field::table("rows", "Rows", "nothing")])]);
        assert!(matches!(error, MetaError::InvalidTableTarget { .. }));
    }

    #[test]
    fn refuses_nested_child_tables() {
        let inner = RecordType::child("inner", "Inner").section(None, vec![Field::int("n", "N")]);
        let outer = RecordType::child("outer", "Outer")
            .section(None, vec![Field::table("rows", "Rows", "inner")]);
        assert!(matches!(check(vec![inner, outer]), MetaError::NestedTable { .. }));
    }

    #[test]
    fn refuses_unique_table_field() {
        let row = RecordType::child("row", "Row").section(None, vec![Field::int("n", "N")]);
        let error =
            check(vec![row, with_fields(vec![Field::table("rows", "Rows", "row").unique()])]);
        assert!(matches!(error, MetaError::UnsupportedFlag { flag: "unique", .. }));
    }

    #[test]
    fn refuses_child_table_name_over_63_characters() {
        let row = RecordType::child("row", "Row").section(None, vec![Field::int("n", "N")]);
        let long_field = "f".repeat(40);
        let parent = RecordType::standalone(&"p".repeat(30), "P", NamingRule::Custom)
            .section(None, vec![Field::table(&long_field, "Rows", "row")]);
        assert!(matches!(check(vec![row, parent]), MetaError::IdentifierTooLong(_)));
    }

    #[test]
    fn refuses_naming_field_that_is_not_required() {
        let record_type = RecordType::standalone("company", "Company", named("company_name"))
            .section(None, vec![Field::data("company_name", "Company")]);
        assert!(matches!(check(vec![record_type]), MetaError::InvalidNamingField { .. }));
    }

    #[test]
    fn refuses_naming_field_that_does_not_exist() {
        let record_type = RecordType::standalone("company", "Company", named("missing"))
            .section(None, vec![Field::data("company_name", "Company").required()]);
        assert!(matches!(check(vec![record_type]), MetaError::InvalidNamingField { .. }));
    }

    fn series(pattern: &str, fields: Vec<Field>) -> RecordType {
        let naming = NamingRule::Series { prefix: pattern.to_owned() };
        RecordType::standalone("thing", "Thing", naming).section(None, fields)
    }

    fn series_reason(pattern: &str, fields: Vec<Field>) -> PatternError {
        match check(vec![series(pattern, fields)]) {
            MetaError::InvalidSeries { record_type, prefix, reason } => {
                assert_eq!((record_type.as_str(), prefix.as_str()), ("thing", pattern));
                reason
            }
            other => panic!("{pattern}: {other:?}"),
        }
    }

    #[test]
    fn refuses_bad_series() {
        let n = || vec![Field::int("n", "N")];
        assert!(matches!(series_reason("acc'-.####", n()), PatternError::InvalidCharacter { .. }));
        assert_eq!(series_reason("SINV-.YYYY.-", n()), PatternError::NoCounter);
        assert_eq!(series_reason("A.##.##", n()), PatternError::TwoCounters);
        assert_eq!(series_reason("", n()), PatternError::Empty);
        assert!(matches!(series_reason("FY.###", n()), PatternError::UnsupportedToken { .. }));
    }

    #[test]
    fn accepts_good_series() {
        let fields = vec![
            Field::new("branch", "Branch", FieldKind::Data { max_length: 20 }),
            Field::select("kind", "Kind", &["IN", "OUT"]),
            Field::int("line", "Line"),
            Field::date("posted", "Posted"),
        ];
        for pattern in [
            "MAT-UOM-CNV-.#####",
            "SINV-.YYYY.-.#####",
            "ABBR.-.{branch}.-.{kind}.-.{line}.-.{posted}.-.####",
        ] {
            assert!(Schema::new(vec![series(pattern, fields.clone())]).is_ok(), "{pattern}");
        }
    }

    #[test]
    fn refuses_currency_field_without_currency_link() {
        let error = check(vec![with_fields(vec![
            Field::data("currency", "Currency"),
            Field::currency("amount", "Amount", "currency"),
        ])]);
        assert!(matches!(error, MetaError::InvalidCurrencyField { .. }));
    }

    #[test]
    fn refuses_zero_and_oversized_data_length() {
        for max_length in [0, DEFAULT_DATA_LENGTH + 1] {
            let field = Field::new("code", "Code", FieldKind::Data { max_length });
            assert!(matches!(
                check(vec![with_fields(vec![field])]),
                MetaError::InvalidDataLength { .. }
            ));
        }
    }

    #[test]
    fn refuses_empty_select() {
        let error = check(vec![with_fields(vec![Field::select("kind", "Kind", &[])])]);
        assert!(matches!(error, MetaError::EmptySelect { .. }));
    }

    #[test]
    fn refuses_bad_select_options() {
        for options in [&["", "Bank"][..], &["Cash", "Cash"], &["Cash\n"], &["  "]] {
            let error = check(vec![with_fields(vec![Field::select("kind", "Kind", options)])]);
            assert!(matches!(error, MetaError::InvalidSelectOption { .. }), "{options:?}");
        }
    }
}
