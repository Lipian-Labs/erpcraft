// SPDX-License-Identifier: AGPL-3.0-only
//! The shell: the application's state and the three ways in and out of it. The open screen
//! does the work of its own commands and answers (`shell/`); the shell numbers the requests,
//! keeps the history Back follows, and does what every screen shares: Back, Sign out, a session
//! that ended, changes announced by the feed, and writes whose form was left before they were
//! answered. It also keeps how the person signed in, which the two-factor screen needs, and
//! opens that screen by itself when the person's organisation requires the factor and theirs is
//! off (`shell/required.rs`).

mod entry;
mod form;
mod form_layout;
mod home;
mod list;
mod offer;
mod required;
mod screen;
mod sign_in;
mod status;
mod text;
mod two_factor;
mod value_check;

use std::collections::VecDeque;

use crate::{
    Action, Answer, ChangeKind, Command, CommandError, Effect, Event, Failure, Request, RequestId,
    Snapshot,
};

use offer::usable_while_busy;
use screen::{Arrival, Change, Next, Screen};
use sign_in::SignInScreen;
use status::{Ask, Purpose};
use two_factor::SignInWay;

/// The application's state. See the crate documentation.
///
/// Its `Debug` output never holds a password or a second factor's code: the sign-in form's
/// fields are redacted, and so is the copy of a sent password it keeps while it may ask for a
/// code; so are the two-factor screen's password, code, secret and recovery codes.
#[derive(Debug)]
pub struct Shell {
    /// The number of the last request made; the first is 1.
    last_request: u64,
    /// The open screen.
    screen: Screen,
    /// The screens Back returns to, the latest last: at most the home screen and a list, and
    /// under a two-factor screen opened for a refusal, the form or list refused.
    history: Vec<Screen>,
    /// Saves and deletes still out when their form was left, oldest first: their answers are
    /// dropped, but one that may have changed a record makes that record type's lists stale.
    abandoned: VecDeque<AbandonedWrite>,
    /// How the person signed in, from a successful sign-in until sign-out or the session's end:
    /// the two-factor screen sends what a set-up needs by it. No password.
    signed_in: Option<SignInWay>,
    /// The sign-in request that began this session: a later request is this session's.
    session_from: RequestId,
}

/// A save or delete whose form was left before its answer came.
#[derive(Debug)]
struct AbandonedWrite {
    /// The request.
    id: RequestId,
    /// The record type it writes.
    record_type: String,
    /// The record's id, when the form knew it.
    record_id: Option<i64>,
    /// The record's name, for a stored record (none for a new one or a single record).
    name: Option<String>,
    /// It was a retry of a write whose outcome was already not known when the form was left:
    /// an answer that settles nothing (`form::leaves_unknown`) leaves it possibly applied.
    unresolved: bool,
}

/// The most abandoned writes remembered; past it the oldest is forgotten (its answer then
/// leaves the lists as they are). A runner answers every request, so this is rarely reached.
const MAX_ABANDONED_WRITES: usize = 16;

impl Shell {
    /// A shell at the sign-in form, signed out.
    #[must_use]
    pub fn new() -> Self {
        Self {
            last_request: 0,
            screen: Screen::SignIn(Box::default()),
            history: Vec::new(),
            abandoned: VecDeque::new(),
            signed_in: None,
            session_from: RequestId(0),
        }
    }

    /// Everything the open screen shows now.
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        self.screen.snapshot()
    }

    /// Takes a command. On `Ok`, the state has changed and the effects must be run; on `Err`,
    /// nothing changed.
    ///
    /// # Errors
    /// [`CommandError`] when the open screen does not take the command now.
    pub fn dispatch(&mut self, command: Command) -> Result<Vec<Effect>, CommandError> {
        match command {
            Command::SetField { name, value } => {
                // First of all, so a value too large or too deep is never kept or dropped the
                // usual way, which recurses once per level.
                if !value_check::within_cap(&value) {
                    value_check::release(value);
                    return Err(CommandError::TooLarge(name));
                }
                self.refuse_if_busy()?;
                let ask = self.screen.set_field(&name, value)?;
                Ok(self.ask(ask))
            }
            Command::Invoke { action } => self.invoke(action),
            Command::OpenRow { key } => {
                self.refuse_if_busy()?;
                let next = self.screen.open_row(&key)?;
                Ok(self.follow(next))
            }
            Command::LeaveField { name } => self.leave_field(&name),
        }
    }

    /// Takes the outcome of an effect, or a change the server announced; gives the effects that
    /// follow from it. An event for a request the shell no longer waits for changes nothing.
    #[must_use = "the effects must be run"]
    pub fn handle(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Answered { id, outcome } => self.answered(id, outcome),
            Event::Changed { record_type, id, name, change } => {
                let change = Change { record_type, id, name, kind: change };
                self.mark_lists_behind(&change.record_type);
                let next = self.screen.changed(&change);
                self.follow(next)
            }
            Event::Reset => {
                for screen in &mut self.history {
                    screen.mark_out_of_date();
                }
                let next = self.screen.reset();
                self.follow(next)
            }
        }
    }

    /// A request came back: the sign-in form's question about a tenant, the open screen's
    /// request (a session that ended goes to the sign-in form, whatever the screen), or a late
    /// answer. A sign-in that worked notes how the person signed in.
    fn answered(&mut self, id: RequestId, outcome: Result<Answer, Failure>) -> Vec<Effect> {
        if let Screen::SignIn(form) = &mut self.screen
            && form.is_lookup(id)
        {
            form.methods_answer(outcome);
            return Vec::new();
        }
        let Some(purpose) = self.screen.status_mut().take_answer(id) else {
            return self.late_answer(id, &outcome);
        };
        let on_sign_in = matches!(self.screen, Screen::SignIn(_));
        if !on_sign_in && matches!(outcome, Err(Failure::SignedOut)) {
            return self.session_ended();
        }
        if required::is_setup_required(&outcome) && self.may_open_set_up() {
            return self.open_set_up_for(purpose, outcome);
        }
        let way = self.sign_in_way(purpose, &outcome);
        let next = self.screen.answer(purpose, outcome);
        if way.is_some() {
            self.signed_in = way;
            self.session_from = id;
        }
        self.follow(next)
    }

    /// The session ended: the sign-in form, saying so, and nothing kept of the session.
    fn session_ended(&mut self) -> Vec<Effect> {
        self.screen = Screen::SignIn(Box::new(SignInScreen::with_error(text::SESSION_ENDED)));
        self.history.clear();
        self.abandoned.clear();
        self.signed_in = None;
        Vec::new()
    }

    /// An answer the open screen does not wait for: dropped, unless it is an abandoned save or
    /// delete that went through or may have: [`Failure::OutcomeUnknown`], or, for a retry of a
    /// write already not known, an answer that settles nothing (`Unreachable`, `CannotRetry`, a
    /// rate limit), since the first attempt may have landed after the list behind was loaded.
    /// A first attempt that was `Unreachable` was certainly not applied. Then it counts as a
    /// change to its record:
    /// every list of its record type is stale and the open one loads its first page again, and
    /// an open form of the same record (the same id, else the same name, or the single record)
    /// goes stale as for a change the feed announced. A late read changes nothing.
    ///
    /// One late answer always counts: [`Failure::SignedOut`] to a request this session made (a
    /// read whose screen was left with Back) ends the session. One made before this session's
    /// sign-in belongs to a session already over, and is dropped. So, too, a refusal for a factor
    /// the organisation requires (`required.rs`) to a request this session made opens the
    /// two-factor screen, if the open screen waits for nothing.
    fn late_answer(&mut self, id: RequestId, outcome: &Result<Answer, Failure>) -> Vec<Effect> {
        let was_made = id.0 > self.session_from.0 && id.0 <= self.last_request;
        let of_this_session = self.signed_in.is_some() && was_made;
        if of_this_session && matches!(outcome, Err(Failure::SignedOut)) {
            return self.session_ended();
        }
        let mut effects = self.abandoned_answer(id, outcome);
        if of_this_session && required::is_setup_required(outcome) {
            effects.extend(self.late_set_up_required());
        }
        effects
    }

    /// The answer to request `id`, if it is an abandoned save or delete (`late_answer`): a
    /// change to its record when it may have landed.
    fn abandoned_answer(
        &mut self,
        id: RequestId,
        outcome: &Result<Answer, Failure>,
    ) -> Vec<Effect> {
        let Some(position) = self.abandoned.iter().position(|write| write.id == id) else {
            return Vec::new();
        };
        let Some(write) = self.abandoned.remove(position) else { return Vec::new() };
        let may_have_landed = matches!(outcome, Ok(_) | Err(Failure::OutcomeUnknown))
            || (write.unresolved && form::leaves_unknown(outcome));
        if !may_have_landed {
            return Vec::new();
        }
        // A delete is taken as an update too: if it landed, the form's read says so.
        let change = Change {
            record_type: write.record_type,
            id: write.record_id,
            name: write.name.unwrap_or_default(),
            kind: ChangeKind::Updated,
        };
        self.mark_lists_behind(&change.record_type);
        let next = self.screen.changed(&change);
        self.follow(next)
    }

    /// Refuses a command while a request is out.
    fn refuse_if_busy(&self) -> Result<(), CommandError> {
        if self.screen.status().busy() { Err(CommandError::Busy) } else { Ok(()) }
    }

    /// Does `action` if the open screen lists it enabled.
    fn invoke(&mut self, action: Action) -> Result<Vec<Effect>, CommandError> {
        if !usable_while_busy(action) {
            self.refuse_if_busy()?;
        }
        let offered =
            self.screen.actions().iter().any(|state| state.action == action && state.enabled);
        if !offered {
            return Err(CommandError::NotAvailable(action));
        }
        match action {
            Action::Back => Ok(self.back(Arrival::default())),
            Action::SignOut => Ok(self.sign_out()),
            Action::Cancel if matches!(self.screen, Screen::SignIn(_)) => Ok(self.cancel()),
            Action::TwoFactor => {
                let way = self.signed_in.clone().ok_or(CommandError::NotAvailable(action))?;
                Ok(self.follow(two_factor::open(way)))
            }
            _ => {
                let next = self.screen.invoke(action)?;
                Ok(self.follow(next))
            }
        }
    }

    /// Goes where `next` says and makes the request it carries.
    fn follow(&mut self, next: Next) -> Vec<Effect> {
        match next {
            Next::Stay(ask) => self.ask(ask),
            Next::Open(screen, ask) => {
                let previous = std::mem::replace(&mut self.screen, screen);
                self.history.push(previous);
                self.ask(ask)
            }
            Next::Replace(screen, ask) => {
                self.screen = screen;
                self.history.clear();
                self.ask(ask)
            }
            Next::Leave(arrival) => self.back(arrival),
        }
    }

    /// Back to the screen before, dropping whatever the open one waited for. A list behind a
    /// form that saved or deleted something loads its first page again; a screen behind a
    /// two-factor screen opened for its refusal loads again what was refused.
    fn back(&mut self, arrival: Arrival) -> Vec<Effect> {
        let Some(previous) = self.history.pop() else {
            // Nothing to go back to: the notice is shown here.
            self.screen.status_mut().notice = arrival.notice;
            return Vec::new();
        };
        let touched = matches!(&self.screen, Screen::Form(form) if form.touched());
        let load_again =
            matches!(&self.screen, Screen::TwoFactor(screen) if screen.reloads_behind());
        if let Screen::Form(form) = &self.screen
            && let Some(id) = form.pending_write()
        {
            let record_type = form.record_type().to_owned();
            let name = form.record_name().map(str::to_owned);
            let record_id = form.record_id();
            let unresolved = form.write_unresolved();
            if self.abandoned.len() >= MAX_ABANDONED_WRITES {
                self.abandoned.pop_front();
            }
            let write = AbandonedWrite { id, record_type, record_id, name, unresolved };
            self.abandoned.push_back(write);
        }
        self.screen = previous;
        if touched && let Screen::List(list) = &mut self.screen {
            list.mark_stale();
        }
        let mut ask = self.screen.arrive(arrival);
        if load_again && ask.is_none() {
            ask = self.screen.load_again();
        }
        self.ask(ask)
    }

    /// Ends the session: the sign-in form at once, busy until the server answers, whatever it
    /// answers, so a new sign-in cannot cross the sign-out.
    fn sign_out(&mut self) -> Vec<Effect> {
        self.screen = Screen::SignIn(Box::default());
        self.history.clear();
        self.abandoned.clear();
        self.signed_in = None;
        self.ask(Some(Ask::new(Purpose::SignOut, Request::SignOut)))
    }

    /// How a sign-in answered `outcome` signed the person in, when it did: read from the sign-in
    /// form before it takes the answer, which drops what it sent.
    fn sign_in_way(
        &self,
        purpose: Purpose,
        outcome: &Result<Answer, Failure>,
    ) -> Option<SignInWay> {
        let Screen::SignIn(form) = &self.screen else { return None };
        if !matches!(outcome, Ok(Answer::SignedIn)) {
            return None;
        }
        form.sign_in_way(purpose)
    }

    /// The user left the field `name`. On the sign-in form that asks which ways the tenant signs
    /// in, if it is not known yet, without making the form wait: the user goes on typing, and the
    /// answer is matched by its own number (`SignInScreen::is_lookup`) before any waited-for
    /// one. Never refused for a busy screen. Elsewhere it asks for nothing yet.
    fn leave_field(&mut self, name: &str) -> Result<Vec<Effect>, CommandError> {
        let Screen::SignIn(form) = &self.screen else { return Ok(Vec::new()) };
        let Some(tenant) = form.leave_field(name)? else { return Ok(Vec::new()) };
        let id = self.next_request();
        if let Screen::SignIn(form) = &mut self.screen {
            form.looking_up(id, tenant.clone());
        }
        Ok(vec![Effect { id, request: Request::SignInMethods { tenant }, retry_of: None }])
    }

    /// Gives up the sign-in through the provider the sign-in form waits for: the form stops
    /// waiting at once (so its answer, whatever it is, is dropped as a late one), and the runner
    /// is asked to stop it and to end any session it made. Nothing waits for that request. At
    /// the code step of a two-factor sign-in, the form goes back to its three fields and nothing
    /// is asked (Cancel is not offered there while the code is out).
    fn cancel(&mut self) -> Vec<Effect> {
        let Screen::SignIn(form) = &mut self.screen else { return Vec::new() };
        let Some(sign_in) = form.cancel() else { return Vec::new() };
        let id = self.next_request();
        vec![Effect { id, request: Request::CancelProviderSignIn { sign_in }, retry_of: None }]
    }

    /// Lists behind the open screen show `record_type` out of date: they load again when Back
    /// returns to them.
    fn mark_lists_behind(&mut self, record_type: &str) {
        for screen in &mut self.history {
            if let Screen::List(list) = screen
                && list.record_type() == record_type
            {
                list.mark_stale();
            }
        }
    }

    /// Numbers `ask`'s request, makes the open screen wait for it, and gives it as an effect.
    fn ask(&mut self, ask: Option<Ask>) -> Vec<Effect> {
        let Some(ask) = ask else { return Vec::new() };
        let id = self.next_request();
        self.screen.status_mut().waiting = Some(status::Waiting { id, purpose: ask.purpose });
        vec![Effect { id, request: ask.request, retry_of: ask.retry_of }]
    }

    /// The next request's number.
    fn next_request(&mut self) -> RequestId {
        self.last_request = self.last_request.saturating_add(1);
        RequestId(self.last_request)
    }
}

impl Default for Shell {
    fn default() -> Self {
        Self::new()
    }
}
