// SPDX-License-Identifier: AGPL-3.0-only
//! [`Position`]: a place in the change feed, the pair `(txid, id)` of an audit row, and its text
//! form, the [`FeedCursor`] a client keeps (`"<txid>.<id>"`).
//!
//! The feed orders rows by the id of the transaction that wrote them, then by the row's own id,
//! and releases a row only once every transaction with a smaller id has ended (the migration
//! `20261217090000_change_feed.sql` explains why): so positions only ever grow, and a client
//! that resumes after a position misses nothing. The text is parsed strictly: two runs of
//! decimal digits joined by one dot, no sign, no spaces, no leading zero, each fitting a
//! `bigint`; anything else is refused.

use std::fmt;

use erpcraft_api::FeedCursor;

/// The separator between the transaction id and the row id.
const SEPARATOR: char = '.';

/// The most digits a non-negative `bigint` has (9 223 372 036 854 775 807).
const MAX_DIGITS: usize = 19;

/// A place in the change feed. Ordered by transaction id, then row id (the field order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Position {
    /// The id of the transaction that wrote the row (`audit_log.txid`, an `xid8`).
    pub(crate) txid: i64,
    /// The row's id (`audit_log.id`).
    pub(crate) id: i64,
}

impl Position {
    /// Before every row: the feed's position while the audit log is empty.
    pub(crate) const START: Self = Self { txid: 0, id: 0 };

    /// The position `cursor` names, if it is one this feed writes.
    pub(crate) fn parse(cursor: &FeedCursor) -> Option<Self> {
        let (txid, id) = cursor.0.split_once(SEPARATOR)?;
        Some(Self { txid: number(txid)?, id: number(id)? })
    }

    /// The cursor a client keeps for this position.
    pub(crate) fn cursor(self) -> FeedCursor {
        FeedCursor(self.to_string())
    }
}

impl fmt::Display for Position {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}{SEPARATOR}{}", self.txid, self.id)
    }
}

/// `text` as a non-negative `bigint`, if it is written the one way this feed writes numbers.
fn number(text: &str) -> Option<i64> {
    let digits_only = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let leading_zero = text.len() > 1 && text.starts_with('0');
    if !digits_only || leading_zero || text.len() > MAX_DIGITS {
        return None;
    }
    text.parse::<i64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Option<Position> {
        Position::parse(&FeedCursor(text.to_owned()))
    }

    #[test]
    fn a_cursor_is_the_transaction_id_and_the_row_id() {
        assert_eq!(parse("12.34"), Some(Position { txid: 12, id: 34 }));
        assert_eq!(parse("0.0"), Some(Position::START));
        let max = parse("9223372036854775807.9223372036854775807").unwrap();
        assert_eq!((max.txid, max.id), (i64::MAX, i64::MAX));
    }

    #[test]
    fn a_position_writes_the_cursor_it_parses_from() {
        let position = Position { txid: 770, id: 5 };
        assert_eq!(position.cursor(), FeedCursor("770.5".to_owned()));
        assert_eq!(Position::parse(&position.cursor()), Some(position));
    }

    #[test]
    fn anything_else_is_refused() {
        for text in [
            "",
            ".",
            "12",
            "12.",
            ".34",
            "12.34.56",
            "-1.2",
            "1.-2",
            "+1.2",
            " 1.2",
            "1.2 ",
            "01.2",
            "1.02",
            "1,2",
            "a.b",
            "1e3.2",
            "9223372036854775808.1",
            "1.99999999999999999999",
            "１.２",
        ] {
            assert_eq!(parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn positions_order_by_transaction_first_then_row() {
        // A row written later by an older transaction comes before a newer transaction's row.
        let older_transaction_later_row = Position { txid: 100, id: 9 };
        let newer_transaction_earlier_row = Position { txid: 101, id: 3 };
        assert!(older_transaction_later_row < newer_transaction_earlier_row);
        assert!(Position { txid: 100, id: 3 } < Position { txid: 100, id: 9 });
        assert!(Position::START < Position { txid: 1, id: 0 });
    }
}
