// SPDX-License-Identifier: AGPL-3.0-only
//! Each request the screens ask for as one call of `erpcraft-client`, and its answer as the
//! model's [`Answer`]. Sign-in (with a password or the directory) and sign-out go through the
//! plain client; every other request
//! through a [`BoundClient`], bound to the session it was asked for under.

use erpcraft_api::{DirectorySignInRequest, ListQuery, Record, SignInRequest};
use erpcraft_client::{BoundClient, Client, ClientError, RecordRef, Versioned, Written};
use erpcraft_ui::Outcome;
use erpcraft_ui_model::{Answer, Credentials, RecordTarget, Request};

use super::failures::sign_in_failure;
use super::two_factor;

/// Signs in with `credentials`.
pub(super) async fn sign_in(client: &Client, credentials: &Credentials) -> Outcome {
    let body = SignInRequest {
        tenant: credentials.tenant.clone(),
        email: credentials.email.clone(),
        password: credentials.password.clone(),
        code: credentials.code.clone(),
    };
    match client.sign_in(body).await {
        Ok(_session) => Ok(Answer::SignedIn),
        Err(error) => Err(sign_in_failure(&error)),
    }
}

/// Signs in with the tenant's directory: `credentials.email` holds what was typed in the form's
/// second field, a directory user name or an email. The request owns its copy of the password,
/// which `erpcraft-client` consumes.
pub(super) async fn directory_sign_in(client: &Client, credentials: &Credentials) -> Outcome {
    let body = DirectorySignInRequest {
        tenant: credentials.tenant.clone(),
        user_name: credentials.email.clone(),
        password: credentials.password.clone(),
        code: credentials.code.clone(),
    };
    match client.directory_sign_in(body).await {
        Ok(_session) => Ok(Answer::SignedIn),
        Err(error) => Err(sign_in_failure(&error)),
    }
}

/// Asks which ways `tenant` signs in. A failure changes nothing on the form, which drops it.
pub(super) async fn sign_in_methods(client: &Client, tenant: &str) -> Outcome {
    match client.sign_in_methods(tenant).await {
        Ok(methods) => Ok(Answer::SignInMethods(methods)),
        Err(error) => Err(sign_in_failure(&error)),
    }
}

/// Signs out. The client forgets the session here whatever the server says, so this always
/// ends in [`Answer::SessionEnded`]; `revoked` is whether the server confirmed it ended the
/// session. When it did not ([`ClientError::SignOutIncomplete`]: not sent, not answered, a
/// failure; or a refusal), the session stays valid there until its tokens expire, and asking
/// again with `Client::revoke` is not done yet (README, "Not yet").
pub(super) async fn sign_out(client: &Client) -> Answer {
    let revoked = client.sign_out().await.is_ok();
    Answer::SessionEnded { revoked }
}

/// The bound client's call for `request`, a write with the key `client` was given; the
/// two-factor screen's requests through [`two_factor`], with no key.
pub(super) async fn call(client: &BoundClient, request: &Request) -> Result<Answer, ClientError> {
    match request {
        // Never handed to a bound client (`ClientBackend::run` sends them through the plain
        // one, or answers a cancel itself); were one to come, nothing is sent.
        Request::SignIn(_)
        | Request::DirectorySignIn(_)
        | Request::SignOut
        | Request::SignInMethods { .. }
        | Request::ProviderSignIn { .. }
        | Request::CancelProviderSignIn { .. } => Err(ClientError::SessionChanged),
        Request::RecordTypes => client.record_types().await.map(Answer::RecordTypes),
        Request::Describe { record_type } => {
            let description = client.record_type(record_type).await?;
            Ok(Answer::Described(Box::new(description)))
        }
        Request::List { path, cursor } => {
            let query = ListQuery { cursor: cursor.clone(), ..ListQuery::default() };
            let page = client.list(path, &query).await?;
            Ok(Answer::Page { records: page.records, cursor: page.cursor })
        }
        Request::Read { path, record } => {
            client.read_versioned(path, record_ref(record)).await.map(versioned)
        }
        Request::ReadSingle { path } => client.read_single_versioned(path).await.map(versioned),
        Request::Create { path, body } => client.create(path, body).await.map(written),
        Request::Update { path, record, changes, expect } => {
            let target = record_ref(record).expecting(expect.as_ref());
            client.update(path, target, changes).await.map(written)
        }
        Request::Delete { path, record, expect } => {
            let target = record_ref(record).expecting(expect.as_ref());
            client.delete(path, target).await.map(|_deleted| Answer::Done)
        }
        Request::ReplaceSingle { path, body, expect } => {
            client.replace_single_expecting(path, expect.as_ref(), body).await.map(written)
        }
        Request::TwoFactorStatus => two_factor::status(client).await,
        Request::SetUpTwoFactor(proof) => two_factor::set_up(client, proof).await,
        Request::ConfirmTwoFactor(confirm) => two_factor::confirm(client, confirm).await,
        Request::NewRecoveryCodes(code) => two_factor::new_recovery_codes(client, code).await,
        Request::TurnOffTwoFactor(code) => two_factor::turn_off(client, code).await,
    }
}

/// The client's name for `target`.
fn record_ref(target: &RecordTarget) -> RecordRef<'_> {
    match target {
        RecordTarget::Id(id) => RecordRef::Id(*id),
        RecordTarget::Name(name) => RecordRef::Name(name),
    }
}

/// A record read, with its version.
fn versioned(read: Versioned<Record>) -> Answer {
    Answer::Record { record: read.data, version: read.version }
}

/// A record written, with its version after the write.
fn written(write: Written<Record>) -> Answer {
    Answer::Record { record: write.data, version: write.version }
}
