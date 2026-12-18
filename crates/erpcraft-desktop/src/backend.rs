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
//! The binding acts only once the session is replaced, and a sign-out replaces it inside its
//! own task. So [`Backend::run`] also counts the sign-ins and sign-outs submitted to it (the
//! session count, moved on synchronously when one is submitted) and gives each request the
//! count at its submission: before each send the backend makes, a request whose count has
//! moved sends nothing and ends in [`Failure::SignedOut`]. So a write still waiting when a
//! sign-out is submitted is not sent, whichever task runs first. The check is made when a send
//! is about to start, not held through it: a send that has passed the check when the sign-out
//! is submitted (from another thread, in that moment) goes out under the session it was asked
//! for under, like one already on the wire, which nothing can recall.
//!
//! A request refused because the access token expired is tried once more after a refresh of
//! its bound session; the server checks the token before anything else, so the refused try did
//! nothing. A write whose error already says its outcome is not known (an earlier try may have
//! applied it, the last one refused for the token) is answered [`Failure::OutcomeUnknown`] at
//! once, without a refresh: only a retry can tell. Each write is sent with an idempotency key
//! kept under its first attempt ([`keys`]); a retry (`retry_of`) is sent with the same key.
//! The key's age is checked when the write is prepared and again right before each send the
//! backend makes (the first, and the one after a refresh); a key past the replay window is not
//! sent: a retry is answered [`Failure::CannotRetry`], a first attempt (nothing applied yet)
//! [`Failure::Unreachable`]. The client's own transport retries within one send are not checked
//! here; the window leaves room for them.
//!
//! Two requests need no session: the tenant's sign-in methods (`Request::SignInMethods`), asked
//! through the plain client without moving the session count, and a sign-in through the
//! provider (`Request::ProviderSignIn`, [`provider`]), which counts as a sign-in. Its cancel
//! (`Request::CancelProviderSignIn`) turns its switch on at once and is answered at once. A
//! password sign-in, a sign-out and a provider's code exchange hold the sign-in turn while they
//! change the client's session, so a sign-in given up while its exchange was on the wire ends
//! its own session and never a newer one.
//!
//! The two-factor screen's requests ([`two_factor`]) are bound like any other and carry no
//! idempotency key: a code works once, so none is ever a retry (one marked as a retry is answered
//! [`Failure::CannotRetry`], sending nothing). Their four changes are not writes but
//! [`Kind::Change`]: one that may have been applied without its result arriving (no answer, a
//! server error, a success whose body could not be read) is [`Failure::OutcomeUnknown`], and one
//! whose outcome is already not known is not sent again after a refresh. A set-up refused
//! `UNAUTHENTICATED` again after a successful refresh was refused for its password, not its
//! session ([`failures::resent_failure`]).

mod browser;
mod callback;
mod failures;
mod keys;
mod provider;
mod race;
mod requests;
mod two_factor;

#[cfg(test)]
mod loopback_server;
#[cfg(test)]
mod loopback_tests;
#[cfg(test)]
mod provider_tests;
#[cfg(test)]
mod two_factor_tests;

use std::error::Error;
use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use erpcraft_client::{BoundClient, Client};
use erpcraft_ui::{Backend, Outcome, PendingOutcome};
use erpcraft_ui_model::{Answer, Credentials, Effect, Failure, Request, RequestId};
use futures_channel::oneshot;
use tokio::runtime::Handle;

use self::failures::{Kind, call_failure, needs_refresh, refresh_failure, resent_failure};
use self::keys::{PrepareError, WriteAttempt, WriteKey, WriteKeys};
use self::provider::{ProviderFlows, ProviderJob, ProviderSettings};
use self::requests::{call, directory_sign_in, sign_in, sign_in_methods, sign_out};
use self::two_factor::is_two_factor;

/// The backend's sign-in turn: held by whatever changes the client's session. It holds the number
/// of the sign-in through the provider that made the session the client has, if one did.
type SignInTurn = Arc<tokio::sync::Mutex<Option<RequestId>>>;

/// Makes the screens' requests with `erpcraft-client` on a tokio runtime.
pub(crate) struct ClientBackend {
    client: Client,
    runtime: Handle,
    /// The idempotency keys of the writes on their way, shared with their tasks.
    keys: Arc<WriteKeys>,
    /// The session count: moved on (wrapping) when a sign-in or sign-out is submitted.
    sessions: Arc<AtomicU64>,
    /// The sign-ins through the provider on their way, each with its cancel switch.
    flows: Arc<ProviderFlows>,
    /// How a sign-in through the provider runs.
    settings: Arc<ProviderSettings>,
    /// Held by a sign-in, a sign-out or a code exchange while it changes the session.
    sign_ins: SignInTurn,
}

impl ClientBackend {
    /// A backend calling the server through `client`, on `runtime`.
    pub(crate) fn new(client: Client, runtime: Handle) -> Self {
        Self {
            client,
            runtime,
            keys: Arc::default(),
            sessions: Arc::default(),
            flows: Arc::default(),
            settings: Arc::default(),
            sign_ins: Arc::default(),
        }
    }

    /// As [`ClientBackend::new`], keeping the write keys in `keys` (on a clock a test moves).
    #[cfg(test)]
    fn with_keys(client: Client, runtime: Handle, keys: WriteKeys) -> Self {
        Self { keys: Arc::new(keys), ..Self::new(client, runtime) }
    }

    /// As [`ClientBackend::new`], running sign-ins through the provider as `settings` says (a
    /// browser that opens nothing, short limits).
    #[cfg(test)]
    fn with_provider_settings(client: Client, runtime: Handle, settings: ProviderSettings) -> Self {
        Self { settings: Arc::new(settings), ..Self::new(client, runtime) }
    }

    /// The attempt for a request that needs no session: sign-in, sign-out, the methods, a
    /// sign-in through the provider or with the directory. Any other request is given back.
    fn unbound(&self, id: RequestId, request: Request) -> Result<Attempt, Box<Request>> {
        let client = self.client.clone();
        let turn = Arc::clone(&self.sign_ins);
        match request {
            Request::SignIn(credentials) => Ok(Attempt::SignIn { client, credentials, turn }),
            Request::DirectorySignIn(credentials) => {
                Ok(Attempt::DirectorySignIn { client, credentials, turn })
            }
            Request::SignOut => Ok(Attempt::SignOut { client, turn }),
            Request::SignInMethods { tenant } => Ok(Attempt::Methods { client, tenant }),
            Request::ProviderSignIn { tenant } => {
                let job = ProviderJob {
                    id,
                    client,
                    tenant,
                    settings: Arc::clone(&self.settings),
                    cancel: self.flows.start(id),
                    sign_ins: turn,
                };
                Ok(Attempt::Provider { id, job, flows: Arc::clone(&self.flows) })
            }
            other => Err(Box::new(other)),
        }
    }

    /// What `effect` is to do: bound to the session the client holds now, and a write with its
    /// key.
    ///
    /// # Errors
    /// The failure to give at once, with nothing sent: [`Failure::CannotRetry`] for a two-factor
    /// request marked as a retry; [`Failure::SignedOut`] when no session is held; for a write,
    /// [`Failure::CannotRetry`] for a retry whose key is gone or too old and
    /// [`Failure::Unreachable`] when no key could be made (the cause is written to standard
    /// error).
    fn start(&self, effect: Effect) -> Result<Attempt, Failure> {
        let Effect { id, request, retry_of } = effect;
        let request = match self.unbound(id, request) {
            Ok(attempt) => return Ok(attempt),
            Err(request) => *request,
        };
        if retry_of.is_some() && is_two_factor(&request) {
            return Err(Failure::CannotRetry);
        }
        let client = self.client.bound().map_err(|error| call_failure(&error, Kind::Read))?;
        let mut guard = Guard {
            sessions: Arc::clone(&self.sessions),
            submitted: self.sessions.load(Ordering::SeqCst),
            keys: Arc::clone(&self.keys),
            write: None,
        };
        if Kind::of(&request) != Kind::Write {
            return Ok(Attempt::Bound { client, request, guard });
        }
        let WriteKey { attempt, key } = self.keys.key_for(id, retry_of).map_err(|error| {
            report(&error);
            error.failure()
        })?;
        guard.write = Some(attempt);
        let client = client.with_idempotency_key(key);
        Ok(Attempt::Bound { client, request, guard })
    }
}

impl Backend for ClientBackend {
    fn run(&self, effect: Effect) -> PendingOutcome {
        // A write's or a change's answer lost with its task (the runtime shut down under it)
        // may have been applied; anything else certainly changed nothing.
        let lost = match Kind::of(&effect.request) {
            Kind::Write | Kind::Change => Failure::OutcomeUnknown,
            Kind::Read => Failure::Unreachable,
        };
        if let Request::CancelProviderSignIn { sign_in } = effect.request {
            // Now: a sign-in still on its way stops at its next look.
            self.flows.cancel(sign_in);
            let (client, turn) = (self.client.clone(), Arc::clone(&self.sign_ins));
            let cleaned = self.runtime.spawn(end_session_of(sign_in, client, turn));
            return Box::pin(async move {
                // It ends early only with the runtime, and the session's keys with it.
                let _ended = cleaned.await;
                Ok(Answer::Done)
            });
        }
        let starts_session = matches!(
            effect.request,
            Request::SignIn(_)
                | Request::DirectorySignIn(_)
                | Request::SignOut
                | Request::ProviderSignIn { .. }
        );
        if starts_session {
            // Now, before any task runs: every request submitted before this one sends nothing
            // more, every one submitted after it is counted from here.
            self.sessions.fetch_add(1, Ordering::SeqCst);
        }
        let attempt = match self.start(effect) {
            Ok(attempt) => attempt,
            Err(failure) => return Box::pin(std::future::ready(Err(failure))),
        };
        let (sender, receiver) = oneshot::channel();
        let _detached = self.runtime.spawn(async move {
            let outcome = attempt.perform().await;
            match &attempt {
                Attempt::Bound { guard: Guard { keys, write: Some(write), .. }, .. } => {
                    keys.settle(*write, &outcome);
                }
                Attempt::Provider { id, flows, .. } => flows.end(*id),
                _ => {}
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
    /// A sign-in, through the plain client, holding the sign-in turn.
    SignIn { client: Client, credentials: Credentials, turn: SignInTurn },
    /// A sign-in with the directory, through the plain client, holding the sign-in turn.
    DirectorySignIn { client: Client, credentials: Credentials, turn: SignInTurn },
    /// A sign-out, through the plain client, holding the sign-in turn.
    SignOut { client: Client, turn: SignInTurn },
    /// The tenant's sign-in methods, through the plain client.
    Methods { client: Client, tenant: String },
    /// A sign-in through the provider, `id`, whose switch `flows` keeps until it ends.
    Provider { id: RequestId, job: ProviderJob, flows: Arc<ProviderFlows> },
    /// Any other request, through a client bound to its session (and for a write, given its
    /// key), checked by `guard` before each send.
    Bound { client: BoundClient, request: Request, guard: Guard },
}

impl Attempt {
    /// Makes the request.
    async fn perform(&self) -> Outcome {
        match self {
            Self::SignIn { client, credentials, turn } => {
                let mut made_by = turn.lock().await;
                let outcome = sign_in(client, credentials).await;
                if outcome.is_ok() {
                    *made_by = None;
                }
                outcome
            }
            Self::DirectorySignIn { client, credentials, turn } => {
                let mut made_by = turn.lock().await;
                let outcome = directory_sign_in(client, credentials).await;
                if outcome.is_ok() {
                    *made_by = None;
                }
                outcome
            }
            Self::SignOut { client, turn } => {
                let mut made_by = turn.lock().await;
                *made_by = None;
                Ok(sign_out(client).await)
            }
            Self::Methods { client, tenant } => sign_in_methods(client, tenant).await,
            Self::Provider { job, .. } => job.run().await,
            Self::Bound { client, request, guard } => renewing(client, request, guard).await,
        }
    }
}

/// Ends the session sign-in `id` through the provider made, if the client still has that one: the
/// sign-in was given up after its last look at the switch, while its answer was on its way to the
/// screen. Waits for the turn, so a newer session is never touched.
async fn end_session_of(id: RequestId, client: Client, turn: SignInTurn) {
    let mut made_by = turn.lock().await;
    if *made_by == Some(id) {
        *made_by = None;
        // The client forgets the session whatever the server answers.
        let _confirmed = sign_out(&client).await;
    }
}

/// What a request checks right before each send the backend makes for it.
struct Guard {
    /// The backend's session count.
    sessions: Arc<AtomicU64>,
    /// The session count when the request was submitted.
    submitted: u64,
    /// The backend's write keys.
    keys: Arc<WriteKeys>,
    /// For a write: which attempt of which write it is.
    write: Option<WriteAttempt>,
}

impl Guard {
    /// Whether the request may be sent now.
    ///
    /// # Errors
    /// [`Failure::SignedOut`] once a sign-in or sign-out was submitted after the request; for a
    /// write whose key is past the replay window (or gone), as [`WriteKeys::check`].
    fn before_send(&self) -> Result<(), Failure> {
        if self.sessions.load(Ordering::SeqCst) != self.submitted {
            return Err(Failure::SignedOut);
        }
        self.write.map_or(Ok(()), |write| self.keys.check(write))
    }
}

/// Makes `request` through `client`, each send only if `guard` allows it; on an expired access
/// token, refreshes the bound session and sends it once more (a write with the same key, any
/// request with its body built again from `request`). A request whose error already says its
/// outcome is not known is not refreshed.
async fn renewing(client: &BoundClient, request: &Request, guard: &Guard) -> Outcome {
    guard.before_send()?;
    match call(client, request).await {
        Err(error) if needs_refresh(&error) => {
            if let Err(refused) = client.refresh().await {
                return Err(refresh_failure(&refused));
            }
            guard.before_send()?;
            call(client, request).await.map_err(|error| resent_failure(&error, request))
        }
        outcome => outcome.map_err(|error| call_failure(&error, Kind::of(request))),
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
