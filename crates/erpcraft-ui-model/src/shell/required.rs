// SPDX-License-Identifier: AGPL-3.0-only
//! The person's organisation requires two-factor sign-in and theirs is off: the server refuses
//! every request but the two-factor screen's with `SECOND_FACTOR_SETUP_REQUIRED`. The shell takes
//! that refusal once, here, as it takes a session that ended: the screen that asked takes it as
//! any refusal and goes into the history, and the two-factor screen opens on top and reads the
//! status. Back is not offered there until the factor is on; then Back returns to the screen
//! behind, which loads again what the refusal kept from loading (`Screen::load_again`).
//!
//! The sign-in form and the two-factor screen itself never make way: the first has no session
//! to hold, the second shows the refusal as any other.

use erpcraft_api::ErrorCode;

use crate::{Answer, Effect, Failure};

use super::screen::Screen;
use super::status::Purpose;
use super::{Shell, two_factor};

/// Whether `outcome` is the server's refusal for a factor the organisation requires and the
/// person has not set up.
pub(super) fn is_setup_required(outcome: &Result<Answer, Failure>) -> bool {
    matches!(
        outcome,
        Err(Failure::Refused(error)) if error.code == ErrorCode::SecondFactorSetupRequired
    )
}

impl Shell {
    /// Whether the open screen makes way for the two-factor screen: someone is signed in, and it
    /// is neither the sign-in form nor the two-factor screen.
    pub(super) fn may_open_set_up(&self) -> bool {
        let is_exempt = matches!(self.screen, Screen::SignIn(_) | Screen::TwoFactor(_));
        self.signed_in.is_some() && !is_exempt
    }

    /// The open screen's request, made for `purpose`, was refused for a factor not set up: the
    /// screen takes the refusal as it takes any (a form keeps its drafts), and the two-factor
    /// screen opens on top of it. What the screen would do next is not done: it loads again
    /// when Back returns to it.
    pub(super) fn open_set_up_for(
        &mut self,
        purpose: Purpose,
        outcome: Result<Answer, Failure>,
    ) -> Vec<Effect> {
        let _not_followed = self.screen.answer(purpose, outcome);
        self.open_set_up()
    }

    /// A request the open screen no longer waits for, made by this session, was refused for a
    /// factor not set up. An open screen that waits for nothing makes way, as for its own
    /// request; one that waits for a request of its own does not (leaving it now would drop
    /// that answer, a write's above all): its own refusal will bring the person there.
    pub(super) fn late_set_up_required(&mut self) -> Vec<Effect> {
        if !self.may_open_set_up() || self.screen.status().busy() {
            return Vec::new();
        }
        self.open_set_up()
    }

    /// Opens the two-factor screen on top of the open one, reading the status.
    fn open_set_up(&mut self) -> Vec<Effect> {
        let Some(way) = self.signed_in.clone() else { return Vec::new() };
        self.follow(two_factor::open_for_required(way))
    }
}
