// SPDX-License-Identifier: AGPL-3.0-only
//! The shell: the application's state and the three ways in and out of it. The open screen
//! does the work of its own commands and answers (`shell/`); the shell numbers the requests,
//! keeps the history Back follows, and does what every screen shares: Back, Sign out, a session
//! that ended, and changes announced by the feed.

mod form;
mod form_layout;
mod home;
mod list;
mod offer;
mod screen;
mod sign_in;
mod status;
mod text;
mod value_check;

use crate::{Action, Command, CommandError, Effect, Event, Failure, Request, RequestId, Snapshot};

use offer::usable_while_busy;
use screen::{Arrival, Change, Next, Screen};
use sign_in::SignInScreen;
use status::{Ask, Purpose};

/// The application's state. See the crate documentation.
///
/// Its `Debug` output never holds a password: the sign-in form's is redacted, and it is gone
/// once the form is sent.
#[derive(Debug)]
pub struct Shell {
    /// The number of the last request made; the first is 1.
    last_request: u64,
    /// The open screen.
    screen: Screen,
    /// The screens Back returns to, the latest last: at most the home screen and a list.
    history: Vec<Screen>,
}

impl Shell {
    /// A shell at the sign-in form, signed out.
    #[must_use]
    pub fn new() -> Self {
        Self {
            last_request: 0,
            screen: Screen::SignIn(SignInScreen::default()),
            history: Vec::new(),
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
                self.refuse_if_busy()?;
                self.screen.set_field(&name, value)?;
                Ok(Vec::new())
            }
            Command::Invoke { action } => self.invoke(action),
            Command::OpenRow { key } => {
                self.refuse_if_busy()?;
                let next = self.screen.open_row(&key)?;
                Ok(self.follow(next))
            }
        }
    }

    /// Takes the outcome of an effect, or a change the server announced; gives the effects that
    /// follow from it. An event for a request the shell no longer waits for changes nothing.
    #[must_use = "the effects must be run"]
    pub fn handle(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Answered { id, outcome } => {
                let Some(purpose) = self.screen.status_mut().take_answer(id) else {
                    return Vec::new();
                };
                let on_sign_in = matches!(self.screen, Screen::SignIn(_));
                if !on_sign_in && matches!(outcome, Err(Failure::SignedOut)) {
                    self.screen = Screen::SignIn(SignInScreen::with_error(text::SESSION_ENDED));
                    self.history.clear();
                    return Vec::new();
                }
                let next = self.screen.answer(purpose, outcome);
                self.follow(next)
            }
            Event::Changed { record_type, name, change } => {
                let change = Change { record_type, name, kind: change };
                self.mark_lists_behind(&change.record_type);
                let next = self.screen.changed(&change);
                self.follow(next)
            }
        }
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
    /// form that saved or deleted something loads its first page again.
    fn back(&mut self, arrival: Arrival) -> Vec<Effect> {
        let Some(previous) = self.history.pop() else {
            // Nothing to go back to: the notice is shown here.
            self.screen.status_mut().notice = arrival.notice;
            return Vec::new();
        };
        let touched = matches!(&self.screen, Screen::Form(form) if form.touched());
        self.screen = previous;
        if touched && let Screen::List(list) = &mut self.screen {
            list.mark_stale();
        }
        let ask = self.screen.arrive(arrival);
        self.ask(ask)
    }

    /// Ends the session: the sign-in form at once, busy until the server answers, whatever it
    /// answers, so a new sign-in cannot cross the sign-out.
    fn sign_out(&mut self) -> Vec<Effect> {
        self.screen = Screen::SignIn(SignInScreen::default());
        self.history.clear();
        self.ask(Some(Ask::new(Purpose::SignOut, Request::SignOut)))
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
        self.last_request = self.last_request.saturating_add(1);
        let id = RequestId(self.last_request);
        self.screen.status_mut().waiting = Some(status::Waiting { id, purpose: ask.purpose });
        vec![Effect { id, request: ask.request }]
    }
}

impl Default for Shell {
    fn default() -> Self {
        Self::new()
    }
}
