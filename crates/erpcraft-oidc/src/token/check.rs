// SPDX-License-Identifier: AGPL-3.0-only
//! The checks of an id token's claims, as a function of the claims, the sign-in and the time: no
//! I/O and no clock.

use std::fmt;

use serde_json::Value;
use subtle::ConstantTimeEq;

use super::claims::Claims;
use super::directory::{directory_of, says_domain_is_verified, says_it_entras_way};
use crate::client::Provider;
use crate::error::TokenRefusal;
use crate::time::UnixTime;

/// How far the provider's clock and this server's may differ.
const LEEWAY_SECS: i64 = 60;

/// The longest subject taken (OpenID Connect Core 1.0, section 2, allows no longer one).
const MAX_SUBJECT_CHARS: usize = 255;

/// Which claim is the person's stable id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectSource {
    /// `sub`, as the standard has it: unique and never given to another person, but another one
    /// for each application at some providers.
    Sub,
    /// `oid`, Microsoft Entra ID's id of the person in their directory, the same for every
    /// application. The token's `tid` must then be the directory the issuer names.
    Oid,
}

/// Who signed in, as the provider vouches for them.
#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    /// The provider that vouches.
    pub issuer: String,
    /// The person's stable id there.
    pub subject: String,
    /// Their email, if the provider says it is verified.
    pub verified_email: Option<String>,
}

// Personal data: `Debug` names the type and the issuer only.
impl fmt::Debug for Identity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Identity").field("issuer", &self.issuer).finish_non_exhaustive()
    }
}

/// What the token must fit.
pub(crate) struct Expected<'a> {
    /// The provider the person was sent to.
    pub(crate) provider: &'a Provider,
    /// The nonce they were sent with.
    pub(crate) nonce: &'a str,
    /// The time.
    pub(crate) now: UnixTime,
}

/// Who `claims` vouches for, once each claim is found to fit `expected`.
///
/// # Errors
/// The first [`TokenRefusal`] met.
pub(crate) fn check(claims: Claims, expected: &Expected<'_>) -> Result<Identity, TokenRefusal> {
    let provider = expected.provider;
    if claims.iss.as_deref() != Some(provider.issuer.as_str()) {
        return Err(TokenRefusal::WrongIssuer);
    }
    check_audience(&claims, &provider.client_id)?;
    check_times(&claims, expected.now)?;
    check_nonce(&claims, expected.nonce)?;
    let subject = subject(&claims, provider)?;
    let verified_email = verified_email(&claims, provider);
    Ok(Identity { issuer: provider.issuer.clone(), subject, verified_email })
}

/// The token is for this application, and was issued to it when it says to whom.
fn check_audience(claims: &Claims, client_id: &str) -> Result<(), TokenRefusal> {
    let audience = claims.aud.as_ref().ok_or(TokenRefusal::MissingClaim("aud"))?;
    if !audience.includes(client_id) {
        return Err(TokenRefusal::WrongAudience);
    }
    match claims.azp.as_deref() {
        Some(party) if party == client_id => Ok(()),
        None if !audience.is_several() => Ok(()),
        _ => Err(TokenRefusal::WrongParty),
    }
}

/// The token is neither expired nor from the future, give or take the leeway.
fn check_times(claims: &Claims, now: UnixTime) -> Result<(), TokenRefusal> {
    let expiry = claims.exp.ok_or(TokenRefusal::MissingClaim("exp"))?;
    let issued = claims.iat.ok_or(TokenRefusal::MissingClaim("iat"))?;
    let latest = now.as_secs().saturating_add(LEEWAY_SECS);
    if expiry.saturating_add(LEEWAY_SECS) <= now.as_secs() {
        return Err(TokenRefusal::Expired);
    }
    if claims.nbf.is_some_and(|not_before| not_before > latest) {
        return Err(TokenRefusal::NotYetValid);
    }
    if issued > latest {
        return Err(TokenRefusal::IssuedInTheFuture);
    }
    Ok(())
}

/// The token was made for this sign-in. Compared in constant time.
fn check_nonce(claims: &Claims, nonce: &str) -> Result<(), TokenRefusal> {
    let sent = claims.nonce.as_deref().ok_or(TokenRefusal::MissingClaim("nonce"))?;
    let is_same: bool = sent.as_bytes().ct_eq(nonce.as_bytes()).into();
    if is_same && !nonce.is_empty() { Ok(()) } else { Err(TokenRefusal::WrongNonce) }
}

/// The person's stable id, from the claim the provider is set up with.
fn subject(claims: &Claims, provider: &Provider) -> Result<String, TokenRefusal> {
    let sub = usable_subject(claims.sub.as_deref(), "sub")?;
    match provider.subject {
        SubjectSource::Sub => Ok(sub.to_owned()),
        SubjectSource::Oid => {
            let directory = directory_of(&provider.issuer).ok_or(TokenRefusal::WrongDirectory)?;
            let stated = claims.tid.as_deref().ok_or(TokenRefusal::MissingClaim("tid"))?;
            if !stated.eq_ignore_ascii_case(&directory) {
                return Err(TokenRefusal::WrongDirectory);
            }
            usable_subject(claims.oid.as_deref(), "oid").map(str::to_owned)
        }
    }
}

/// `subject` if it can be stored and compared: not empty, not too long, no control characters.
fn usable_subject<'a>(
    subject: Option<&'a str>,
    claim: &'static str,
) -> Result<&'a str, TokenRefusal> {
    let subject = subject.ok_or(TokenRefusal::MissingClaim(claim))?;
    let is_usable = !subject.trim().is_empty()
        && subject.chars().count() <= MAX_SUBJECT_CHARS
        && !subject.chars().any(char::is_control);
    if is_usable { Ok(subject) } else { Err(TokenRefusal::BadSubject) }
}

/// The email, if the token says it is verified: with `email_verified`, or, from one organisation's
/// directory at Entra ID, which never sends that, with its own claim about the email's domain.
fn verified_email(claims: &Claims, provider: &Provider) -> Option<String> {
    let is_verified = match &claims.email_verified {
        Some(stated) => *stated == Value::Bool(true),
        None => {
            provider.subject == SubjectSource::Oid
                && says_it_entras_way(&provider.issuer)
                && says_domain_is_verified(claims)
        }
    };
    let email = claims.email.as_deref().filter(|_| is_verified)?;
    let is_usable = !email.trim().is_empty() && !email.chars().any(char::is_control);
    is_usable.then(|| email.to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::claims::Audience;
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const DIRECTORY: &str = "8eaef023-2b34-4da1-9baa-8bc8c9d6a490";

    fn provider(subject: SubjectSource) -> Provider {
        let issuer = match subject {
            SubjectSource::Sub => "https://id.example.com".to_owned(),
            SubjectSource::Oid => format!("https://login.microsoftonline.com/{DIRECTORY}/v2.0"),
        };
        Provider { issuer, client_id: "erp".to_owned(), subject }
    }

    /// Claims that fit [`provider`]`(subject)`.
    fn good(subject: SubjectSource) -> Claims {
        Claims {
            iss: Some(provider(subject).issuer),
            sub: Some("sub-1".to_owned()),
            aud: Some(Audience::One("erp".to_owned())),
            exp: Some(NOW + 300),
            iat: Some(NOW),
            nonce: Some("n-1".to_owned()),
            oid: Some("oid-1".to_owned()),
            tid: Some(DIRECTORY.to_owned()),
            email: Some("ana@example.com".to_owned()),
            ..Claims::default()
        }
    }

    fn outcome(claims: Claims, subject: SubjectSource) -> Result<Identity, TokenRefusal> {
        let provider = provider(subject);
        let now = UnixTime::from_secs(NOW);
        check(claims, &Expected { provider: &provider, nonce: "n-1", now })
    }

    /// The refusal of good claims after `change`.
    fn refusal(change: impl FnOnce(&mut Claims)) -> Option<TokenRefusal> {
        let mut claims = good(SubjectSource::Sub);
        change(&mut claims);
        outcome(claims, SubjectSource::Sub).err()
    }

    fn several(ids: &[&str]) -> Option<Audience> {
        Some(Audience::Several(ids.iter().map(|id| (*id).to_owned()).collect()))
    }

    #[test]
    fn times_are_taken_with_a_minute_of_leeway_and_not_a_second_more() {
        assert_eq!(refusal(|claims| claims.exp = Some(NOW - 59)), None);
        assert_eq!(refusal(|claims| claims.exp = Some(NOW - 60)), Some(TokenRefusal::Expired));
        assert_eq!(refusal(|claims| claims.nbf = Some(NOW + 60)), None);
        let early = refusal(|claims| claims.nbf = Some(NOW + 61));
        assert_eq!(early, Some(TokenRefusal::NotYetValid));
        assert_eq!(refusal(|claims| claims.iat = Some(NOW + 60)), None);
        let future = refusal(|claims| claims.iat = Some(NOW + 61));
        assert_eq!(future, Some(TokenRefusal::IssuedInTheFuture));
        assert_eq!(refusal(|claims| claims.exp = Some(i64::MAX)), None);
        assert_eq!(refusal(|claims| claims.exp = Some(i64::MIN)), Some(TokenRefusal::Expired));
    }

    #[test]
    fn a_token_for_several_must_say_it_was_issued_to_this_application() {
        assert_eq!(refusal(|claims| claims.aud = several(&["erp"])), None);
        let unsaid = refusal(|claims| claims.aud = several(&["erp", "other"]));
        assert_eq!(unsaid, Some(TokenRefusal::WrongParty));
        let said = refusal(|claims| {
            claims.aud = several(&["erp", "other"]);
            claims.azp = Some("erp".to_owned());
        });
        assert_eq!(said, None);
        let other = refusal(|claims| claims.azp = Some("other".to_owned()));
        assert_eq!(other, Some(TokenRefusal::WrongParty));
        let none = refusal(|claims| claims.aud = several(&[]));
        assert_eq!(none, Some(TokenRefusal::WrongAudience));
    }

    #[test]
    fn a_claim_that_must_be_there_is_missed() {
        let missing = |claim| Some(TokenRefusal::MissingClaim(claim));
        assert_eq!(refusal(|claims| claims.iss = None), Some(TokenRefusal::WrongIssuer));
        assert_eq!(refusal(|claims| claims.aud = None), missing("aud"));
        assert_eq!(refusal(|claims| claims.exp = None), missing("exp"));
        assert_eq!(refusal(|claims| claims.iat = None), missing("iat"));
        assert_eq!(refusal(|claims| claims.nonce = None), missing("nonce"));
        assert_eq!(refusal(|claims| claims.sub = None), missing("sub"));
    }

    #[test]
    fn a_subject_that_cannot_be_stored_is_refused() {
        for subject in [String::new(), "  ".to_owned(), "a\0b".to_owned(), "x".repeat(256)] {
            let refused = refusal(|claims| claims.sub = Some(subject.clone()));
            assert_eq!(refused, Some(TokenRefusal::BadSubject), "{subject:?}");
        }
        assert_eq!(refusal(|claims| claims.sub = Some("x".repeat(255))), None);
    }

    #[test]
    fn an_entra_subject_is_the_object_id_in_the_issuers_directory() {
        let oid = SubjectSource::Oid;
        assert_eq!(outcome(good(oid), oid).unwrap().subject, "oid-1");
        let upper = Claims { tid: Some(DIRECTORY.to_uppercase()), ..good(oid) };
        assert!(outcome(upper, oid).is_ok());
        let other = Claims { tid: Some(DIRECTORY.replace('8', "9")), ..good(oid) };
        assert_eq!(outcome(other, oid).err(), Some(TokenRefusal::WrongDirectory));
        let no_tid = Claims { tid: None, ..good(oid) };
        assert_eq!(outcome(no_tid, oid).err(), Some(TokenRefusal::MissingClaim("tid")));
        let no_oid = Claims { oid: None, ..good(oid) };
        assert_eq!(outcome(no_oid, oid).err(), Some(TokenRefusal::MissingClaim("oid")));
    }

    #[test]
    fn an_email_counts_only_when_it_is_verified() {
        let email = |subject, verified: Option<Value>| {
            let claims = Claims { email_verified: verified, ..good(subject) };
            outcome(claims, subject).unwrap().verified_email
        };
        let ana = Some("ana@example.com".to_owned());
        assert_eq!(email(SubjectSource::Sub, Some(json!(true))), ana);
        for not in [None, Some(json!(false)), Some(json!("true")), Some(json!(1))] {
            assert_eq!(email(SubjectSource::Sub, not.clone()), None, "{not:?}");
        }
    }

    #[test]
    fn an_entra_email_counts_only_when_its_domain_is_said_to_be_verified() {
        let email = |subject, change: fn(&mut Claims)| {
            let mut claims = Claims { xms_edov: Some(json!(true)), ..good(subject) };
            change(&mut claims);
            outcome(claims, subject).unwrap().verified_email
        };
        let oid = SubjectSource::Oid;
        assert_eq!(email(oid, |_| ()).as_deref(), Some("ana@example.com"));
        assert_eq!(email(oid, |claims| claims.xms_edov = None), None, "it does not say");
        assert_eq!(email(oid, |claims| claims.xms_edov = Some(json!(false))), None);
        assert_eq!(email(oid, |claims| claims.email_verified = Some(json!(false))), None);
        assert_eq!(email(SubjectSource::Sub, |_| ()), None, "only Entra ID's word for it");
    }

    #[test]
    fn debug_shows_no_personal_data() {
        let identity = outcome(good(SubjectSource::Oid), SubjectSource::Oid).unwrap();
        let shown = format!("{identity:?}");
        assert!(!shown.contains("ana@") && !shown.contains("oid-1"), "{shown}");
    }
}
