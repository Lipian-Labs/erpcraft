// SPDX-License-Identifier: AGPL-3.0-only
//! [`Sweeps`]: the attachment sweeps of one app state, as a small pure state the server keeps in
//! a `watch` channel (`super::sweep`). Every sweep goes through it (the one after deletes,
//! `AppState::run_cleanup_once`'s, the clean-up job's), so they are single-flight:
//!
//! - **At most one pass runs, and at most one is owed.** A pass is either the short one after a
//!   delete ([`Pass::AfterDelete`]) or a full one ([`Pass::Full`]). Asking while nothing runs
//!   starts a pass ([`Sweeps::ask`] says to start it). Asking while one runs owes one more pass,
//!   the larger of what was asked, however many ask: a delete that commits meanwhile is covered
//!   (a pass reads the queue when it starts), and a full sweep asked while a short pass runs gets
//!   one full pass after it. A full sweep asked while a full pass runs joins that pass.
//! - **Waiting for one's pass.** Passes are numbered as they start; [`Asked::wait_for`] is the
//!   number of the pass that covers the request, and [`Sweeps::done`] says when it has ended.
//!   The callers of a full sweep wait for it; a delete does not.
//! - **Settled** means no pass running and none owed: what `AppState::attachment_sweeps_settled`
//!   waits for.

/// The size of a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Pass {
    /// After a delete: the first few queued contents in the sweep's order (never tried first).
    AfterDelete,
    /// The clean-up job's: up to its whole batch.
    Full,
}

/// What asking for a pass decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Asked {
    /// The pass the caller must start now, if nothing was running.
    pub(crate) start: Option<Pass>,
    /// The number of the pass that covers the request: wait until [`Sweeps::done`] says so.
    pub(crate) wait_for: u64,
}

/// The sweeps of one app state: the pass running, the pass owed, and how many have started and
/// ended.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sweeps {
    running: Option<Pass>,
    owed: Option<Pass>,
    started: u64,
    finished: u64,
}

impl Sweeps {
    /// Asks for a pass of size `pass`; see the module documentation.
    pub(crate) fn ask(&mut self, pass: Pass) -> Asked {
        let Some(running) = self.running else {
            self.running = Some(pass);
            self.started = self.started.saturating_add(1);
            return Asked { start: Some(pass), wait_for: self.started };
        };
        if pass == Pass::Full && running == Pass::Full {
            return Asked { start: None, wait_for: self.started };
        }
        self.owed = Some(self.owed.map_or(pass, |owed| owed.max(pass)));
        Asked { start: None, wait_for: self.started.saturating_add(1) }
    }

    /// The running pass ended: gives the owed pass, which now runs, or `None` when nothing is
    /// owed and no pass runs any more.
    pub(crate) fn finish_pass(&mut self) -> Option<Pass> {
        self.finished = self.finished.saturating_add(1);
        self.running = self.owed.take();
        if self.running.is_some() {
            self.started = self.started.saturating_add(1);
        }
        self.running
    }

    /// The task running the passes ended without finishing (it panicked): nothing runs or is
    /// owed any more, and every pass counts as ended, so no caller waits for ever; what was owed
    /// is left to the next sweep.
    pub(crate) fn abandon(&mut self) {
        self.running = None;
        // The owed pass has a number its callers wait for, though it never started.
        if self.owed.take().is_some() {
            self.started = self.started.saturating_add(1);
        }
        self.finished = self.started;
    }

    /// Whether pass number `pass` has ended.
    pub(crate) fn done(&self, pass: u64) -> bool {
        self.finished >= pass
    }

    /// No pass running and none owed.
    pub(crate) fn settled(&self) -> bool {
        self.running.is_none() && self.owed.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_ask_starts_a_pass_and_the_next_ones_owe_one_more() {
        let mut sweeps = Sweeps::default();
        assert!(sweeps.settled());
        let first = sweeps.ask(Pass::AfterDelete);
        assert_eq!(first, Asked { start: Some(Pass::AfterDelete), wait_for: 1 });
        let second = sweeps.ask(Pass::AfterDelete);
        let third = sweeps.ask(Pass::AfterDelete);
        assert_eq!((second.start, second.wait_for), (None, 2));
        assert_eq!(third, second, "coalesced into the same owed pass");
        assert!(!sweeps.settled());
    }

    #[test]
    fn two_full_sweeps_asked_while_a_short_pass_runs_get_one_full_pass_not_two() {
        let mut sweeps = Sweeps::default();
        sweeps.ask(Pass::AfterDelete);
        let one = sweeps.ask(Pass::Full);
        let two = sweeps.ask(Pass::Full);
        assert_eq!(one, Asked { start: None, wait_for: 2 });
        assert_eq!(two, one);

        assert_eq!(sweeps.finish_pass(), Some(Pass::Full));
        assert!(!sweeps.done(2));
        assert_eq!(sweeps.finish_pass(), None, "one more pass, not two");
        assert!(sweeps.done(2));
        assert!(sweeps.settled());
    }

    #[test]
    fn a_full_sweep_asked_while_a_full_pass_runs_joins_it() {
        let mut sweeps = Sweeps::default();
        sweeps.ask(Pass::Full);
        let joined = sweeps.ask(Pass::Full);
        assert_eq!(joined, Asked { start: None, wait_for: 1 });
        assert_eq!(sweeps.finish_pass(), None);
        assert!(sweeps.done(1));
    }

    #[test]
    fn the_owed_pass_is_the_larger_of_what_was_asked() {
        let mut sweeps = Sweeps::default();
        sweeps.ask(Pass::AfterDelete);
        sweeps.ask(Pass::AfterDelete);
        sweeps.ask(Pass::Full);
        sweeps.ask(Pass::AfterDelete);
        assert_eq!(sweeps.finish_pass(), Some(Pass::Full));

        let mut sweeps = Sweeps::default();
        sweeps.ask(Pass::Full);
        sweeps.ask(Pass::AfterDelete);
        assert_eq!(sweeps.finish_pass(), Some(Pass::AfterDelete), "a delete during a full pass");
        assert_eq!(sweeps.finish_pass(), None);
        assert!(sweeps.settled());
    }

    #[test]
    fn an_abandoned_task_ends_every_pass_and_lets_the_next_ask_start_one() {
        let mut sweeps = Sweeps::default();
        sweeps.ask(Pass::AfterDelete);
        let waiting = sweeps.ask(Pass::Full);
        sweeps.abandon();
        assert!(sweeps.settled());
        assert!(sweeps.done(waiting.wait_for), "no caller waits for ever");
        assert_eq!(sweeps.ask(Pass::AfterDelete).start, Some(Pass::AfterDelete));
    }
}
