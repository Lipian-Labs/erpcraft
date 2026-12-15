// SPDX-License-Identifier: AGPL-3.0-only
//! A sign-in through the tenant's provider (#102), as one request of the screens: make a code
//! verifier and a state, listen on 127.0.0.1, start the sign-in at the server, open the page it
//! gives in the system browser, wait for the browser to come back ([`super::callback`]), and
//! exchange the code for a session.
//!
//! - **Cancel.** Each sign-in on its way has a switch in [`ProviderFlows`], under its request
//!   number; `Request::CancelProviderSignIn` turns it on. A sign-in waiting for the browser
//!   stops at once and its listener closes. One whose code came back exchanges it only if the
//!   switch is still off, checked after it has the sign-in turn (below); one whose exchange was
//!   already on the wire when the switch went on ends the session the exchange made: forgotten
//!   here at once, and the server asked to end it. One that had ended, its answer not yet taken by
//!   the screen, has its session ended by the cancel itself: the turn remembers which sign-in made
//!   the session the client has.
//! - **One sign-in at a time.** Exchanging a code installs a session in the client, as a
//!   password sign-in and a sign-out change it. Each of the three holds the backend's sign-in
//!   turn (an async mutex) while it does, so a sign-in given up while its exchange was on the
//!   wire ends its own session, never a newer one: a password sign-in sent after the cancel
//!   waits for the turn, and installs its session after the given-up one was ended.
//! - **Five minutes.** The wait for the browser ends after [`ProviderSettings::timeout`], as
//!   `ProviderSignInError::Expired`; the listener closes.
//! - **Nothing secret is written.** The state, the code, the verifier and the page's URL are in
//!   no message and no `Debug`; what goes to standard error names only what failed and, for a
//!   system error, its kind.

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use erpcraft_api::ProviderSignInError;
use erpcraft_client::{Client, ProviderSecrets};
use erpcraft_ui::Outcome;
use erpcraft_ui_model::{Answer, Failure, RequestId};
use tokio::sync::watch;

use super::browser::{Browser, SystemBrowser, openable};
use super::callback::{Callback, CallbackListener};
use super::failures::sign_in_failure;
use super::race::{Either, race};

/// How long the browser has to come back.
const BROWSER_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long one request to the listener has to arrive, and its answer to be written.
const REQUEST_TIME: Duration = Duration::from_secs(10);

/// How a sign-in through the provider runs: its limits, and the browser it opens.
pub(crate) struct ProviderSettings {
    /// How long the browser has to come back.
    pub(crate) timeout: Duration,
    /// How long one request to the listener has to arrive.
    pub(crate) request_time: Duration,
    /// What opens the page.
    pub(crate) browser: Arc<dyn Browser>,
}

impl Default for ProviderSettings {
    /// Five minutes for the browser, ten seconds a request, the system's browser.
    fn default() -> Self {
        Self {
            timeout: BROWSER_TIMEOUT,
            request_time: REQUEST_TIME,
            browser: Arc::new(SystemBrowser),
        }
    }
}

/// The cancel switches of the sign-ins through the provider on their way, by request number.
#[derive(Default)]
pub(crate) struct ProviderFlows {
    switches: Mutex<HashMap<RequestId, watch::Sender<bool>>>,
}

impl ProviderFlows {
    /// The switch of sign-in `id`, off.
    pub(crate) fn start(&self, id: RequestId) -> watch::Receiver<bool> {
        let (switch, watched) = watch::channel(false);
        self.with(|switches| switches.insert(id, switch));
        watched
    }

    /// Turns sign-in `id`'s switch on; nothing for a sign-in that already ended.
    pub(crate) fn cancel(&self, id: RequestId) {
        if let Some(switch) = self.with(|switches| switches.remove(&id)) {
            switch.send_replace(true);
        }
    }

    /// Forgets sign-in `id`, which has ended.
    pub(crate) fn end(&self, id: RequestId) {
        self.with(|switches| switches.remove(&id));
    }

    /// Runs `change` on the switches. A panic elsewhere while they were held leaves them whole:
    /// each change is one insert or remove.
    fn with<R>(&self, change: impl FnOnce(&mut HashMap<RequestId, watch::Sender<bool>>) -> R) -> R {
        let mut switches = self.switches.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut switches)
    }
}

/// One sign-in through the provider, as its task needs it.
pub(crate) struct ProviderJob {
    /// Its request number.
    pub(crate) id: RequestId,
    /// The plain client: the exchange installs the session in it.
    pub(crate) client: Client,
    /// The tenant's name.
    pub(crate) tenant: String,
    /// Its limits and browser.
    pub(crate) settings: Arc<ProviderSettings>,
    /// Its cancel switch.
    pub(crate) cancel: watch::Receiver<bool>,
    /// The backend's sign-in turn, with the sign-in that made the client's session.
    pub(crate) sign_ins: Arc<tokio::sync::Mutex<Option<RequestId>>>,
}

impl ProviderJob {
    /// The whole sign-in. Given up ([`ProviderFlows::cancel`]) it ends in
    /// [`Failure::Unreachable`], which nobody reads: the screen stopped waiting for it.
    pub(crate) async fn run(&self) -> Outcome {
        let secrets = ProviderSecrets::random().map_err(|_no_random| {
            report("no random bytes for the sign-in's secrets");
            Failure::Unreachable
        })?;
        let secrets = Arc::new(secrets);
        let listener = listen().await?;
        let port = listener.port().map_err(|error| system_failure("listening", &error))?;
        let started = self.client.start_provider_sign_in(&self.tenant, port, &secrets).await;
        let started = started.map_err(|error| sign_in_failure(&error))?;
        if is_on(&self.cancel) {
            return Err(Failure::Unreachable);
        }
        open_browser(&self.settings, &started.authorization_url).await?;
        match self.wait_for_browser(listener, Arc::clone(&secrets)).await? {
            Callback::Error(word) => Err(Failure::Provider(word)),
            Callback::Code(code) => self.finish(&code, &secrets).await,
        }
    }

    /// Waits for the browser, until it comes back, the time is up, or the sign-in is given up.
    async fn wait_for_browser(
        &self,
        listener: CallbackListener,
        secrets: Arc<ProviderSecrets>,
    ) -> Result<Callback, Failure> {
        let settings = &self.settings;
        let waiting =
            tokio::time::timeout(settings.timeout, listener.wait(secrets, settings.request_time));
        match race(switched_on(self.cancel.clone()), waiting).await {
            Either::Left(()) => Err(Failure::Unreachable),
            Either::Right(Err(_elapsed)) => Err(Failure::Provider(ProviderSignInError::Expired)),
            Either::Right(Ok(Err(error))) => Err(system_failure("waiting for the browser", &error)),
            Either::Right(Ok(Ok(callback))) => Ok(callback),
        }
    }

    /// Exchanges `code` for a session, holding the sign-in turn: not at all once the sign-in
    /// was given up, and, given up while the exchange was on the wire, ending the session it
    /// made.
    async fn finish(&self, code: &str, secrets: &ProviderSecrets) -> Outcome {
        let mut made_by = self.sign_ins.lock().await;
        if is_on(&self.cancel) {
            return Err(Failure::Unreachable);
        }
        let finished = self.client.finish_provider_sign_in(&self.tenant, code, secrets).await;
        if let Err(error) = finished {
            return Err(sign_in_failure(&error));
        }
        if is_on(&self.cancel) {
            // The session in the client is this exchange's: every other sign-in and sign-out
            // waits for the turn. The client forgets it whatever the server answers; a session
            // the server did not end ends there when its tokens expire.
            let _revoked = self.client.sign_out().await.is_ok();
            *made_by = None;
            return Err(Failure::Unreachable);
        }
        *made_by = Some(self.id);
        Ok(Answer::SignedIn)
    }
}

/// Ends once `switch` is on, or once nobody can turn it on any more (the backend is gone).
async fn switched_on(mut switch: watch::Receiver<bool>) {
    let _on_or_gone = switch.wait_for(|on| *on).await.map(|_on| ());
}

/// Whether `switch` is on, or nobody can turn it on any more.
fn is_on(switch: &watch::Receiver<bool>) -> bool {
    *switch.borrow() || switch.has_changed().is_err()
}

/// A listener on 127.0.0.1.
async fn listen() -> Result<CallbackListener, Failure> {
    CallbackListener::bind().await.map_err(|error| system_failure("listening", &error))
}

/// Opens `page` in the browser, if it may be sent there; off the runtime's threads, since the
/// launcher is watched for a moment.
async fn open_browser(settings: &ProviderSettings, page: &str) -> Result<(), Failure> {
    let Some(url) = openable(page) else {
        report("the server's sign-in page is not one the browser may be sent to");
        return Err(Failure::Provider(ProviderSignInError::Unavailable));
    };
    let browser = Arc::clone(&settings.browser);
    match tokio::task::spawn_blocking(move || browser.open(url.as_str())).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => {
            report(&format!("the browser could not be opened ({})", error.kind()));
            Err(Failure::BrowserNotOpened)
        }
        Err(_ended) => {
            report("the browser could not be opened");
            Err(Failure::BrowserNotOpened)
        }
    }
}

/// A system error while `doing` something: written to standard error with its kind only (its
/// message could name a path or an address), and the sign-in is unreachable.
fn system_failure(doing: &str, error: &std::io::Error) -> Failure {
    report(&format!("{doing} failed ({})", error.kind()));
    Failure::Unreachable
}

/// Writes why a sign-in through the provider failed to standard error, where the program
/// reports too. `what` never holds a state, a code, a verifier or a URL.
fn report(what: &str) {
    // If standard error cannot be written either, the screens still say it failed.
    let _unwritten = writeln!(
        std::io::stderr().lock(),
        "erpcraft-desktop: a sign-in through the provider failed: {what}"
    );
}
