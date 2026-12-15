// SPDX-License-Identifier: AGPL-3.0-only
//! [`SignInConfig`]: what the server needs to sign people in through their organisation's OpenID
//! Connect provider, and the environment variables it comes from. Which provider a tenant has is
//! in the database; here is only what belongs to this server: the address browsers reach it at,
//! and the folder its secrets are in. Both are optional, and a tenant without a provider needs
//! neither.

use std::path::PathBuf;

use super::env::SettingsError;

/// The address browsers reach this server at, as an origin.
const PUBLIC_URL: &str = "ERPCRAFT_PUBLIC_URL";
/// The folder with one file per secret.
const SECRETS_DIR: &str = "ERPCRAFT_SECRETS_DIR";

/// Signing in through a provider: this server's own address and secrets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignInConfig {
    /// The origin browsers reach this server at (`https://erp.example.com`, no `/` at the end),
    /// from which the redirect address registered at the provider is made; `None` by default.
    pub public_url: Option<String>,
    /// The folder with one file per secret, named as the provider's settings name it; `None` by
    /// default. A file is read each time it is needed.
    pub secrets_dir: Option<PathBuf>,
}

impl SignInConfig {
    /// Sets the two from `ERPCRAFT_PUBLIC_URL` (an `https` origin, or an `http` one on this
    /// machine) and `ERPCRAFT_SECRETS_DIR`, read through `lookup`, which gives a variable's value
    /// by name; one that is unset stays as it is.
    ///
    /// # Errors
    /// [`SettingsError::Invalid`] for an address that is not such an origin, or a blank folder.
    /// Values are never repeated.
    pub fn read_env(
        &mut self,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<(), SettingsError> {
        if let Some(url) = lookup(PUBLIC_URL) {
            let origin = erpcraft_oidc::web_origin(url.trim())
                .map_err(|_invalid| SettingsError::Invalid(PUBLIC_URL))?;
            self.public_url = Some(origin);
        }
        if let Some(folder) = lookup(SECRETS_DIR) {
            if folder.trim().is_empty() {
                return Err(SettingsError::Invalid(SECRETS_DIR));
            }
            self.secrets_dir = Some(PathBuf::from(folder));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(variables: &[(&str, &str)]) -> Result<SignInConfig, SettingsError> {
        let mut config = SignInConfig::default();
        config.read_env(|name| {
            let found = variables.iter().find(|(variable, _)| *variable == name);
            found.map(|(_, value)| (*value).to_owned())
        })?;
        Ok(config)
    }

    #[test]
    fn both_are_optional() {
        assert_eq!(read(&[]), Ok(SignInConfig { public_url: None, secrets_dir: None }));
    }

    #[test]
    fn the_address_is_kept_as_an_origin() {
        for (text, origin) in [
            ("https://erp.example.com", "https://erp.example.com"),
            (" https://erp.example.com/ ", "https://erp.example.com"),
            ("http://127.0.0.1:8080", "http://127.0.0.1:8080"),
        ] {
            let config = read(&[(PUBLIC_URL, text)]).unwrap();
            assert_eq!(config.public_url.as_deref(), Some(origin), "{text}");
        }
    }

    #[test]
    fn an_address_that_is_not_https_or_has_a_path_is_refused() {
        for text in ["", "erp.example.com", "http://erp.example.com", "https://example.com/erp"] {
            let refused = read(&[(PUBLIC_URL, text)]);
            assert_eq!(refused, Err(SettingsError::Invalid(PUBLIC_URL)), "{text:?}");
        }
    }

    #[test]
    fn the_folder_is_taken_as_written_unless_blank() {
        let config = read(&[(SECRETS_DIR, "/run/secrets/erpcraft")]).unwrap();
        assert_eq!(config.secrets_dir, Some(PathBuf::from("/run/secrets/erpcraft")));
        assert_eq!(read(&[(SECRETS_DIR, " ")]), Err(SettingsError::Invalid(SECRETS_DIR)));
    }
}
