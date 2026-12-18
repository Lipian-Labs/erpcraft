// SPDX-License-Identifier: AGPL-3.0-only
//! The renames of [`AlterOptions`], checked against both schemas before anything else, and the
//! lookups the rest of the migration compares names through: an old name forward to the new one,
//! a new name back to the old one, and a field's kind with the names it refers to carried forward.
//!
//! A rename must name a record type (or field) the old schema has and the new one does not, and a
//! name the new schema has and the old one does not, and no name may be in two renames. So a rename
//! that passes is always used, two renames cannot swap names, and a rename never lands on a name
//! that something else still holds.

use crate::alter::options::{AlterOptions, Rename};
use crate::definition::{FieldKind, RecordType};
use crate::error::MetaError;
use crate::schema::Schema;

/// One field kept under a new name.
struct FieldRename<'o> {
    /// The record type, by its name in the new schema.
    record_type: &'o str,
    from: &'o str,
    to: &'o str,
}

/// The checked renames.
#[derive(Default)]
pub(crate) struct Renames<'o> {
    /// Record types, as `(old name, new name)`.
    record_types: Vec<(&'o str, &'o str)>,
    fields: Vec<FieldRename<'o>>,
}

impl<'o> Renames<'o> {
    /// The renames of `options`, each checked against `old` and `new`.
    ///
    /// # Errors
    /// [`MetaError::InvalidRename`] naming the first rename that does not fit the two schemas.
    pub(crate) fn check(
        options: &'o AlterOptions,
        old: &Schema,
        new: &Schema,
    ) -> Result<Self, MetaError> {
        let mut renames = Self::default();
        // Record types first: a field rename finds its old record type through them.
        for rename in &options.renames {
            if let Rename::RecordType { from, to } = rename {
                let names = (from.as_str(), to.as_str());
                renames.check_record_type(rename, names, (old, new))?;
                renames.record_types.push(names);
            }
        }
        for rename in &options.renames {
            if let Rename::Field { record_type, from, to } = rename {
                let field = FieldRename {
                    record_type: record_type.as_str(),
                    from: from.as_str(),
                    to: to.as_str(),
                };
                renames.check_field(rename, &field, (old, new))?;
                renames.fields.push(field);
            }
        }
        Ok(renames)
    }

    fn check_record_type(
        &self,
        rename: &Rename,
        (from, to): (&str, &str),
        (old, new): (&Schema, &Schema),
    ) -> Result<(), MetaError> {
        let reason = if old.get(from).is_none() {
            Some("names a record type the old schema does not have")
        } else if new.get(to).is_none() {
            Some("names a record type the new schema does not have")
        } else if new.get(from).is_some() {
            Some("leaves the old name in the new schema")
        } else if old.get(to).is_some() {
            Some("takes a name the old schema already has")
        } else if self.record_types.iter().any(|(was, is)| *was == from || *is == to) {
            Some("uses a name another rename already uses")
        } else {
            None
        };
        refuse(rename, reason)
    }

    fn check_field(
        &self,
        rename: &Rename,
        field: &FieldRename<'_>,
        (old, new): (&Schema, &Schema),
    ) -> Result<(), MetaError> {
        let Some(new_type) = new.get(field.record_type) else {
            return refuse(rename, Some("names a record type the new schema does not have"));
        };
        let Some(old_type) = old.get(self.record_type_from(field.record_type)) else {
            return refuse(rename, Some("names a record type the old schema does not have"));
        };
        let reason = field_problem(field, (old_type, new_type)).or_else(|| {
            let repeated = self.fields.iter().any(|other| {
                other.record_type == field.record_type
                    && (other.from == field.from || other.to == field.to)
            });
            repeated.then_some("uses a name another rename already uses")
        });
        refuse(rename, reason)
    }

    /// The new name of the record type called `old` in the old schema.
    pub(crate) fn record_type_to<'a>(&'a self, old: &'a str) -> &'a str {
        self.record_types.iter().find(|(from, _)| *from == old).map_or(old, |(_, to)| *to)
    }

    /// The old name of the record type called `new` in the new schema.
    pub(crate) fn record_type_from<'a>(&'a self, new: &'a str) -> &'a str {
        self.record_types.iter().find(|(_, to)| *to == new).map_or(new, |(from, _)| *from)
    }

    /// The new name of the field called `old` in the old schema, of the record type called
    /// `record_type` in the new one.
    pub(crate) fn field_to<'a>(&'a self, record_type: &str, old: &'a str) -> &'a str {
        self.fields
            .iter()
            .find(|rename| rename.record_type == record_type && rename.from == old)
            .map_or(old, |rename| rename.to)
    }

    /// The old name of the field called `new` in the new schema, of the record type called
    /// `record_type` there.
    pub(crate) fn field_from<'a>(&'a self, record_type: &str, new: &'a str) -> &'a str {
        self.fields
            .iter()
            .find(|rename| rename.record_type == record_type && rename.to == new)
            .map_or(new, |rename| rename.from)
    }

    /// An old field's kind with the record types and fields it names carried forward to their new
    /// names, so a link to a renamed record type compares equal to the same link in the new
    /// schema; `record_type` is the field's record type, by its new name.
    pub(crate) fn kind_to(&self, record_type: &str, kind: &FieldKind) -> FieldKind {
        match kind {
            FieldKind::Link { target } => {
                FieldKind::Link { target: self.record_type_to(target).to_owned() }
            }
            FieldKind::Currency { currency_field } => FieldKind::Currency {
                currency_field: self.field_to(record_type, currency_field).to_owned(),
            },
            FieldKind::Table { child } => {
                FieldKind::Table { child: self.record_type_to(child).to_owned() }
            }
            other => other.clone(),
        }
    }
}

/// What is wrong with a field rename on its own, if anything.
fn field_problem(
    field: &FieldRename<'_>,
    (old_type, new_type): (&RecordType, &RecordType),
) -> Option<&'static str> {
    let Some(old_field) = old_type.field(field.from) else {
        return Some("names a field the old schema does not have");
    };
    let Some(new_field) = new_type.field(field.to) else {
        return Some("names a field the new schema does not have");
    };
    let is_table = |kind: &FieldKind| matches!(kind, FieldKind::Table { .. });
    if new_type.field(field.from).is_some() {
        Some("leaves the old name in the new schema")
    } else if old_type.field(field.to).is_some() {
        Some("takes a name the old schema already has")
    } else if is_table(&old_field.kind) != is_table(&new_field.kind) {
        Some("is between a table field and a field with a column")
    } else {
        None
    }
}

fn refuse(rename: &Rename, reason: Option<&'static str>) -> Result<(), MetaError> {
    match reason {
        Some(reason) => Err(MetaError::InvalidRename { rename: rename.clone(), reason }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::{Field, NamingRule};

    fn standalone(name: &str, fields: Vec<Field>) -> RecordType {
        RecordType::standalone(name, name, NamingRule::Custom).section(None, fields)
    }

    fn schema(record_types: Vec<RecordType>) -> Schema {
        Schema::new(record_types).unwrap()
    }

    fn reason(options: &AlterOptions, old: &Schema, new: &Schema) -> &'static str {
        match Renames::check(options, old, new) {
            Err(MetaError::InvalidRename { reason, .. }) => reason,
            other => panic!("expected a refused rename, got {:?}", other.err()),
        }
    }

    #[test]
    fn names_go_forward_and_back() {
        let old = schema(vec![standalone("item", vec![Field::int("qty", "Qty")])]);
        let new = schema(vec![standalone("goods", vec![Field::int("count", "Count")])]);
        let options = AlterOptions::new()
            .rename_record_type("item", "goods")
            .rename_field("goods", "qty", "count");
        let renames = Renames::check(&options, &old, &new).unwrap();
        assert_eq!(renames.record_type_to("item"), "goods");
        assert_eq!(renames.record_type_from("goods"), "item");
        assert_eq!(renames.field_to("goods", "qty"), "count");
        assert_eq!(renames.field_from("goods", "count"), "qty");
        assert_eq!(renames.record_type_to("other"), "other");
        let link = FieldKind::Link { target: "item".to_owned() };
        assert_eq!(renames.kind_to("goods", &link), FieldKind::Link { target: "goods".to_owned() });
    }

    #[test]
    fn a_rename_that_does_not_fit_the_schemas_is_refused() {
        let old = schema(vec![standalone("item", vec![Field::int("qty", "Qty")])]);
        let new = schema(vec![standalone("item", vec![Field::int("count", "Count")])]);
        let cases = [
            (AlterOptions::new().rename_field("item", "nope", "count"), "names a field the old"),
            (AlterOptions::new().rename_field("item", "qty", "nope"), "names a field the new"),
            (AlterOptions::new().rename_record_type("item", "goods"), "names a record type the"),
            (AlterOptions::new().rename_field("other", "qty", "count"), "names a record type the"),
        ];
        for (options, expected) in cases {
            let found = reason(&options, &old, &new);
            assert!(found.starts_with(expected), "{found}");
        }
    }

    #[test]
    fn a_rename_onto_a_name_still_in_use_is_refused() {
        let both = vec![Field::int("a", "A"), Field::int("b", "B")];
        let old = schema(vec![standalone("item", both.clone())]);
        let new = schema(vec![standalone("item", both)]);
        let options = AlterOptions::new().rename_field("item", "a", "b");
        assert_eq!(reason(&options, &old, &new), "leaves the old name in the new schema");
    }

    #[test]
    fn a_name_in_two_renames_is_refused() {
        let old = schema(vec![standalone("a", vec![Field::int("n", "N")])]);
        let b = standalone("b", vec![Field::int("n", "N")]);
        let new = schema(vec![b, standalone("c", vec![Field::int("n", "N")])]);
        let options = AlterOptions::new().rename_record_type("a", "b").rename_record_type("a", "c");
        assert_eq!(reason(&options, &old, &new), "uses a name another rename already uses");
    }
}
