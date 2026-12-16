// SPDX-License-Identifier: AGPL-3.0-only
//! Setting a tenant's directory, as the tables' owner. Reading, removing and the password rule are
//! the provider's (`provider/settings.rs`), the same for both kinds. As there, the caller's
//! transaction must have set the tenant (`crate::set_tenant`, #21).

use sqlx::{PgConnection, Postgres, Transaction};

use super::new_directory::NewSignInDirectory;
use crate::error::AuthError;
use crate::ids::TenantId;
use crate::provider::{
    ProviderFieldError, ProviderSet, directory_issuer, read_settings_for_update,
};
use crate::service::AuthService;

impl AuthService {
    /// Sets `tenant`'s provider to the directory `new`, as the tables' owner, inside the caller's
    /// transaction. The password rule stays as it is (everybody may, for a tenant that had no
    /// provider). Its issuer is `ldap:` and the base DN in lower case: with another one (another
    /// base, or an OpenID Connect provider before) or another kind of directory the links, windows and provider sessions of the
    /// old one go; other servers, another service account, secret, CA or label keep them.
    ///
    /// # Errors
    /// [`AuthError::InvalidProvider`] naming the setting refused, or [`AuthError::Database`]. The
    /// caller's transaction must then roll back.
    pub async fn set_sign_in_directory_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (tenant, new): (TenantId, &NewSignInDirectory<'_>),
    ) -> Result<ProviderSet, AuthError> {
        let conn: &mut PgConnection = tx;
        let old = read_settings_for_update(&mut *conn, tenant).await?;
        // Postgres refuses a NUL in a text, so a base DN with a control character is refused
        // before the issuer is made from it.
        if new.base_dn.chars().any(char::is_control) {
            return Err(AuthError::InvalidProvider(ProviderFieldError::BaseDn));
        }
        let issuer = directory_issuer(&mut *conn, new.base_dn).await?;
        let settings = new.check(old.as_ref(), issuer).map_err(AuthError::InvalidProvider)?;
        self.store_settings(conn, (tenant, old), settings).await
    }
}
