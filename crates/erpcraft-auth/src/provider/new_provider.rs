// SPDX-License-Identifier: AGPL-3.0-only
//! A provider to set, as typed, and the checks on it. The table's own checks are the last line.

use super::field_error::ProviderFieldError;
use super::issuer::{check_issuer, default_label};
use super::types::{ProviderKind, SignInProviderSettings};

/// The longest client id `sign_in_providers.client_id` holds.
const MAX_CLIENT_ID_CHARS: usize = 255;
/// The longest secret name `sign_in_providers.secret_name` holds.
const MAX_SECRET_NAME_CHARS: usize = 63;
/// The longest label `sign_in_providers.label` holds.
const MAX_LABEL_CHARS: usize = 60;

/// A provider to set, as typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewSignInProvider<'input> {
    /// The provider's issuer URL, exactly as the provider publishes it.
    pub issuer: &'input str,
    /// ERPCraft's registration at the provider.
    pub client_id: &'input str,
    /// The name the server looks the client secret up by; never the secret.
    pub secret_name: &'input str,
    /// What people call the provider, trimmed. When nobody says: what the tenant calls the same
    /// issuer already, or else a name made from the issuer.
    pub label: Option<&'input str>,
}

impl NewSignInProvider<'_> {
    /// The settings to store for a tenant whose provider now is `old`: with its password rule, or
    /// passwords for everybody when it has none.
    ///
    /// # Errors
    /// The first setting refused.
    pub(super) fn check(
        &self,
        old: Option<&SignInProviderSettings>,
    ) -> Result<SignInProviderSettings, ProviderFieldError> {
        let subject_claim = check_issuer(self.issuer)?;
        if !is_client_id(self.client_id) {
            return Err(ProviderFieldError::ClientId);
        }
        if !is_secret_name(self.secret_name) {
            return Err(ProviderFieldError::SecretName);
        }
        let same_issuer = old.filter(|old| old.issuer == self.issuer);
        let label = match (self.label, same_issuer) {
            (Some(typed), _) => typed.trim().to_owned(),
            (None, Some(old)) => old.label.clone(),
            // A host too long for a label needs one typed.
            (None, None) => default_label(self.issuer).ok_or(ProviderFieldError::Issuer)?,
        };
        if !is_label(&label) {
            return Err(ProviderFieldError::Label);
        }
        Ok(SignInProviderSettings {
            issuer: self.issuer.to_owned(),
            secret_name: self.secret_name.to_owned(),
            label,
            password_sign_in: old.is_none_or(|old| old.password_sign_in),
            kind: ProviderKind::OpenIdConnect {
                client_id: self.client_id.to_owned(),
                subject_claim,
            },
        })
    }
}

fn is_client_id(text: &str) -> bool {
    (1..=MAX_CLIENT_ID_CHARS).contains(&text.len())
        && text.bytes().all(|byte| byte.is_ascii_graphic())
}

pub(crate) fn is_secret_name(text: &str) -> bool {
    (1..=MAX_SECRET_NAME_CHARS).contains(&text.len())
        && text.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
}

pub(crate) fn is_label(trimmed: &str) -> bool {
    (1..=MAX_LABEL_CHARS).contains(&trimmed.chars().count())
        && !trimmed.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::SubjectClaim;

    const NEW: NewSignInProvider<'_> = NewSignInProvider {
        issuer: "https://id.example",
        client_id: "erpcraft",
        secret_name: "entra-acme_1",
        label: Some(" Acme account "),
    };

    #[test]
    fn a_provider_keeps_what_was_typed_and_a_trimmed_label() {
        let settings = NEW.check(None).unwrap();
        assert_eq!((settings.label.as_str(), settings.password_sign_in), ("Acme account", true));
        assert_eq!(settings.kind.subject_claim(), Some(SubjectClaim::Sub));
    }

    #[test]
    fn a_label_left_out_stays_for_the_same_issuer_and_is_made_for_another() {
        let mut old = NEW.check(None).unwrap();
        old.password_sign_in = false;
        let unnamed = NewSignInProvider { label: None, ..NEW };
        let same = unnamed.check(Some(&old)).unwrap();
        assert_eq!((same.label.as_str(), same.password_sign_in), ("Acme account", false));
        let moved = NewSignInProvider { issuer: "https://login.example", ..unnamed };
        assert_eq!(moved.check(Some(&old)).unwrap().label, "login.example");
        assert_eq!(unnamed.check(None).unwrap().label, "id.example");
    }

    #[test]
    fn each_setting_out_of_shape_is_named() {
        let refusal = |new: NewSignInProvider<'_>| new.check(None).unwrap_err();
        for client_id in ["", "a b", "é", &"a".repeat(256)] {
            let refused = refusal(NewSignInProvider { client_id, ..NEW });
            assert_eq!(refused, ProviderFieldError::ClientId, "{client_id:?}");
        }
        for secret_name in ["", "Entra", "a.b", "a b", &"a".repeat(64)] {
            let refused = refusal(NewSignInProvider { secret_name, ..NEW });
            assert_eq!(refused, ProviderFieldError::SecretName, "{secret_name:?}");
        }
        for label in ["", "  ", "one\ntwo", &"a".repeat(61)] {
            let refused = refusal(NewSignInProvider { label: Some(label), ..NEW });
            assert_eq!(refused, ProviderFieldError::Label, "{label:?}");
        }
        let longest = "a".repeat(63);
        assert!(NewSignInProvider { secret_name: &longest, ..NEW }.check(None).is_ok());
    }
}
