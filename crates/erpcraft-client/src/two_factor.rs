// SPDX-License-Identifier: AGPL-3.0-only
//! A person's own two-factor sign-in (#23) on [`Client`]: whether it is on, setting it up with
//! an authenticator app, confirming it with the app's first code, new recovery codes, and
//! turning it off. Each call is the signed-in person's: it signs with the session's access token
//! only, never an API key (the server refuses one there), and fails with
//! [`ClientError::NotSignedIn`] without a session, sending nothing.
//!
//! - **No key, no second try.** The routes take no idempotency key, as sign-in takes none: a
//!   code from the app or a recovery code works once, so a `POST` sent again could be refused
//!   for a code the first try already used, or hand out codes a second time. So a `POST` is
//!   tried again only after a failure that certainly sent nothing (natively, no connection was
//!   made), never after a `503`, a `429` or a lost answer; the status, a read, is retried as
//!   any read. Each method says what a lost answer means for the caller.
//! - **A result not delivered.** Two kinds of failure leave a change perhaps or certainly made
//!   with its answer unseen, and what each method says of "a lost answer" holds for both: an
//!   outcome that is not known ([`ClientError::outcome_unknown`]: no answer, or a `5xx`), and a
//!   success whose body could not be used (an error whose [`ClientError::status`] is a `2xx`:
//!   [`ClientError::Decode`], [`ClientError::BodyUnread`], [`ClientError::BodyTooLarge`]). The
//!   second was certainly applied, and `outcome_unknown` is false for it, so a caller must
//!   check both. Neither is leave to send the same code again.
//! - **A wrong code is not a lost session.** `SECOND_FACTOR_INVALID` comes with a `401`, as
//!   `UNAUTHENTICATED` does, but it means the code was wrong, used or too old: it is an API
//!   error with that code, the client keeps its credentials, and a caller deciding whether to
//!   refresh or sign out goes by the code ([`ClientError::code`]), never by the status. The
//!   client itself never refreshes on a status.
//! - **No secret in an error.** The requests are taken by value and not kept; the secret, codes
//!   and passwords travel only in the bodies, whose types show nothing of them in `Debug`, and
//!   no error carries a body.

use erpcraft_api::{
    RecoveryCodes, TWO_FACTOR_CONFIRM_PATH, TWO_FACTOR_DISABLE_PATH, TWO_FACTOR_PATH,
    TWO_FACTOR_RECOVERY_CODES_PATH, TWO_FACTOR_SETUP_PATH, TwoFactorCodeRequest,
    TwoFactorConfirmRequest, TwoFactorSetup, TwoFactorSetupRequest, TwoFactorStatus,
};
use reqwest::Method;
use serde::Serialize;

use crate::client::{Client, to_json};
use crate::error::ClientError;
use crate::wire::{Call, decode, decode_empty};

impl Client {
    /// Whether the person has two-factor sign-in on, how many recovery codes are left, whether
    /// this server can set it up or check a code from an app, whether their organisation requires
    /// it, and which password a set-up needs (`setup_proof`, `None` from an older server)
    /// (`GET /api/v1/two-factor`). A read: retried as any read.
    ///
    /// # Errors
    /// [`ClientError::NotSignedIn`] without a session (no credentials, or an API key), and the
    /// errors of any call; `UNAUTHENTICATED` for an expired access token (refresh, then ask
    /// again).
    pub async fn two_factor_status(&self) -> Result<TwoFactorStatus, ClientError> {
        let call = self.call(Method::GET, TWO_FACTOR_PATH, (self.signed_session()?, None));
        Ok(decode::<TwoFactorStatus>(self.exchange(call).await?)?.data)
    }

    /// Starts setting the factor up (`POST /api/v1/two-factor/setup`): the secret to put in the
    /// authenticator app, shown once, and the set-up's id (`setup_id`, `None` from an older
    /// server) to send back with the confirm. Nothing is on until [`Client::confirm_two_factor`]; a
    /// set-up never confirmed is replaced by the next one. The request (the password the person
    /// signs in with, and for a directory their name there) is consumed, so it is not kept.
    ///
    /// A lost answer (a result not delivered, see the module's notes) leaves a set-up perhaps begun whose
    /// secret was never seen: set up again, which replaces it.
    ///
    /// # Errors
    /// As [`Client::two_factor_status`]; [`ClientError::Api`] with `VALIDATION_FAILED` when the
    /// password (or a directory's name) is missing, `UNAUTHENTICATED` for a wrong password as
    /// well as for an expired access token (a refresh that does not help means the password
    /// was wrong), `CONFLICT` when the factor is already on, `UNAVAILABLE` when this server
    /// cannot set it up, `RATE_LIMITED`.
    pub async fn set_up_two_factor(
        &self,
        request: TwoFactorSetupRequest,
    ) -> Result<TwoFactorSetup, ClientError> {
        let call = self.two_factor_post(TWO_FACTOR_SETUP_PATH, &request)?;
        Ok(decode::<TwoFactorSetup>(self.exchange(call).await?)?.data)
    }

    /// Turns the factor on with the app's first code (`POST /api/v1/two-factor/confirm`) and
    /// gives the ten recovery codes, shown this once. The request names the set-up it confirms
    /// (the `setup_id` the set-up gave, or `None` when it gave none), so a set-up replaced
    /// meanwhile by another session of the person is refused, not finished with a secret this
    /// client never showed. Confirming ends the person's other
    /// sessions on the server, but not this one: the client keeps its session, which goes on
    /// working (a [`crate::BoundClient`] of it stays current); other programs and devices
    /// signed in as the person must sign in again, with a code.
    ///
    /// A lost answer (a result not delivered, see the module's notes) is the one case to handle with care:
    /// the factor may be on, with the other sessions ended and the recovery codes never seen,
    /// and this answer was their only showing. Do not send the same code again (it works once).
    /// Read [`Client::two_factor_status`]: if the factor is on, get new recovery codes with a
    /// fresh code from the app ([`Client::replace_recovery_codes`]); if not, confirm again with
    /// a fresh code.
    ///
    /// # Errors
    /// As [`Client::two_factor_status`]; [`ClientError::Api`] with `SECOND_FACTOR_INVALID`
    /// (`401`) for a wrong, used or old code (the session is still good: ask for a new code),
    /// `UNAUTHENTICATED` for an expired access token (the code was not used: refresh and send
    /// it again while it is fresh), `CONFLICT` with no set-up to confirm (none, or one begun
    /// more than 15 minutes ago), with the factor already on, or with the set-up named replaced
    /// by a newer one (its error's details then name `setup_id`, [`erpcraft_api::SETUP_ID_FIELD`],
    /// and nothing was spent), `UNAVAILABLE` when this server cannot check the code,
    /// `RATE_LIMITED`.
    pub async fn confirm_two_factor(
        &self,
        request: TwoFactorConfirmRequest,
    ) -> Result<RecoveryCodes, ClientError> {
        let call = self.two_factor_post(TWO_FACTOR_CONFIRM_PATH, &request)?;
        Ok(decode::<RecoveryCodes>(self.exchange(call).await?)?.data)
    }

    /// Replaces the recovery codes with ten new ones (`POST /api/v1/two-factor/recovery-codes`),
    /// with a code from the app or one of the recovery codes; the old ones stop working.
    ///
    /// A lost answer (a result not delivered, see the module's notes) may have replaced the codes without
    /// showing the new ones, so the old ones may no longer work: ask again with a fresh code
    /// from the app.
    ///
    /// # Errors
    /// As [`Client::confirm_two_factor`], but `CONFLICT` when the factor is off.
    pub async fn replace_recovery_codes(
        &self,
        request: TwoFactorCodeRequest,
    ) -> Result<RecoveryCodes, ClientError> {
        let call = self.two_factor_post(TWO_FACTOR_RECOVERY_CODES_PATH, &request)?;
        Ok(decode::<RecoveryCodes>(self.exchange(call).await?)?.data)
    }

    /// Turns the factor off (`POST /api/v1/two-factor/disable`, answered `204`), with a code
    /// from the app or a recovery code; from then on the password alone signs in.
    ///
    /// A lost answer (a result not delivered, see the module's notes) may have turned it off: read
    /// [`Client::two_factor_status`] to learn.
    ///
    /// # Errors
    /// As [`Client::confirm_two_factor`], but `CONFLICT` when the factor is already off.
    pub async fn disable_two_factor(
        &self,
        request: TwoFactorCodeRequest,
    ) -> Result<(), ClientError> {
        let call = self.two_factor_post(TWO_FACTOR_DISABLE_PATH, &request)?;
        decode_empty(self.exchange(call).await?).map(|_| ())
    }

    /// A `POST` of `body` to the two-factor route `path`, signed with the session's access
    /// token.
    ///
    /// # Errors
    /// As [`Client::signed_session`]; [`ClientError::Convert`] if `body` cannot be written.
    fn two_factor_post<T: Serialize>(&self, path: &str, body: &T) -> Result<Call, ClientError> {
        let signature = self.signed_session()?;
        Ok(self.call(Method::POST, path, (signature, to_json(body)?)))
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "two_factor_tests.rs"]
mod two_factor_tests;
