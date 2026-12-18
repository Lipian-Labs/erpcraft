// SPDX-License-Identifier: AGPL-3.0-only
//! Errors from checking record-type definitions and generating from them.

use thiserror::Error;

/// Why a set of record-type definitions was refused, or why a generator could not run.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MetaError {
    /// A name that becomes a SQL identifier or a URL segment is not in the safe character set.
    #[error(
        "{what} `{value}` is not a safe identifier: use 1 to 63 characters from a-z, 0-9 and `_`, \
         starting with a letter, without `__`"
    )]
    InvalidIdentifier {
        /// What the name is for (record type, field, plural).
        what: &'static str,
        /// The name as given.
        value: String,
    },

    /// A generated name (a child table) would be longer than Postgres allows.
    #[error("generated name `{0}` is longer than 63 characters: shorten the record type or field")]
    IdentifierTooLong(String),

    /// A record type uses a table name ERPCraft creates itself, such as `tenants`.
    #[error("record type `{0}` uses a table name ERPCraft reserves for its own use")]
    ReservedRecordType(String),

    /// Two record types share a name.
    #[error("record type `{0}` is defined twice")]
    DuplicateRecordType(String),

    /// A record type has no fields at all.
    #[error("record type `{0}` has no fields")]
    NoFields(String),

    /// Two fields of one record type share a name.
    #[error("record type `{record_type}` has two fields named `{field}`")]
    DuplicateField {
        /// The record type.
        record_type: String,
        /// The repeated field name.
        field: String,
    },

    /// A field uses a column name the generators add to every table.
    #[error("field `{record_type}.{field}` uses a column name ERPCraft reserves for its own use")]
    ReservedField {
        /// The record type.
        record_type: String,
        /// The field.
        field: String,
    },

    /// A link field points at a record type that is not in the schema.
    #[error(
        "field `{record_type}.{field}` links to `{target}`, which is not a defined record type"
    )]
    UnknownLinkTarget {
        /// The record type.
        record_type: String,
        /// The link field.
        field: String,
        /// The missing target.
        target: String,
    },

    /// A link field points at a child record type, whose rows have no id or name of their own.
    #[error(
        "field `{record_type}.{field}` links to child record type `{target}`: link to a parent"
    )]
    LinkToChild {
        /// The record type.
        record_type: String,
        /// The link field.
        field: String,
        /// The child record type.
        target: String,
    },

    /// A table field does not point at a child record type.
    #[error(
        "table field `{record_type}.{field}` needs a child record type, but `{target}` {reason}"
    )]
    InvalidTableTarget {
        /// The record type.
        record_type: String,
        /// The table field.
        field: String,
        /// The target as given.
        target: String,
        /// What is wrong with it.
        reason: &'static str,
    },

    /// A child record type has a table field of its own.
    #[error(
        "child record type `{record_type}` has table field `{field}`: child tables cannot nest"
    )]
    NestedTable {
        /// The child record type.
        record_type: String,
        /// The table field.
        field: String,
    },

    /// A flag was set on a field type it cannot apply to.
    #[error("field `{record_type}.{field}` cannot be {flag}")]
    UnsupportedFlag {
        /// The record type.
        record_type: String,
        /// The field.
        field: String,
        /// The flag (`required`, `unique`).
        flag: &'static str,
    },

    /// The naming rule names a field that is missing, not a data field, or not required.
    #[error(
        "record type `{record_type}` is named by field `{field}`, which must be a required data field"
    )]
    InvalidNamingField {
        /// The record type.
        record_type: String,
        /// The field named by the rule.
        field: String,
    },

    /// A naming series pattern was refused.
    #[error("record type `{record_type}` has naming series {prefix:?}: {reason}")]
    InvalidSeries {
        /// The record type.
        record_type: String,
        /// The pattern as given.
        prefix: String,
        /// What is wrong with it.
        reason: crate::naming::PatternError,
    },

    /// The naming rule does not fit the kind of record type.
    #[error("record type `{0}`: child record types have no naming rule, standalone ones need one")]
    NamingKindMismatch(String),

    /// A currency field does not name a link field of the same record type for its currency.
    #[error(
        "currency field `{record_type}.{field}` takes its currency from `{currency_field}`, \
         which must be a link field of the same record type"
    )]
    InvalidCurrencyField {
        /// The record type.
        record_type: String,
        /// The currency (money) field.
        field: String,
        /// The field named for the currency.
        currency_field: String,
    },

    /// A data field's maximum length is out of range.
    #[error("data field `{record_type}.{field}` needs a maximum length from 1 to {max}")]
    InvalidDataLength {
        /// The record type.
        record_type: String,
        /// The field.
        field: String,
        /// The largest length allowed.
        max: u16,
    },

    /// A select field has no options.
    #[error("select field `{record_type}.{field}` has no options")]
    EmptySelect {
        /// The record type.
        record_type: String,
        /// The field.
        field: String,
    },

    /// A select option is empty, repeated, too long or holds control characters.
    #[error(
        "select field `{record_type}.{field}` has option {option:?}: options must be non-empty, \
         unique, at most 140 characters and free of control characters"
    )]
    InvalidSelectOption {
        /// The record type.
        record_type: String,
        /// The field.
        field: String,
        /// The option as given.
        option: String,
    },

    /// Two standalone record types resolve to the same plural, so their routes would collide.
    #[error(
        "record type `{record_type}` has the plural `{plural}`, which another record type uses"
    )]
    DuplicatePlural {
        /// The record type found second.
        record_type: String,
        /// The shared plural.
        plural: String,
    },

    /// A child record type declares permission rules; its rows are governed by their parent's.
    #[error("child record type `{0}` has permission rules: its parent's rules govern its rows")]
    PermissionsOnChild(String),

    /// A permission rule names a role that is empty, untrimmed, too long or holds control
    /// characters.
    #[error(
        "record type `{record_type}` has a permission rule for role {role:?}: a role name must be \
         non-empty, trimmed, at most 140 characters and free of control characters"
    )]
    InvalidPermissionRole {
        /// The record type.
        record_type: String,
        /// The role as given.
        role: String,
    },

    /// Two permission rules of one record type share a role and owner flag.
    #[error(
        "record type `{record_type}` has two permission rules for role `{role}` with if_owner \
         {if_owner}"
    )]
    DuplicatePermissionRule {
        /// The record type.
        record_type: String,
        /// The repeated role.
        role: String,
        /// The repeated owner flag.
        if_owner: bool,
    },

    /// A permission rule grants a contradictory set of permissions.
    #[error("record type `{record_type}`: the permission rule for role `{role}` {problem}")]
    InvalidPermissionRule {
        /// The record type.
        record_type: String,
        /// The role.
        role: String,
        /// What is wrong with the rule.
        problem: &'static str,
    },

    /// A link field points at a single record type, which has no id to link to (it is keyed by the
    /// tenant alone).
    #[error(
        "field `{record_type}.{field}` links to single record type `{target}`, which has one \
         record per tenant and no id to link to"
    )]
    LinkToSingle {
        /// The record type.
        record_type: String,
        /// The link field.
        field: String,
        /// The single record type.
        target: String,
    },

    /// A single record type has a table field; child rows are keyed by their parent's id, which a
    /// single does not have.
    #[error(
        "single record type `{record_type}` has table field `{field}`: child rows need a parent \
         with an id"
    )]
    TableOnSingle {
        /// The single record type.
        record_type: String,
        /// The table field.
        field: String,
    },

    /// A field of a single record type is marked unique; with one record per tenant it means
    /// nothing.
    #[error(
        "field `{record_type}.{field}` cannot be unique: `{record_type}` is a single record type, \
         with one record per tenant"
    )]
    UniqueOnSingle {
        /// The single record type.
        record_type: String,
        /// The field.
        field: String,
    },

    /// A single record type sets a plural; its API path is its name, since it has no collection.
    #[error("single record type `{0}` has a plural: its path is its name, with no collection")]
    PluralOnSingle(String),

    /// A list view was asked for a single record type; it has one record per tenant, shown in its
    /// form.
    #[error("record type `{0}` is a single record type: it has a form but no list view")]
    SingleHasNoListView(String),

    /// A list view was asked for a child record type; its rows only appear inside the parent's form.
    #[error("record type `{0}` is a child table: it has no list view of its own")]
    ChildHasNoListView(String),

    /// A generator was asked about a record type the schema does not hold.
    #[error("record type `{0}` is not in the schema")]
    UnknownRecordType(String),

    /// A column or child table was asked for a field the record type does not have (or a field
    /// of the wrong kind: a table field has no column, any other field no child table).
    #[error("record type `{record_type}` has no such field `{field}`")]
    UnknownField {
        /// The record type.
        record_type: String,
        /// The field asked for.
        field: String,
    },

    // Refusals of the migration between two schemas (`alter_tables`).
    /// A field becomes `NOT NULL` on a table that may hold rows, and no value was given for them.
    #[error(
        "field `{record_type}.{field}` becomes NOT NULL on a table that may already hold rows: \
         give a default, a backfill value or a column to copy for it in the alter options"
    )]
    MissingFill {
        /// The record type that holds the field.
        record_type: String,
        /// The field.
        field: String,
    },

    /// The value given for a field's existing rows does not fit the field.
    #[error("the value given for field `{record_type}.{field}` {reason}")]
    InvalidFill {
        /// The record type that holds the field.
        record_type: String,
        /// The field.
        field: String,
        /// What is wrong with it.
        reason: &'static str,
    },

    /// A change would lose stored data, and the alter options do not allow it.
    #[error("{0} would lose stored data: allow it explicitly in the alter options")]
    LossNotAllowed(crate::alter::DataLoss),

    /// A value was given for a field the migration does not make `NOT NULL`.
    #[error(
        "a value was given for field `{record_type}.{field}`, which needs none in this migration"
    )]
    UnusedFill {
        /// The record type named.
        record_type: String,
        /// The field named.
        field: String,
    },

    /// A lossy change was allowed that the migration does not make.
    #[error("{0} was allowed, but this migration does not make that change")]
    UnusedAllow(crate::alter::DataLoss),

    /// A rename in the alter options does not fit the two schemas: its old name is not in the old
    /// schema, its new name not in the new one, a name it uses is still held by something else, or
    /// another rename uses the same name.
    #[error("the rename of {rename} {reason}")]
    InvalidRename {
        /// The rename as given.
        rename: crate::alter::Rename,
        /// What is wrong with it.
        reason: &'static str,
    },

    /// A change between two schemas that no migration can be generated for.
    #[error("record type `{record_type}`: {change}, which cannot be generated as a migration")]
    UnsupportedChange {
        /// The record type.
        record_type: String,
        /// What changed.
        change: &'static str,
    },
}
