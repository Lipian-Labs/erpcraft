// SPDX-License-Identifier: AGPL-3.0-only
//! Record-type definitions: the data every generator reads.
//!
//! Field-type names follow the ones ERPNext users know (Data, Link, Check, Select, Table…), but
//! the shapes are ERPCraft's: money is integer minor units, a link names its target, a child table
//! is its own record kind. Definitions deserialise with serde so they can live in files later;
//! nothing is trusted until [`crate::Schema::new`] has checked it.

use serde::{Deserialize, Serialize};

use crate::permissions::PermissionRule;

/// Default maximum length of a data field, and the length of every record name.
pub const DEFAULT_DATA_LENGTH: u16 = 140;

/// What a field holds, and how it is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FieldKind {
    /// A short line of text, at most `max_length` characters.
    Data {
        /// Largest number of characters.
        max_length: u16,
    },
    /// Free text of any length.
    Text,
    /// A record of another (or the same) record type. Stored as the target's id, which never
    /// changes; the API and the UI show and accept the target's name, turned into the id at the
    /// edge.
    Link {
        /// The record type linked to.
        target: String,
    },
    /// A whole number.
    Int,
    /// An amount of money in integer minor units (cents for USD), never floating point. Its
    /// currency comes from a link field of the same record type.
    Currency {
        /// The link field holding the currency.
        currency_field: String,
    },
    /// A calendar date without a time zone (ISO 8601).
    Date,
    /// Yes or no; never empty.
    Check {
        /// The value for a new record.
        default: bool,
    },
    /// One of a fixed list of values.
    Select {
        /// The allowed values, in display order.
        options: Vec<String>,
    },
    /// Rows of a child record type that belong to this record.
    Table {
        /// The child record type.
        child: String,
    },
}

/// One field of a record type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    /// Column and JSON name: lower snake case.
    pub name: String,
    /// What the user sees.
    pub label: String,
    /// The type of the value.
    pub kind: FieldKind,
    /// A value must be given.
    #[serde(default)]
    pub required: bool,
    /// No two records of one tenant may hold the same value.
    #[serde(default)]
    pub unique: bool,
    /// Set by ERPCraft, never by the user or the API.
    #[serde(default)]
    pub read_only: bool,
    /// Shown as a column in the list view.
    #[serde(default)]
    pub in_list_view: bool,
    /// A secret (a password, a token, a key): the audit log never names the field, let alone
    /// its value. No generator reads it.
    #[serde(default)]
    pub sensitive: bool,
    /// Personal data (GDPR): the audit log records that the field changed, never its value, so
    /// erasing the record leaves no copy of it in the history. No generator reads it.
    #[serde(default)]
    pub personal: bool,
}

impl Field {
    /// A field with every flag off.
    pub fn new(name: &str, label: &str, kind: FieldKind) -> Self {
        Self {
            name: name.to_owned(),
            label: label.to_owned(),
            kind,
            required: false,
            unique: false,
            read_only: false,
            in_list_view: false,
            sensitive: false,
            personal: false,
        }
    }

    /// A data field of the default length.
    pub fn data(name: &str, label: &str) -> Self {
        Self::new(name, label, FieldKind::Data { max_length: DEFAULT_DATA_LENGTH })
    }

    /// A free-text field.
    pub fn text(name: &str, label: &str) -> Self {
        Self::new(name, label, FieldKind::Text)
    }

    /// A link to a record of `target`.
    pub fn link(name: &str, label: &str, target: &str) -> Self {
        Self::new(name, label, FieldKind::Link { target: target.to_owned() })
    }

    /// A whole-number field.
    pub fn int(name: &str, label: &str) -> Self {
        Self::new(name, label, FieldKind::Int)
    }

    /// A money field whose currency is held in link field `currency_field`.
    pub fn currency(name: &str, label: &str, currency_field: &str) -> Self {
        Self::new(name, label, FieldKind::Currency { currency_field: currency_field.to_owned() })
    }

    /// A date field.
    pub fn date(name: &str, label: &str) -> Self {
        Self::new(name, label, FieldKind::Date)
    }

    /// A yes/no field.
    pub fn check(name: &str, label: &str, default: bool) -> Self {
        Self::new(name, label, FieldKind::Check { default })
    }

    /// A field limited to `options`.
    pub fn select(name: &str, label: &str, options: &[&str]) -> Self {
        let options = options.iter().map(|option| (*option).to_owned()).collect();
        Self::new(name, label, FieldKind::Select { options })
    }

    /// Rows of child record type `child`.
    pub fn table(name: &str, label: &str, child: &str) -> Self {
        Self::new(name, label, FieldKind::Table { child: child.to_owned() })
    }

    /// Marks the field required.
    #[must_use]
    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// Marks the field unique per tenant.
    #[must_use]
    pub fn unique(mut self) -> Self {
        self.unique = true;
        self
    }

    /// Marks the field read-only.
    #[must_use]
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Shows the field in the list view.
    #[must_use]
    pub fn in_list_view(mut self) -> Self {
        self.in_list_view = true;
        self
    }

    /// Marks the field a secret, never written to the audit log.
    #[must_use]
    pub fn sensitive(mut self) -> Self {
        self.sensitive = true;
        self
    }

    /// Marks the field personal data, whose values the audit log never holds.
    #[must_use]
    pub fn personal(mut self) -> Self {
        self.personal = true;
        self
    }
}

/// How a standalone record gets its name: unique within its tenant and renamable. The record's
/// key is its numeric id, so a rename changes one row and no link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "rule", rename_all = "snake_case")]
pub enum NamingRule {
    /// The name is the value of this required data field.
    Field {
        /// The field.
        field: String,
    },
    /// The name comes from a numbering series, e.g. `ACC-.####`.
    Series {
        /// The series pattern.
        prefix: String,
    },
    /// The module's own code sets the name.
    Custom,
}

/// Whether a record type stands alone, only exists as rows inside another record, or has exactly
/// one record per tenant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecordKind {
    /// Its own table, routes and views.
    Standalone {
        /// How its records are named.
        naming: NamingRule,
    },
    /// Rows of a table field; stored once per parent field that uses it.
    Child,
    /// Exactly one record per tenant (settings), keyed by the tenant alone: no id, no name, so
    /// nothing can link to it and it has no list. Frappe calls this `issingle`.
    Single,
}

/// A titled group of fields on the form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    /// The heading, if any.
    pub label: Option<String>,
    /// The fields, in form order.
    pub fields: Vec<Field>,
}

/// A record type: its name, kind and fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordType {
    /// Table name and identifier: lower snake case, singular.
    pub name: String,
    /// What the user sees.
    pub label: String,
    /// Plural used in API paths, when adding `s` or `es` is wrong. A single record type has none.
    #[serde(default)]
    pub plural: Option<String>,
    /// Standalone, child or single.
    pub kind: RecordKind,
    /// The fields, grouped into form sections, in order.
    pub sections: Vec<Section>,
    /// Its records can be submitted, cancelled and amended (Frappe's `is_submittable`). Only a
    /// submittable record type may grant those operations; the document states that go with
    /// them come with the first module that needs them.
    #[serde(default)]
    pub submittable: bool,
    /// The default permission rules, which the platform seeds for every tenant. None means
    /// nobody may do anything with its records until a tenant adds a rule.
    #[serde(default)]
    pub permissions: Vec<PermissionRule>,
}

impl RecordType {
    /// A standalone record type with no fields yet.
    pub fn standalone(name: &str, label: &str, naming: NamingRule) -> Self {
        Self::with_kind(name, label, RecordKind::Standalone { naming })
    }

    /// A child record type with no fields yet.
    pub fn child(name: &str, label: &str) -> Self {
        Self::with_kind(name, label, RecordKind::Child)
    }

    /// A single record type (one record per tenant) with no fields yet.
    pub fn single(name: &str, label: &str) -> Self {
        Self::with_kind(name, label, RecordKind::Single)
    }

    fn with_kind(name: &str, label: &str, kind: RecordKind) -> Self {
        Self {
            name: name.to_owned(),
            label: label.to_owned(),
            plural: None,
            kind,
            sections: Vec::new(),
            submittable: false,
            permissions: Vec::new(),
        }
    }

    /// Sets the plural used in API paths.
    #[must_use]
    pub fn plural(mut self, plural: &str) -> Self {
        self.plural = Some(plural.to_owned());
        self
    }

    /// Appends a section of fields.
    #[must_use]
    pub fn section(mut self, label: Option<&str>, fields: Vec<Field>) -> Self {
        self.sections.push(Section { label: label.map(str::to_owned), fields });
        self
    }

    /// Marks the record type submittable.
    #[must_use]
    pub fn submittable(mut self) -> Self {
        self.submittable = true;
        self
    }

    /// Appends a default permission rule.
    #[must_use]
    pub fn permission(mut self, rule: PermissionRule) -> Self {
        self.permissions.push(rule);
        self
    }

    /// Every field, in form order.
    pub fn fields(&self) -> impl Iterator<Item = &Field> {
        self.sections.iter().flat_map(|section| section.fields.iter())
    }

    /// The field called `name`.
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields().find(|field| field.name == name)
    }

    /// `true` for a child record type.
    pub fn is_child(&self) -> bool {
        matches!(self.kind, RecordKind::Child)
    }

    /// `true` for a single record type (one record per tenant).
    pub fn is_single(&self) -> bool {
        matches!(self.kind, RecordKind::Single)
    }

    /// The last segment of the record type's API path: the plural for a standalone record type,
    /// the name itself for a single, which has no collection.
    pub fn path_name(&self) -> String {
        if self.is_single() { self.name.clone() } else { self.plural_name() }
    }

    /// The plural: the one set, or the name with English `s`/`es`/`ies` added.
    pub fn plural_name(&self) -> String {
        match &self.plural {
            Some(plural) => plural.clone(),
            None => english_plural(&self.name),
        }
    }
}

/// Regular English plural of the last word of a snake-case name.
fn english_plural(name: &str) -> String {
    const SIBILANT_ENDINGS: [&str; 5] = ["s", "x", "z", "ch", "sh"];
    if let Some(stem) = name.strip_suffix('y')
        && stem.chars().last().is_some_and(|c| !"aeiou".contains(c))
    {
        return format!("{stem}ies");
    }
    if SIBILANT_ENDINGS.iter().any(|ending| name.ends_with(ending)) {
        return format!("{name}es");
    }
    format!("{name}s")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plural_follows_english_endings() {
        for (singular, plural) in [
            ("company", "companies"),
            ("currency", "currencies"),
            ("account", "accounts"),
            ("holiday", "holidays"),
            ("tax", "taxes"),
            ("batch", "batches"),
            ("address", "addresses"),
        ] {
            assert_eq!(english_plural(singular), plural);
        }
    }

    #[test]
    fn set_plural_wins() {
        let record_type =
            RecordType::standalone("mode_of_payment", "Mode of Payment", NamingRule::Custom)
                .plural("modes_of_payment");
        assert_eq!(record_type.plural_name(), "modes_of_payment");
    }

    #[test]
    fn fields_run_across_sections_in_order() {
        let record_type = RecordType::child("row", "Row")
            .section(None, vec![Field::int("a", "A")])
            .section(Some("More"), vec![Field::int("b", "B"), Field::int("c", "C")]);
        let names: Vec<&str> = record_type.fields().map(|field| field.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
    }

    #[test]
    fn definitions_read_from_json() {
        let json = r#"{
            "name": "uom", "label": "UOM",
            "kind": {"kind": "standalone", "naming": {"rule": "field", "field": "uom_name"}},
            "sections": [{"label": null, "fields": [
                {"name": "uom_name", "label": "UOM Name", "kind": {"type": "data", "max_length": 140},
                 "required": true, "unique": true}
            ]}]
        }"#;
        let record_type: RecordType = serde_json::from_str(json).unwrap();
        let expected = RecordType::standalone(
            "uom",
            "UOM",
            NamingRule::Field { field: "uom_name".to_owned() },
        )
        .section(None, vec![Field::data("uom_name", "UOM Name").required().unique()]);
        assert_eq!(record_type, expected);
    }

    #[test]
    fn audit_markers_are_off_unless_given() {
        let plain: Field =
            serde_json::from_str(r#"{"name": "a", "label": "A", "kind": {"type": "text"}}"#)
                .unwrap();
        assert!(!plain.sensitive && !plain.personal);
        let marked: Field = serde_json::from_str(
            r#"{"name": "a", "label": "A", "kind": {"type": "text"},
                "sensitive": true, "personal": true}"#,
        )
        .unwrap();
        assert_eq!(marked, Field::text("a", "A").sensitive().personal());
    }
}
