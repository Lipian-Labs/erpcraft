// SPDX-License-Identifier: AGPL-3.0-only
//! How a field kept from one schema to the next changed its kind, which decides the SQL its column
//! needs: nothing, a wider type, a cut, a new check or default, or a new column.

use crate::definition::FieldKind;

/// How a field's kind changed, for a field kept (under its name, or renamed).
pub(crate) enum KindChange {
    /// Same kind and parameters.
    Same,
    /// A data field got longer.
    Widen,
    /// A data field got shorter, to this many characters.
    Narrow(u16),
    /// A select field's options changed.
    Options,
    /// A check field's default changed to this.
    Default(bool),
    /// Anything else: a different type, a link to another target, money in another currency
    /// field.
    Other,
}

impl KindChange {
    /// `true` if the column keeps every value it holds through the change.
    pub(crate) fn keeps_values(&self) -> bool {
        matches!(self, Self::Same | Self::Widen | Self::Options | Self::Default(_))
    }
}

/// The change from `old` to `new`; `old` has had its renamed names carried forward first, so a
/// link to a renamed record type is the same link.
pub(crate) fn kind_change(old: &FieldKind, new: &FieldKind) -> KindChange {
    match (old, new) {
        _ if old == new => KindChange::Same,
        (FieldKind::Data { max_length: was }, FieldKind::Data { max_length: is }) if is > was => {
            KindChange::Widen
        }
        (FieldKind::Data { .. }, FieldKind::Data { max_length }) => KindChange::Narrow(*max_length),
        (FieldKind::Select { .. }, FieldKind::Select { .. }) => KindChange::Options,
        (FieldKind::Check { .. }, FieldKind::Check { default }) => KindChange::Default(*default),
        _ => KindChange::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrowed_field_loses_values_and_a_widened_one_keeps_them() {
        let data = |max_length| FieldKind::Data { max_length };
        assert!(kind_change(&data(3), &data(10)).keeps_values());
        assert!(!kind_change(&data(10), &data(3)).keeps_values());
        assert!(!kind_change(&FieldKind::Int, &FieldKind::Text).keeps_values());
    }
}
