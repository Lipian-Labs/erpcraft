// SPDX-License-Identifier: AGPL-3.0-only
//! The names Postgres gives the constraints [`crate::create_tables`] leaves unnamed.
//!
//! `create_tables` writes `UNIQUE (...)`, `CHECK (...)`, `PRIMARY KEY (...)` and `FOREIGN KEY
//! (...)` without a name, so Postgres chooses one: `<table>_<columns joined by _>_key` for a unique
//! key, `<table>_<column>_check` for a check on one column, `<table>_pkey` for the primary key,
//! `<table>_<columns joined by _>_fkey` for a foreign key, and `<table>_<column>_seq` for the
//! sequence behind an identity column. A migration that drops one of them, or renames it after its
//! table or column, must name it, so this module chooses the same name the same way: the rule of
//! Postgres's `makeObjectName` and `ChooseIndexNameAddition` (`src/backend/commands/indexcmds.c`),
//! which shortens the longer of the two parts first until the name fits in 63 bytes. The rule is
//! described here in our words, not copied.
//!
//! Postgres adds a number to the name only when another relation or constraint of the schema
//! already has it, which no table generated from a checked schema causes; the Postgres tests in
//! `erpcraft-db` drop every kind of constraint by these names, so a difference fails there.

use crate::error::MetaError;
use crate::ident::{MAX_IDENTIFIER_LENGTH, SqlIdent};

/// The suffix Postgres gives a unique key's name.
const UNIQUE_LABEL: &str = "key";

/// The suffix Postgres gives a check constraint's name.
const CHECK_LABEL: &str = "check";

/// The suffix Postgres gives a primary key's name (and its index's).
const PRIMARY_KEY_LABEL: &str = "pkey";

/// The suffix Postgres gives a foreign key's name.
const FOREIGN_KEY_LABEL: &str = "fkey";

/// The suffix Postgres gives the sequence behind an identity column.
const SEQUENCE_LABEL: &str = "seq";

/// The column that leads every per-tenant key.
pub(crate) const TENANT_COLUMN: &str = "tenant_id";

/// Postgres stops adding column names to an index name once the list reaches this many bytes
/// (`NAMEDATALEN`).
const NAME_DATA_LENGTH: usize = MAX_IDENTIFIER_LENGTH.saturating_add(1);

/// The name Postgres gives `UNIQUE ("tenant_id", column)` on `table`.
///
/// # Errors
/// [`MetaError`] only if the rule above were broken (the name is checked again).
pub(crate) fn unique_key(table: &SqlIdent, column: &str) -> Result<SqlIdent, MetaError> {
    let columns = column_list(&[TENANT_COLUMN, column]);
    SqlIdent::generated(object_name(table.as_str(), Some(&columns), UNIQUE_LABEL))
}

/// The name Postgres gives a `CHECK` on `table` that reads only `column`.
///
/// # Errors
/// [`MetaError`] only if the rule above were broken (the name is checked again).
pub(crate) fn column_check(table: &SqlIdent, column: &str) -> Result<SqlIdent, MetaError> {
    SqlIdent::generated(object_name(table.as_str(), Some(column), CHECK_LABEL))
}

/// The name Postgres gives the primary key of `table` (no column names: `<table>_pkey`).
///
/// # Errors
/// [`MetaError`] only if the rule above were broken (the name is checked again).
pub(crate) fn primary_key(table: &SqlIdent) -> Result<SqlIdent, MetaError> {
    SqlIdent::generated(object_name(table.as_str(), None, PRIMARY_KEY_LABEL))
}

/// The name Postgres gives a `FOREIGN KEY (columns...)` on `table`: the referencing columns
/// joined like a unique key's, whatever table they reference.
///
/// # Errors
/// [`MetaError`] only if the rule above were broken (the name is checked again).
pub(crate) fn foreign_key(table: &SqlIdent, columns: &[&str]) -> Result<SqlIdent, MetaError> {
    let columns = column_list(columns);
    SqlIdent::generated(object_name(table.as_str(), Some(&columns), FOREIGN_KEY_LABEL))
}

/// The name Postgres gives the sequence behind the identity column `column` of `table`.
///
/// # Errors
/// [`MetaError`] only if the rule above were broken (the name is checked again).
pub(crate) fn identity_sequence(table: &SqlIdent, column: &str) -> Result<SqlIdent, MetaError> {
    SqlIdent::generated(object_name(table.as_str(), Some(column), SEQUENCE_LABEL))
}

/// Column names joined by `_`, stopping after the name that makes the list reach
/// [`NAME_DATA_LENGTH`] bytes.
fn column_list(columns: &[&str]) -> String {
    let mut list = String::new();
    for column in columns {
        if !list.is_empty() {
            list.push('_');
        }
        list.push_str(column);
        if list.len() >= NAME_DATA_LENGTH {
            break;
        }
    }
    list
}

/// `first_second_label`, with `first` and `second` shortened (the longer one first, one character
/// at a time) until the whole fits in [`MAX_IDENTIFIER_LENGTH`]. Names here are ASCII, so
/// characters and bytes agree.
fn object_name(first: &str, second: Option<&str>, label: &str) -> String {
    let separators = if second.is_some() { 2 } else { 1 };
    let available = MAX_IDENTIFIER_LENGTH.saturating_sub(label.len().saturating_add(separators));
    let mut first_length = first.len();
    let mut second_length = second.map_or(0, str::len);
    while first_length.saturating_add(second_length) > available {
        if first_length > second_length {
            first_length = first_length.saturating_sub(1);
        } else {
            second_length = second_length.saturating_sub(1);
        }
    }
    let mut name: String = first.chars().take(first_length).collect();
    if let Some(second) = second {
        name.push('_');
        name.extend(second.chars().take(second_length));
    }
    name.push('_');
    name.push_str(label);
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ident(name: &str) -> SqlIdent {
        SqlIdent::new("test", name).unwrap()
    }

    #[test]
    fn short_names_are_table_columns_and_label() {
        let key = unique_key(&ident("company"), "abbr").unwrap();
        assert_eq!(key.as_str(), "company_tenant_id_abbr_key");
        let check = column_check(&ident("item"), "kind").unwrap();
        assert_eq!(check.as_str(), "item_kind_check");
    }

    #[test]
    fn a_child_table_keeps_its_double_underscore() {
        let table = SqlIdent::child_table(&ident("order"), &ident("rows")).unwrap();
        let check = column_check(&table, "kind").unwrap();
        assert_eq!(check.as_str(), "order__rows_kind_check");
    }

    /// Worked by hand from the rule: 63 bytes leave 58 for the two parts after the two `_` and
    /// `key`; the column list (`tenant_id_` and 50 `c`, 60 bytes) is longer than the table (10
    /// `t`), so only it loses bytes, until the parts total 58: 10 and 48.
    #[test]
    fn long_names_shorten_the_longer_part_first() {
        let table = "t".repeat(10);
        let column = "c".repeat(50);
        let name = unique_key(&ident(&table), &column).unwrap();
        assert_eq!(name.as_str(), format!("{table}_tenant_id_{}_key", "c".repeat(38)));
        assert_eq!(name.as_str().len(), MAX_IDENTIFIER_LENGTH);
    }

    /// The same column list with a 40-byte table: the list shrinks to 40, then the two shrink in
    /// turn (the list first on a tie) until they total 58: 29 each, so 19 `c` stay.
    #[test]
    fn parts_of_equal_length_shorten_in_turn() {
        let table = "t".repeat(40);
        let column = "c".repeat(50);
        let name = unique_key(&ident(&table), &column).unwrap();
        let expected = format!("{}_tenant_id_{}_key", "t".repeat(29), "c".repeat(19));
        assert_eq!(name.as_str(), expected);
    }

    /// Both parts at 63 bytes: they shorten in turn until they total 63 - 7 = 56, 28 each.
    #[test]
    fn two_long_parts_shorten_evenly() {
        let table = "t".repeat(63);
        let column = "c".repeat(63);
        let name = column_check(&ident(&table), &column).unwrap();
        assert_eq!(name.as_str(), format!("{}_{}_check", "t".repeat(28), "c".repeat(28)));
    }

    #[test]
    fn keys_and_sequences_follow_the_same_rule() {
        let item = ident("item");
        assert_eq!(primary_key(&item).unwrap().as_str(), "item_pkey");
        assert_eq!(identity_sequence(&item, "id").unwrap().as_str(), "item_id_seq");
        let rows = SqlIdent::child_table(&ident("order"), &ident("rows")).unwrap();
        let parent = foreign_key(&rows, &[TENANT_COLUMN, "parent"]).unwrap();
        assert_eq!(parent.as_str(), "order__rows_tenant_id_parent_fkey");
        let tenant = foreign_key(&item, &[TENANT_COLUMN]).unwrap();
        assert_eq!(tenant.as_str(), "item_tenant_id_fkey");
    }

    /// A primary key's name has one part: a 63-byte table keeps 63 - 5 = 58 bytes before `_pkey`.
    #[test]
    fn a_long_primary_key_name_shortens_the_table() {
        let table = "t".repeat(63);
        let name = primary_key(&ident(&table)).unwrap();
        assert_eq!(name.as_str(), format!("{}_pkey", "t".repeat(58)));
    }
}
