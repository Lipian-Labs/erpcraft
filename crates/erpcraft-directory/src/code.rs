// SPDX-License-Identifier: AGPL-3.0-only
//! What an LDAP result code means here (RFC 4511, appendix A). Pure: nothing here touches the
//! network.
//!
//! Active Directory answers every refused bind with `invalidCredentials` (49) and says why in its
//! diagnostic text (`... data 775, ...`). That subcode is read for the log and the text is then
//! dropped: it is never kept or shown.

use crate::error::{Problem, Refusal, Step};

/// `success`.
pub(crate) const SUCCESS: u32 = 0;
/// `sizeLimitExceeded`: more entries than were asked for.
pub(crate) const SIZE_LIMIT_EXCEEDED: u32 = 4;
/// `referral`.
const REFERRAL: u32 = 10;
/// `constraintViolation`: 389 DS and FreeIPA answer a bind to a locked account with it.
const CONSTRAINT_VIOLATION: u32 = 19;
/// `noSuchObject`: the base does not exist.
const NO_SUCH_OBJECT: u32 = 32;
/// `inappropriateAuthentication`: the entry has no password to check.
const INAPPROPRIATE_AUTHENTICATION: u32 = 48;
/// `invalidCredentials`.
const INVALID_CREDENTIALS: u32 = 49;
/// `insufficientAccessRights`.
const INSUFFICIENT_ACCESS_RIGHTS: u32 = 50;
/// `busy`.
const BUSY: u32 = 51;
/// `unavailable`.
const UNAVAILABLE: u32 = 52;
/// `unwillingToPerform`: 389 DS and FreeIPA answer a bind to an inactivated account with it.
const UNWILLING_TO_PERFORM: u32 = 53;

/// What a bind's answer means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BindAnswer {
    /// The password is right.
    Accepted,
    /// The credentials were refused: final, no other server is asked.
    Refused(Refusal),
    /// This server can't answer now: the next may.
    TryNext(Problem),
}

/// What the answer to the person's own bind means.
pub(crate) fn user_bind(code: u32, text: &str) -> BindAnswer {
    match code {
        SUCCESS => BindAnswer::Accepted,
        INVALID_CREDENTIALS => {
            BindAnswer::Refused(active_directory_reason(text).unwrap_or(Refusal::WrongPassword))
        }
        INAPPROPRIATE_AUTHENTICATION | INSUFFICIENT_ACCESS_RIGHTS => {
            BindAnswer::Refused(Refusal::WrongPassword)
        }
        UNWILLING_TO_PERFORM => BindAnswer::Refused(Refusal::Disabled),
        CONSTRAINT_VIOLATION => BindAnswer::Refused(Refusal::Locked),
        other => BindAnswer::TryNext(unavailable_or_unexpected(Step::UserBind, other)),
    }
}

/// What the answer to the service account's bind means: a refusal is final, since every server
/// of the directory would refuse it too and each try counts towards its lock-out.
pub(crate) fn service_bind(code: u32) -> Result<(), ServiceAnswer> {
    match code {
        SUCCESS => Ok(()),
        INVALID_CREDENTIALS
        | INAPPROPRIATE_AUTHENTICATION
        | INSUFFICIENT_ACCESS_RIGHTS
        | UNWILLING_TO_PERFORM
        | CONSTRAINT_VIOLATION => Err(ServiceAnswer::Refused(Problem::ServiceRefused(code))),
        other => Err(ServiceAnswer::TryNext(unavailable_or_unexpected(Step::ServiceBind, other))),
    }
}

/// Why the service account's bind did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ServiceAnswer {
    /// Refused: final.
    Refused(Problem),
    /// This server can't answer now, or answered what is not expected: the next may do better.
    TryNext(Problem),
}

/// What a search's final result means, when it is not a success.
pub(crate) fn search(code: u32) -> Problem {
    match code {
        NO_SUCH_OBJECT => Problem::BaseMissing,
        other => unavailable_or_unexpected(Step::Search, other),
    }
}

fn unavailable_or_unexpected(step: Step, code: u32) -> Problem {
    match code {
        BUSY => Problem::Busy(step),
        UNAVAILABLE => Problem::Unavailable(step),
        REFERRAL => Problem::Referral(step),
        code => Problem::Unexpected { step, code },
    }
}

/// The reason in Active Directory's diagnostic text: `80090308: LdapErr: DSID-0C09044E,
/// comment: AcceptSecurityContext error, data 775, v4563`.
fn active_directory_reason(text: &str) -> Option<Refusal> {
    let (_, after) = text.split_once("data ")?;
    let subcode: String = after.chars().take_while(char::is_ascii_hexdigit).collect();
    match subcode.to_ascii_lowercase().as_str() {
        "52e" => Some(Refusal::WrongPassword),
        "525" => Some(Refusal::UnknownName),
        "530" | "531" => Some(Refusal::NotPermitted),
        "532" | "773" => Some(Refusal::MustChangePassword),
        "533" => Some(Refusal::Disabled),
        "701" => Some(Refusal::Expired),
        "775" => Some(Refusal::Locked),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ad_text(subcode: &str) -> String {
        format!(
            "80090308: LdapErr: DSID-0C09044E, comment: AcceptSecurityContext error, data \
             {subcode}, v4563\0"
        )
    }

    #[test]
    fn active_directory_says_why_a_bind_was_refused() {
        for (subcode, refusal) in [
            ("52e", Refusal::WrongPassword),
            ("525", Refusal::UnknownName),
            ("530", Refusal::NotPermitted),
            ("532", Refusal::MustChangePassword),
            ("533", Refusal::Disabled),
            ("701", Refusal::Expired),
            ("773", Refusal::MustChangePassword),
            ("775", Refusal::Locked),
            ("999", Refusal::WrongPassword),
        ] {
            assert_eq!(user_bind(49, &ad_text(subcode)), BindAnswer::Refused(refusal), "{subcode}");
        }
        assert_eq!(user_bind(49, ""), BindAnswer::Refused(Refusal::WrongPassword));
    }

    #[test]
    fn a_busy_server_is_left_for_the_next_and_a_refusal_is_final() {
        assert_eq!(user_bind(0, ""), BindAnswer::Accepted);
        assert_eq!(user_bind(51, ""), BindAnswer::TryNext(Problem::Busy(Step::UserBind)));
        assert_eq!(user_bind(52, ""), BindAnswer::TryNext(Problem::Unavailable(Step::UserBind)));
        assert_eq!(user_bind(53, ""), BindAnswer::Refused(Refusal::Disabled));
        assert_eq!(user_bind(19, ""), BindAnswer::Refused(Refusal::Locked));
        assert_eq!(
            user_bind(80, ""),
            BindAnswer::TryNext(Problem::Unexpected { step: Step::UserBind, code: 80 })
        );
        assert_eq!(service_bind(0), Ok(()));
        assert_eq!(service_bind(49), Err(ServiceAnswer::Refused(Problem::ServiceRefused(49))));
        assert_eq!(service_bind(51), Err(ServiceAnswer::TryNext(Problem::Busy(Step::ServiceBind))));
        assert_eq!(search(32), Problem::BaseMissing);
        assert_eq!(search(10), Problem::Referral(Step::Search));
    }
}
