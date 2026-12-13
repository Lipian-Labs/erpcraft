// SPDX-License-Identifier: AGPL-3.0-only
//! The desktop's [`Backend`]: each request the screens ask for is one call of
//! `erpcraft-client`, run on the program's tokio runtime (reqwest's futures need it), and its
//! outcome handed back to GPUI's executor through a one-shot channel. The session lives in the
//! client, in memory: nothing is written to disk.
//!
//! Every request but sign-in and sign-out is bound to the session it was asked for under:
//! [`Backend::run`] takes `Client::bound` before the request's task starts, and the call, its
//! refresh and its second send all go through that [`BoundClient`]. The client checks the
//! binding and reads the credentials to sign with under one lock, so a request asked for as one
//! user is never signed, refreshed or sent again as the next: once a sign-in or sign-out has
//! replaced the session it fails with `SessionChanged`, sending nothing, and ends in
//! [`Failure::SignedOut`]. The model has left the screen that asked for it by then (a sign-out
//! goes to the sign-in form at once, and the form stays busy until the sign-out is answered),
//! so the answer is a late one, which the model drops; it cannot sign the next session out.
//!
//! A request refused because the access token expired is tried once more after a refresh of
//! its bound session; the server checks the token before anything else, so the refused try did
//! nothing. Each write is sent with an idempotency key kept under its first attempt
//! ([`keys`]); a retry (`retry_of`) is sent with the same key while the key is young enough
//! for the server to still hold its answer, and is answered [`Failure::CannotRetry`], unsent,
//! otherwise.

mod failures;
mod keys;
mod requests;

#[cfg(test)]
mod loopback_tests;

use std::error::Error;
use std::io::Write as _;
use std::sync::Arc;

use erpcraft_api::ErrorCode;
use erpcraft_client::{BoundClient, Client};
use erpcraft_ui::{Backend, Outcome, PendingOutcome};
use erpcraft_ui_model::{Credentials, Effect, Failure, Request};
use futures_channel::oneshot;
use tokio::runtime::Handle;

use self::failures::{Kind, call_failure, refresh_failure};
use self::keys::{PrepareError, WriteAttempt, WriteKey, WriteKeys};
use self::requests::{call, sign_in, sign_out};

/// Makes the screens' requests with `erpcraft-client` on a tokio runtime.
pub(crate) struct ClientBackend {
    client: Client,
    runtime: Handle,
    /// The idempotency keys of the writes on their way, shared with their tasks.
    keys: Arc<WriteKeys>,
}

impl ClientBackend {
    /// A backend calling the server through `client`, on `runtime`.
    pub(crate) fn new(client: Client, runtime: Handle) -> Self {
        Self { client, runtime, keys: Arc::default() }
    }

    /// What `effect` is to do: bound to the session the client holds now, and a write with its
    /// key.
    ///
    /// # Errors
    /// The failure to give at once, with nothing sent: [`Failure::SignedOut`] when no session is
    /// held; for a write, [`Failure::CannotRetry`] for a retry whose key is gone or too old and
    /// [`Failure::Unreachable`] when no key could be made (the cause is written to standard
    /// error).
    fn start(&self, effect: Effect) -> Result<Attempt, Failure> {
        let Effect { id, request, retry_of } = effect;
        let client = match request {
            Request::SignIn(credentials) => {
                return Ok(Attempt::SignIn { client: self.client.clone(), credentials });
            }
            Request::SignOut => return Ok(Attempt::SignOut { client: self.client.clone() }),
            _ => self.client.bound().map_err(|error| call_failure(&error, Kind::Read))?,
        };
        if Kind::of(&request) == Kind::Read {
            return Ok(Attempt::Bound { client, request, write: None });
        }
        let WriteKey { attempt, key } = self.keys.key_for(id, retry_of).map_err(|error| {
            report(&error);
            error.failure()
        })?;
        let client = client.with_idempotency_key(key);
        Ok(Attempt::Bound { client, request, write: Some(attempt) })
    }
}

impl Backend for ClientBackend {
    fn run(&self, effect: Effect) -> PendingOutcome {
        // A write's answer lost with its task (the runtime shut down under it) may have been
        // applied; anything else certainly changed nothing.
        let lost = match Kind::of(&effect.request) {
            Kind::Write => Failure::OutcomeUnknown,
            Kind::Read => Failure::Unreachable,
        };
        let attempt = match self.start(effect) {
            Ok(attempt) => attempt,
            Err(failure) => return Box::pin(std::future::ready(Err(failure))),
        };
        let keys = Arc::clone(&self.keys);
        let (sender, receiver) = oneshot::channel();
        let _detached = self.runtime.spawn(async move {
            let outcome = attempt.perform().await;
            if let Some(write) = attempt.write() {
                keys.settle(write, &outcome);
            }
            // The window may have closed meanwhile, and nobody waits for the outcome.
            let _unwanted = sender.send(outcome);
        });
        // The task ends only by sending, unless the runtime shut down under it.
        Box::pin(async move { receiver.await.unwrap_or(Err(lost)) })
    }
}

/// One request on its way.
enum Attempt {
    /// A sign-in, through the plain client.
    SignIn { client: Client, credentials: Credentials },
    /// A sign-out, through the plain client.
    SignOut { client: Client },
    /// Any other request, through a client bound to its session (and for a write, given its
    /// key); `write` says which attempt of which write it is.
    Bound { client: BoundClient, request: Request, write: Option<WriteAttempt> },
}

impl Attempt {
    /// Makes the request.
    async fn perform(&self) -> Outcome {
        match self {
            Self::SignIn { client, credentials } => sign_in(client, credentials).await,
            Self::SignOut { client } => Ok(sign_out(client).await),
            Self::Bound { client, request, .. } => renewing(client, request).await,
        }
    }

    /// Which attempt of which write this is, if it is one.
    fn write(&self) -> Option<WriteAttempt> {
        match self {
            Self::Bound { write, .. } => *write,
            Self::SignIn { .. } | Self::SignOut { .. } => None,
        }
    }
}

/// Makes `request` through `client`; on an expired access token, refreshes the bound session
/// and sends it once more (a write with the same key).
async fn renewing(client: &BoundClient, request: &Request) -> Outcome {
    let kind = Kind::of(request);
    match call(client, request).await {
        Err(error) if error.code() == Some(ErrorCode::Unauthenticated) => {
            if let Err(refused) = client.refresh().await {
                return Err(refresh_failure(&refused));
            }
            call(client, request).await.map_err(|error| call_failure(&error, kind))
        }
        outcome => outcome.map_err(|error| call_failure(&error, kind)),
    }
}

/// Writes why a write could not be prepared to standard error, with its causes, when it is a
/// fault of this machine (no random bytes for a key): the screens only say the request was not
/// sent. A retry that cannot be made is the model's to explain, so it is not written. The key
/// is never part of the message. The program has no log of its own yet; standard error is where
/// `main` reports too.
fn report(error: &PrepareError) {
    if !matches!(error, PrepareError::NoKey(_)) {
        return;
    }
    let mut causes = vec![error.to_string()];
    let mut cause = error.source();
    while let Some(inner) = cause {
        causes.push(inner.to_string());
        cause = inner.source();
    }
    let message = causes.join(": ");
    // If standard error cannot be written either, the screens still say it was not sent.
    let _unwritten =
        writeln!(std::io::stderr().lock(), "erpcraft-desktop: a write was not sent: {message}");
}
