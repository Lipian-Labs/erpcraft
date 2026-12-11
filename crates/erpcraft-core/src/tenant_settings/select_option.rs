// SPDX-License-Identifier: AGPL-3.0-only
//! The settings that are one of a fixed list (date format, time format, first day of the week):
//! each is an enum whose text forms are exactly the record type's Select options, so the list is
//! written once, here, and `tenant_settings`'s options are built from it.

/// A setting chosen from a fixed list, whose text forms are the record type's Select options.
pub trait SelectOption: Copy + Sized + 'static {
    /// What the setting is called, for error messages (`date format`).
    const WHAT: &'static str;

    /// Every value, in the order the form lists them.
    const ALL: &'static [Self];

    /// The value's text form: the stored value and the Select option.
    fn as_str(self) -> &'static str;

    /// Every text form, in order: the record type's Select options.
    fn options() -> Vec<&'static str> {
        Self::ALL.iter().map(|value| value.as_str()).collect()
    }

    /// The value whose text form is exactly `text`.
    ///
    /// # Errors
    /// [`UnknownOption`] if no value has that text form (the comparison is exact, case included).
    fn from_option(text: &str) -> Result<Self, UnknownOption> {
        Self::ALL
            .iter()
            .copied()
            .find(|value| value.as_str() == text)
            .ok_or_else(|| UnknownOption { what: Self::WHAT, value: text.to_owned() })
    }
}

/// A value that is not one of a setting's options.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{value:?} is not a {what} ERPCraft knows")]
pub struct UnknownOption {
    /// What the setting is called (`date format`).
    pub what: &'static str,
    /// The value as given.
    pub value: String,
}
