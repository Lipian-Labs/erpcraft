// SPDX-License-Identifier: AGPL-3.0-only
//! A sign-in while its user is at the provider: begun, and taken once when the browser comes
//! back.
//!
//! The `state` sent to the provider is `<tenant id>.<token>`. The provider's answer names no
//! tenant, so the state does, and the row is looked up in that tenant by the token's hash. The
//! statement that reads the row deletes it, on its own, so a state works once whatever becomes of
//! the rest of the sign-in: it commits in a transaction of its own before anything else is
//! looked at.

use zeroize::Zeroizing;

use super::types::{BeginProviderSignIn, PendingProviderSignIn, StartedProviderSignIn};
use crate::clock::Timestamp;
use crate::error::{AuthError, TokenRefusal};
use crate::ids::TenantId;
use crate::service::{AuthService, later};
use crate::token::{IssuedToken, PROVIDER_STATE_LIFETIME, TokenHash, TokenKind};

/// Between the tenant's id and the token in a `state`.
const SEPARATOR: char = '.';

/// Removes tenant `$1`'s sign-ins that nobody finished and that expired by `$2`: nothing else does.
const DELETE_EXPIRED: &str = "DELETE FROM provider_sign_ins \
      WHERE tenant_id = $1 \
        AND expires_at <= 'epoch'::timestamptz + $2::bigint * interval '1 microsecond'";

const INSERT: &str = "INSERT INTO provider_sign_ins \
       (tenant_id, state_hash, issuer, nonce, code_verifier, client_challenge, client_state, \
        return_port, created_at, expires_at) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, \
             'epoch'::timestamptz + $9::bigint * interval '1 microsecond', \
             'epoch'::timestamptz + $10::bigint * interval '1 microsecond')";

const TAKE: &str = "DELETE FROM provider_sign_ins WHERE tenant_id = $1 AND state_hash = $2 \
     RETURNING issuer::text, nonce::text, code_verifier::text, client_challenge::text, \
               client_state::text, return_port, (extract(epoch FROM expires_at) * 1000000)::bigint";

/// A row of [`TAKE`].
type TakenRow = (String, String, String, String, String, i32, i64);

impl AuthService {
    /// Begins a sign-in to `tenant` through its provider: stores the client's side of it, and
    /// gives what goes to the provider. It is given up after 10 minutes.
    ///
    /// # Errors
    /// [`AuthError::InvalidProviderSignIn`] for a challenge, state or port out of shape,
    /// [`AuthError::Database`], [`AuthError::Random`] or [`AuthError::TimeOutOfRange`].
    pub async fn begin_provider_sign_in(
        &self,
        tenant: TenantId,
        begin: BeginProviderSignIn<'_>,
    ) -> Result<StartedProviderSignIn, AuthError> {
        let is_in_shape = erpcraft_api::is_code_challenge(begin.client_challenge)
            && erpcraft_api::is_client_state(begin.client_state)
            && begin.return_port != 0;
        if !is_in_shape {
            return Err(AuthError::InvalidProviderSignIn);
        }
        let now = self.now();
        let expires_at = later(now, PROVIDER_STATE_LIFETIME)?;
        let (token, hash) = IssuedToken::generate(TokenKind::ProviderState)?;
        let (nonce, code_verifier) = (random_text()?, random_text()?);
        // One transaction: should the insert fail, the expired rows stay for the next sign-in.
        let mut tx = self.begin(tenant).await?;
        sqlx::query(DELETE_EXPIRED)
            .bind(tenant.0)
            .bind(now.unix_micros())
            .execute(&mut *tx)
            .await?;
        sqlx::query(INSERT)
            .bind(tenant.0)
            .bind(hash.to_bytes())
            .bind(begin.issuer)
            .bind(&nonce)
            .bind(&code_verifier)
            .bind(begin.client_challenge)
            .bind(begin.client_state)
            .bind(i32::from(begin.return_port))
            .bind(now.unix_micros())
            .bind(expires_at.unix_micros())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let state = format!("{}{SEPARATOR}{}", tenant.0, token.expose());
        Ok(StartedProviderSignIn { state, nonce, code_verifier, expires_at })
    }

    /// Takes the sign-in `state` names, once: its row is gone afterwards, even if what follows
    /// fails.
    ///
    /// # Errors
    /// [`AuthError::TokenRefused`] (`Unknown` for a state that was never given out or was taken
    /// already, `Expired`), or [`AuthError::Database`].
    pub async fn take_provider_sign_in(
        &self,
        state: &str,
    ) -> Result<PendingProviderSignIn, AuthError> {
        let unknown = || AuthError::TokenRefused(TokenRefusal::Unknown);
        let (tenant, hash) = read_state(state).ok_or_else(unknown)?;
        let mut tx = self.begin(tenant).await?;
        let row: Option<TakenRow> = sqlx::query_as(TAKE)
            .bind(tenant.0)
            .bind(hash.to_bytes())
            .fetch_optional(&mut *tx)
            .await?;
        // Committed now, whatever follows: a state works once.
        tx.commit().await?;
        let (issuer, nonce, code_verifier, client_challenge, client_state, port, expires_at) =
            row.ok_or_else(unknown)?;
        if self.now() >= Timestamp::from_unix_micros(expires_at) {
            return Err(AuthError::TokenRefused(TokenRefusal::Expired));
        }
        Ok(PendingProviderSignIn {
            tenant,
            issuer,
            nonce,
            code_verifier,
            client_challenge,
            client_state,
            // The table holds only ports.
            return_port: u16::try_from(port).map_err(|_| unknown())?,
        })
    }
}

/// The tenant and the token's hash in `state`, if it has a state's shape.
fn read_state(state: &str) -> Option<(TenantId, TokenHash)> {
    let (tenant, token) = state.split_once(SEPARATOR)?;
    let id: i64 = tenant.parse().ok()?;
    // Only as this module writes it: no sign, no leading zero.
    if id.to_string() != tenant {
        return None;
    }
    Some((TenantId(id), TokenHash::of_presented(TokenKind::ProviderState, token)?))
}

/// 32 random bytes as 43 characters of base64url.
fn random_text() -> Result<String, AuthError> {
    let mut bytes = Zeroizing::new([0_u8; erpcraft_api::CLIENT_SECRET_BYTES]);
    getrandom::fill(bytes.as_mut_slice()).map_err(AuthError::Random)?;
    Ok(erpcraft_api::client_secret(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_names_its_tenant_and_its_token() {
        let (token, hash) = IssuedToken::generate(TokenKind::ProviderState).unwrap();
        let state = format!("42.{}", token.expose());
        assert_eq!(read_state(&state), Some((TenantId(42), hash)));
    }

    #[test]
    fn a_state_out_of_shape_is_none() {
        let (token, _) = IssuedToken::generate(TokenKind::ProviderState).unwrap();
        let (other, _) = IssuedToken::generate(TokenKind::ProviderCode).unwrap();
        let text = token.expose();
        for refused in [
            String::new(),
            text.to_owned(),
            format!(".{text}"),
            format!("+1.{text}"),
            format!("01.{text}"),
            format!("a.{text}"),
            format!("1.{text}0"),
            format!("1.{}", other.expose()),
        ] {
            assert_eq!(read_state(&refused), None, "{refused:?}");
        }
    }

    #[test]
    fn random_texts_have_the_shape_of_a_verifier_and_differ() {
        let (first, second) = (random_text().unwrap(), random_text().unwrap());
        assert!(erpcraft_api::is_code_verifier(&first));
        assert_ne!(first, second);
    }
}
