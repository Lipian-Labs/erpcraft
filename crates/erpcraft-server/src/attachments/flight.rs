// SPDX-License-Identifier: AGPL-3.0-only
//! [`Sweeps`]: which attachment sweeps of this server are running or owed, as a small pure state
//! the server keeps in a `watch` channel (`super::sweep`).
//!
//! - **The sweep after a delete is single-flight.** At most one runs at a time. A delete that
//!   commits while it runs only marks it to go again ([`Sweeps::request`] says not to start
//!   another), and the running task makes one more pass when it ends ([`Sweeps::finish_pass`]),
//!   so what the later delete queued does not wait for the periodic job. However many deletes
//!   commit meanwhile, one more pass follows, which covers them all: a pass reads the queue when
//!   it starts.
//! - **Other sweeps** (`AppState::run_cleanup_once`) are counted, each on a task of its own.
//! - **Settled** means no sweep running and none owed: what `AppState::attachment_sweeps_settled`
//!   waits for.

/// The sweeps of this server, running or owed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sweeps {
    /// The sweep after a delete is running.
    running: bool,
    /// A delete committed while it ran: it makes one more pass.
    again: bool,
    /// Other sweeps running, each on a task of its own.
    others: usize,
}

impl Sweeps {
    /// A delete committed. `true` when no sweep after a delete is running and the caller must
    /// start one (it now counts as running); `false` when one is, and is marked to go again.
    pub(crate) fn request(&mut self) -> bool {
        if self.running {
            self.again = true;
            false
        } else {
            self.running = true;
            true
        }
    }

    /// The running sweep after a delete ended a pass. `true` when it must make another (a delete
    /// committed during the pass); `false` when it is done and no longer counts as running.
    pub(crate) fn finish_pass(&mut self) -> bool {
        if self.again {
            self.again = false;
            true
        } else {
            self.running = false;
            false
        }
    }

    /// The sweep after a delete ended without finishing its pass (its task panicked): it no
    /// longer counts as running, and a pass it owed is left to the periodic job.
    pub(crate) fn abandon(&mut self) {
        self.running = false;
        self.again = false;
    }

    /// One more other sweep running.
    pub(crate) fn begin_other(&mut self) {
        self.others = self.others.saturating_add(1);
    }

    /// One other sweep ended.
    pub(crate) fn end_other(&mut self) {
        self.others = self.others.saturating_sub(1);
    }

    /// No sweep running and none owed.
    pub(crate) fn settled(&self) -> bool {
        !self.running && !self.again && self.others == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_delete_starts_a_sweep_and_the_next_ones_only_mark_it() {
        let mut sweeps = Sweeps::default();
        assert!(sweeps.settled());
        assert!(sweeps.request(), "nothing running: start one");
        assert!(!sweeps.request(), "one running: mark it");
        assert!(!sweeps.request(), "still one running: still marked, nothing more");
        assert!(!sweeps.settled());
    }

    #[test]
    fn a_mark_makes_exactly_one_more_pass() {
        let mut sweeps = Sweeps::default();
        sweeps.request();
        sweeps.request();
        sweeps.request();
        assert!(sweeps.finish_pass(), "marked: one more pass");
        assert!(!sweeps.settled());
        assert!(!sweeps.finish_pass(), "no delete during it: done");
        assert!(sweeps.settled());
        assert!(sweeps.request(), "done: the next delete starts one again");
    }

    #[test]
    fn a_delete_during_the_extra_pass_marks_it_again() {
        let mut sweeps = Sweeps::default();
        sweeps.request();
        sweeps.request();
        assert!(sweeps.finish_pass());
        assert!(!sweeps.request());
        assert!(sweeps.finish_pass());
        assert!(!sweeps.finish_pass());
        assert!(sweeps.settled());
    }

    #[test]
    fn an_abandoned_sweep_settles_and_lets_the_next_delete_start_one() {
        let mut sweeps = Sweeps::default();
        sweeps.request();
        sweeps.request();
        sweeps.abandon();
        assert!(sweeps.settled());
        assert!(sweeps.request());
    }

    #[test]
    fn other_sweeps_keep_it_unsettled_until_each_ends() {
        let mut sweeps = Sweeps::default();
        sweeps.begin_other();
        sweeps.begin_other();
        sweeps.end_other();
        assert!(!sweeps.settled());
        assert!(sweeps.request(), "other sweeps do not hold back the one after a delete");
        assert!(!sweeps.finish_pass());
        sweeps.end_other();
        assert!(sweeps.settled());
    }
}
