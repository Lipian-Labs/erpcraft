// SPDX-License-Identifier: AGPL-3.0-only
//! Why a user's details are refused. The messages name the field, never the value typed.

use thiserror::Error;

/// A user field whose value is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum UserFieldError {
    /// Not an email address, or longer than the field holds.
    #[error("the email is not a valid address")]
    Email,
    /// Empty after trimming, or longer than the field holds.
    #[error("the full name is empty or too long")]
    FullName,
    /// Not shaped like a language tag (`en`, `en-US`, `pt-BR`).
    #[error("the language is not a language tag")]
    Language,
    /// Not shaped like an IANA time zone name (`UTC`, `America/Chicago`).
    #[error("the time zone is not a time zone name")]
    TimeZone,
}
