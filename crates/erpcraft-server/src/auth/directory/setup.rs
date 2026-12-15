// SPDX-License-Identifier: AGPL-3.0-only
//! [`DirectorySetup`]: a tenant's directory as the database has it, put together with what this
//! server keeps: the service account's password and the CA certificates, read from their files
//! each time, so a password that was changed is used at once.
//!
//! erpcraft-auth and erpcraft-directory each have their own kind and security, with the same
//! words; they are converted by word, so neither crate depends on the other.

use erpcraft_auth::{DirectorySettings, SignInProviderSettings};
use erpcraft_directory::{Access, Directory, DirectoryKind, Security};
use erpcraft_secrets::{read_certificates, read_secret};

use super::failure::DirectoryFailure;
use crate::config::SignInConfig;

/// Everything asking a directory needs.
pub(super) struct DirectorySetup {
    /// Where the directory is and how to search it.
    pub(super) directory: Directory,
    /// The service account's password and the CA certificates to trust.
    pub(super) access: Access,
}

impl DirectorySetup {
    /// The setup of `settings` (a provider) and `directory` (its directory's settings) on this
    /// server, the secrets read now.
    ///
    /// # Errors
    /// [`DirectoryFailure`] when the secrets folder is not configured, a secret can't be read, or
    /// a word is not known.
    pub(super) async fn load(
        config: &SignInConfig,
        (settings, directory): (&SignInProviderSettings, &DirectorySettings),
    ) -> Result<Self, DirectoryFailure> {
        let folder = config.secrets_dir.as_deref().ok_or(DirectoryFailure::NoSecretsFolder)?;
        let bind_password =
            read_secret(folder, &settings.secret_name).await.map_err(DirectoryFailure::Secret)?;
        let ca_pem = match &directory.ca_name {
            Some(name) => Some(
                read_certificates(folder, name).await.map_err(DirectoryFailure::Certificates)?,
            ),
            None => None,
        };
        Ok(Self { directory: directory_of(directory)?, access: Access { bind_password, ca_pem } })
    }
}

/// `settings` as erpcraft-directory takes them.
fn directory_of(settings: &DirectorySettings) -> Result<Directory, DirectoryFailure> {
    let kind = DirectoryKind::from_word(settings.kind.as_str());
    let security = Security::from_word(settings.security.as_str());
    let (Some(kind), Some(security)) = (kind, security) else {
        return Err(DirectoryFailure::UnknownWord);
    };
    Ok(Directory {
        kind,
        security,
        servers: settings.servers.clone(),
        base_dn: settings.base_dn.clone(),
        bind_dn: settings.bind_dn.clone(),
    })
}

#[cfg(test)]
mod tests {
    use erpcraft_auth::{DirectoryKind as AuthKind, DirectorySecurity};

    use super::*;

    fn settings(kind: AuthKind, security: DirectorySecurity) -> DirectorySettings {
        DirectorySettings {
            kind,
            security,
            servers: vec!["dc1.contoso.com".to_owned()],
            base_dn: "DC=Contoso,DC=com".to_owned(),
            bind_dn: "CN=erpcraft,DC=Contoso,DC=com".to_owned(),
            ca_name: None,
        }
    }

    #[test]
    fn every_kind_and_security_of_auth_is_one_the_directory_client_knows() {
        for kind in AuthKind::ALL {
            for security in DirectorySecurity::ALL {
                let directory = directory_of(&settings(kind, security)).unwrap();
                assert_eq!(directory.kind.as_str(), kind.as_str());
                assert_eq!(directory.security.as_str(), security.as_str());
                assert_eq!(directory.base_dn, "DC=Contoso,DC=com");
            }
        }
    }

    #[tokio::test]
    async fn a_server_without_a_secrets_folder_is_not_set_up() {
        let directory = settings(AuthKind::ActiveDirectory, DirectorySecurity::Ldaps);
        let provider = SignInProviderSettings {
            issuer: "ldap:dc=contoso,dc=com".to_owned(),
            secret_name: "contoso-ldap".to_owned(),
            label: "Contoso".to_owned(),
            password_sign_in: true,
            kind: erpcraft_auth::ProviderKind::Directory(directory.clone()),
        };
        let loaded = DirectorySetup::load(&SignInConfig::default(), (&provider, &directory)).await;
        assert!(matches!(loaded, Err(DirectoryFailure::NoSecretsFolder)));
    }
}
