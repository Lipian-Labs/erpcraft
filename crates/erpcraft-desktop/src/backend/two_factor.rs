// SPDX-License-Identifier: AGPL-3.0-only
//! The two-factor screen's requests (#23), each one call of the session's [`BoundClient`]:
//! whether the factor is on, setting it up, confirming it with the app's first code, new
//! recovery codes, and turning it off. They are sent as every signed-in request is ([`super`]:
//! once, then after an expired token one refresh and one more send), with no idempotency key and
//! never as a retry: a code works once, so a send whose outcome is not known is never repeated.
//!
//! The client takes each body by value and keeps nothing of it, so each send builds its body
//! again from the request the backend holds; no other copy of a password or a code is made, and
//! none is written anywhere.

use erpcraft_api::{
    RecoveryCodes, TwoFactorCodeRequest, TwoFactorConfirmRequest, TwoFactorSetup,
    TwoFactorSetupRequest,
};
use erpcraft_client::{BoundClient, ClientError};
use erpcraft_ui_model::{
    Answer, OneTimeCode, RecoveryCodeList, Request, SetUpProof, TwoFactorConfirm, TwoFactorSecret,
};

/// Whether `request` is one of the two-factor screen's.
pub(super) fn is_two_factor(request: &Request) -> bool {
    matches!(
        request,
        Request::TwoFactorStatus
            | Request::SetUpTwoFactor(_)
            | Request::ConfirmTwoFactor(_)
            | Request::NewRecoveryCodes(_)
            | Request::TurnOffTwoFactor(_)
    )
}

/// Whether the person has the factor on, and how many recovery codes are left.
pub(super) async fn status(client: &BoundClient) -> Result<Answer, ClientError> {
    client.two_factor_status().await.map(Answer::TwoFactorStatus)
}

/// Starts setting the factor up with `proof`: the secret for the authenticator app.
pub(super) async fn set_up(
    client: &BoundClient,
    proof: &SetUpProof,
) -> Result<Answer, ClientError> {
    let body = TwoFactorSetupRequest {
        user_name: proof.user_name.clone(),
        current_password: proof.current_password.clone(),
    };
    client.set_up_two_factor(body).await.map(secret)
}

/// Turns the factor on with the app's first code, naming the set-up it confirms (none when the
/// server gave none): the recovery codes, shown once.
pub(super) async fn confirm(
    client: &BoundClient,
    confirm: &TwoFactorConfirm,
) -> Result<Answer, ClientError> {
    let body = TwoFactorConfirmRequest {
        code: confirm.code.0.clone(),
        setup_id: confirm.setup_id.clone(),
    };
    client.confirm_two_factor(body).await.map(recovery_codes)
}

/// Replaces the recovery codes, with a code from the app or a recovery code.
pub(super) async fn new_recovery_codes(
    client: &BoundClient,
    code: &OneTimeCode,
) -> Result<Answer, ClientError> {
    client.replace_recovery_codes(code_body(code)).await.map(recovery_codes)
}

/// Turns the factor off, with a code from the app or a recovery code.
pub(super) async fn turn_off(
    client: &BoundClient,
    code: &OneTimeCode,
) -> Result<Answer, ClientError> {
    client.disable_two_factor(code_body(code)).await.map(|()| Answer::Done)
}

/// The body that carries `code`, built anew for each send.
fn code_body(code: &OneTimeCode) -> TwoFactorCodeRequest {
    TwoFactorCodeRequest { code: code.0.clone() }
}

/// The set-up's answer as the model's, its id kept for the confirm.
fn secret(setup: TwoFactorSetup) -> Answer {
    let TwoFactorSetup { secret, otpauth_uri, setup_id } = setup;
    Answer::TwoFactorSecret(TwoFactorSecret { secret, otpauth_uri, setup_id })
}

/// New recovery codes as the model's.
fn recovery_codes(codes: RecoveryCodes) -> Answer {
    Answer::RecoveryCodes(RecoveryCodeList(codes.recovery_codes))
}
