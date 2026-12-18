// SPDX-License-Identifier: AGPL-3.0-only
//! The open screen, one of five, and what a screen can ask the shell to do next.

use serde_json::Value;

use crate::{Action, ActionState, Answer, ChangeKind, CommandError, Failure, Notice, Snapshot};

use super::form::FormScreen;
use super::home::HomeScreen;
use super::list::ListScreen;
use super::sign_in::SignInScreen;
use super::status::{Ask, Purpose, Status};
use super::two_factor::TwoFactorScreen;

/// A screen's state.
#[derive(Debug)]
pub(super) enum Screen {
    /// The sign-in form. Boxed, as a record's form is: while it may ask for a second factor's
    /// code it holds a copy of what it sent, which makes it larger than the other screens.
    SignIn(Box<SignInScreen>),
    /// The record types.
    Home(HomeScreen),
    /// A record type's list.
    List(ListScreen),
    /// A record's form.
    Form(Box<FormScreen>),
    /// The signed-in person's two-factor sign-in. Boxed, as it holds the secret or the recovery
    /// codes while it shows them.
    TwoFactor(Box<TwoFactorScreen>),
}

/// What follows from a command or an answer.
#[derive(Debug)]
pub(super) enum Next {
    /// The same screen, with the request it makes, if any.
    Stay(Option<Ask>),
    /// Another screen on top of this one (Back returns here), with the request it makes.
    Open(Screen, Option<Ask>),
    /// Another screen instead of this one and everything before it.
    Replace(Screen, Option<Ask>),
    /// Back to the screen before.
    Leave(Arrival),
}

/// What the screen gone back to is told.
#[derive(Debug, Default)]
pub(super) struct Arrival {
    /// The notice it shows.
    pub(super) notice: Option<Notice>,
    /// The record deleted, whose row a list drops.
    pub(super) removed: Option<String>,
}

/// A change the feed announced.
#[derive(Debug)]
pub(super) struct Change {
    /// The record type's name.
    pub(super) record_type: String,
    /// The record's id, if the feed gave it.
    pub(super) id: Option<i64>,
    /// The record's name.
    pub(super) name: String,
    /// What happened.
    pub(super) kind: ChangeKind,
}

impl Screen {
    pub(super) fn status(&self) -> &Status {
        match self {
            Self::SignIn(screen) => &screen.status,
            Self::Home(screen) => &screen.status,
            Self::List(screen) => &screen.status,
            Self::Form(screen) => &screen.status,
            Self::TwoFactor(screen) => &screen.status,
        }
    }

    pub(super) fn status_mut(&mut self) -> &mut Status {
        match self {
            Self::SignIn(screen) => &mut screen.status,
            Self::Home(screen) => &mut screen.status,
            Self::List(screen) => &mut screen.status,
            Self::Form(screen) => &mut screen.status,
            Self::TwoFactor(screen) => &mut screen.status,
        }
    }

    pub(super) fn snapshot(&self) -> Snapshot {
        match self {
            Self::SignIn(screen) => screen.snapshot(),
            Self::Home(screen) => screen.snapshot(),
            Self::List(screen) => screen.snapshot(),
            Self::Form(screen) => screen.snapshot(),
            Self::TwoFactor(screen) => screen.snapshot(),
        }
    }

    pub(super) fn actions(&self) -> Vec<ActionState> {
        match self {
            Self::SignIn(screen) => screen.actions(),
            Self::Home(screen) => screen.actions(),
            Self::List(screen) => screen.actions(),
            Self::Form(screen) => screen.actions(),
            Self::TwoFactor(screen) => screen.actions(),
        }
    }

    /// Keeps a field's value; a form may then ask to read its record again.
    pub(super) fn set_field(
        &mut self,
        name: &str,
        value: Value,
    ) -> Result<Option<Ask>, CommandError> {
        match self {
            Self::SignIn(screen) => screen.set_field(name, value).map(|()| None),
            Self::Form(screen) => screen.set_field(name, value),
            Self::TwoFactor(screen) => screen.set_field(name, value).map(|()| None),
            Self::Home(_) | Self::List(_) => Err(CommandError::NoSuchField(name.to_owned())),
        }
    }

    pub(super) fn open_row(&self, key: &str) -> Result<Next, CommandError> {
        match self {
            Self::Home(screen) => screen.open_row(key),
            Self::List(screen) => screen.open_row(key),
            Self::SignIn(_) | Self::Form(_) | Self::TwoFactor(_) => {
                Err(CommandError::NoSuchRow(key.to_owned()))
            }
        }
    }

    /// Does a screen's own action (not Back or Sign out, which the shell does, nor the sign-in
    /// form's Cancel and Home's Two-factor sign-in).
    pub(super) fn invoke(&mut self, action: Action) -> Result<Next, CommandError> {
        match self {
            Self::SignIn(screen) => screen.invoke(action),
            Self::Home(screen) => screen.invoke(action),
            Self::List(screen) => screen.invoke(action),
            Self::Form(screen) => screen.invoke(action),
            Self::TwoFactor(screen) => screen.invoke(action),
        }
    }

    pub(super) fn answer(&mut self, purpose: Purpose, outcome: Result<Answer, Failure>) -> Next {
        match self {
            Self::SignIn(screen) => screen.answer(purpose, outcome),
            Self::Home(screen) => screen.answer(purpose, outcome),
            Self::List(screen) => screen.answer(purpose, outcome),
            Self::Form(screen) => screen.answer(purpose, outcome),
            Self::TwoFactor(screen) => screen.answer(purpose, outcome),
        }
    }

    pub(super) fn changed(&mut self, change: &Change) -> Next {
        match self {
            Self::List(screen) => screen.changed(change),
            Self::Form(screen) => screen.changed(change),
            Self::SignIn(_) | Self::Home(_) | Self::TwoFactor(_) => Next::Stay(None),
        }
    }

    /// The change feed lost track: a list or form counts itself out of date by its own rules.
    /// The home screen (record types, not records), the sign-in form and the two-factor screen
    /// (no records) are left as they are.
    pub(super) fn reset(&mut self) -> Next {
        match self {
            Self::List(screen) => {
                screen.mark_stale();
                Next::Stay(screen.refresh_if_stale())
            }
            Self::Form(screen) => screen.reset(),
            Self::SignIn(_) | Self::Home(_) | Self::TwoFactor(_) => Next::Stay(None),
        }
    }

    /// The screen is open again after Back: shows `arrival`'s notice (or none), and a list
    /// drops a deleted row and loads its first page again if records changed meanwhile; a form
    /// reads its record again by its stale rules.
    pub(super) fn arrive(&mut self, arrival: Arrival) -> Option<Ask> {
        self.status_mut().notice = arrival.notice;
        match self {
            Self::List(list) => {
                if let Some(name) = arrival.removed {
                    list.remove_row(&name);
                }
                list.refresh_if_stale()
            }
            Self::Form(form) => form.arrive(),
            Self::SignIn(_) | Self::Home(_) | Self::TwoFactor(_) => None,
        }
    }

    /// The screen is open again after the two-factor screen the shell opened in place of its
    /// request, refused for a factor the organisation requires: it loads again what that kept
    /// from loading (home its record types, a list its description or first page, a form its
    /// description or record), rather than show the refusal.
    pub(super) fn load_again(&mut self) -> Option<Ask> {
        match self {
            Self::Home(home) => Some(home.load_again()),
            Self::List(list) => list.load_again(),
            Self::Form(form) => form.load_again(),
            Self::SignIn(_) | Self::TwoFactor(_) => None,
        }
    }

    /// The change feed lost track while the screen was in the history: a list or form counts
    /// itself out of date, and acts on it when Back returns to it.
    pub(super) fn mark_out_of_date(&mut self) {
        match self {
            Self::List(list) => list.mark_stale(),
            Self::Form(form) => form.mark_stale(),
            Self::SignIn(_) | Self::Home(_) | Self::TwoFactor(_) => {}
        }
    }
}
