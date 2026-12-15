// SPDX-License-Identifier: AGPL-3.0-only
//! [`Setup`]: a tenant's provider as the database has it, put together with what this server
//! adds: the address the provider sends the browser back to, and the client secret.

use erpcraft_api::PROVIDER_CALLBACK_PATH;
use erpcraft_auth::clock::Timestamp;
use erpcraft_auth::{ProviderKind, SignInProviderSettings, SubjectClaim};
use erpcraft_oidc::{ClientSecret, Provider, SubjectSource, UnixTime};
use erpcraft_secrets::read_secret;

use super::failure::ProviderFailure;
use crate::config::SignInConfig;

/// Microseconds in a second.
const MICROS_PER_SECOND: i64 = 1_000_000;

/// Everything a sign-in at a provider needs.
pub(super) struct Setup {
    /// The provider.
    pub(super) provider: Provider,
    /// The address registered at the provider, which it sends the browser back to.
    pub(super) redirect_uri: String,
    /// The application's secret at the provider.
    pub(super) client_secret: ClientSecret,
}

impl Setup {
    /// The setup of `settings` on this server, the secret read now.
    ///
    /// # Errors
    /// [`ProviderFailure`] when the provider is a directory, this server's address or its
    /// secrets folder is not configured, or the secret can't be read.
    pub(super) async fn load(
        config: &SignInConfig,
        settings: SignInProviderSettings,
    ) -> Result<Self, ProviderFailure> {
        let ProviderKind::OpenIdConnect { client_id, subject_claim } = settings.kind else {
            return Err(ProviderFailure::NotOpenIdConnect);
        };
        let public_url = config.public_url.as_deref().ok_or(ProviderFailure::NoPublicUrl)?;
        let folder = config.secrets_dir.as_deref().ok_or(ProviderFailure::NoSecretsFolder)?;
        let secret =
            read_secret(folder, &settings.secret_name).await.map_err(ProviderFailure::Secret)?;
        let subject = match subject_claim {
            SubjectClaim::Sub => SubjectSource::Sub,
            SubjectClaim::Oid => SubjectSource::Oid,
        };
        Ok(Self {
            provider: Provider { issuer: settings.issuer, client_id, subject },
            redirect_uri: format!("{public_url}{PROVIDER_CALLBACK_PATH}"),
            client_secret: ClientSecret::new(secret.expose().to_owned()),
        })
    }
}

/// `time` in whole seconds, as id tokens count it.
pub(super) fn unix_time(time: Timestamp) -> UnixTime {
    UnixTime::from_secs(time.unix_micros().checked_div_euclid(MICROS_PER_SECOND).unwrap_or(0))
}
