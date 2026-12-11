// SPDX-License-Identifier: AGPL-3.0-only
//! Safe SQL identifiers and literals.
//!
//! Names from definitions only reach SQL through [`SqlIdent`], which accepts a small character set
//! and always double-quotes. `__` is refused in names from definitions so the generated child
//! table names (`parent__field`) can never collide with a defined one.

use crate::error::MetaError;

/// Longest identifier Postgres keeps without truncating (`NAMEDATALEN - 1`).
pub const MAX_IDENTIFIER_LENGTH: usize = 63;

/// Separator between a parent record type and its table field in a child table's name.
const CHILD_TABLE_SEPARATOR: &str = "__";

/// An identifier that has been checked and may be quoted into SQL.
///
/// Only this crate makes one, from a checked definition ([`crate::Schema::table_ident`],
/// [`crate::Schema::link_columns`]); other crates can quote it but never build one from text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlIdent(String);

impl SqlIdent {
    /// Checks a name taken from a definition.
    pub(crate) fn new(what: &'static str, value: &str) -> Result<Self, MetaError> {
        if is_safe_name(value) {
            Ok(Self(value.to_owned()))
        } else {
            Err(MetaError::InvalidIdentifier { what, value: value.to_owned() })
        }
    }

    /// The table holding the rows of a parent's table field.
    pub(crate) fn child_table(parent: &Self, field: &Self) -> Result<Self, MetaError> {
        let name = format!("{}{CHILD_TABLE_SEPARATOR}{}", parent.0, field.0);
        if name.len() > MAX_IDENTIFIER_LENGTH {
            return Err(MetaError::IdentifierTooLong(name));
        }
        Ok(Self(name))
    }

    /// A name built from checked identifiers, such as the name Postgres gives a constraint. It may
    /// hold `__` (a child table's name is part of it), but nothing outside the safe character set.
    pub(crate) fn generated(name: String) -> Result<Self, MetaError> {
        if name.len() > MAX_IDENTIFIER_LENGTH {
            return Err(MetaError::IdentifierTooLong(name));
        }
        let mut chars = name.chars();
        let starts_with_letter = chars.next().is_some_and(|c| c.is_ascii_lowercase());
        if starts_with_letter
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            Ok(Self(name))
        } else {
            Err(MetaError::InvalidIdentifier { what: "generated name", value: name })
        }
    }

    /// The identifier, double-quoted for SQL.
    pub fn quoted(&self) -> String {
        format!("\"{}\"", self.0)
    }

    /// The identifier as written in the definition.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `true` for 1–63 characters of `a-z`, `0-9` and `_`, starting with a letter, without `__`.
pub(crate) fn is_safe_name(value: &str) -> bool {
    let mut chars = value.chars();
    let starts_with_letter = chars.next().is_some_and(|c| c.is_ascii_lowercase());
    starts_with_letter
        && value.len() <= MAX_IDENTIFIER_LENGTH
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !value.contains(CHILD_TABLE_SEPARATOR)
}

/// A SQL string literal. Callers pass only text already checked to hold no control characters;
/// quotes are doubled (Postgres reads backslashes literally with `standard_conforming_strings`).
pub(crate) fn sql_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_snake_case_names() {
        for name in ["company", "mode_of_payment", "a1", "x_2_y"] {
            assert!(is_safe_name(name), "{name}");
        }
    }

    #[test]
    fn refuses_names_that_could_break_out_of_a_quoted_identifier() {
        let long = "a".repeat(MAX_IDENTIFIER_LENGTH + 1);
        for name in ["", "Company", "1abc", "_abc", "a b", "a\"b", "a;drop", "a__b", "ä", &long] {
            assert!(!is_safe_name(name), "{name:?}");
        }
    }

    #[test]
    fn quotes_identifiers() {
        let ident = SqlIdent::new("field", "user").unwrap();
        assert_eq!(ident.quoted(), "\"user\"");
    }

    #[test]
    fn child_table_name_is_parent_and_field() {
        let parent = SqlIdent::new("record type", "mode_of_payment").unwrap();
        let field = SqlIdent::new("field", "accounts").unwrap();
        assert_eq!(
            SqlIdent::child_table(&parent, &field).unwrap().as_str(),
            "mode_of_payment__accounts"
        );
    }

    #[test]
    fn child_table_name_over_63_characters_is_refused() {
        let parent = SqlIdent::new("record type", &"p".repeat(40)).unwrap();
        let field = SqlIdent::new("field", &"f".repeat(22)).unwrap();
        assert!(matches!(
            SqlIdent::child_table(&parent, &field),
            Err(MetaError::IdentifierTooLong(_))
        ));
    }

    #[test]
    fn literal_doubles_single_quotes() {
        assert_eq!(sql_literal("O'Brien"), "'O''Brien'");
        assert_eq!(sql_literal(r"a\b"), r"'a\b'");
    }
}
