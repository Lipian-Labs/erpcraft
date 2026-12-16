// SPDX-License-Identifier: AGPL-3.0-only
//! [`DirectoryGate`]: at most [`MAX_DIRECTORY_REQUESTS`] sign-ins and as many refreshes ask a
//! directory at a time on this server. Each has places of its own, so a flood of sign-ins, which
//! anybody may send, cannot keep an open session from being checked. A request
//! over that is refused at once rather than queued: each one may take up to 15 seconds
//! (erpcraft-directory's limit), so a queue would only make every sign-in slow, and a flood of
//! guesses must not tie up the server's connections or the directory's.

use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::failure::DirectoryFailure;

/// The most sign-ins, and the most refreshes, this server asks directories about at a time.
pub(crate) const MAX_DIRECTORY_REQUESTS: usize = 32;

/// The places for directory requests; cheap to clone, shared by the whole server.
#[derive(Clone)]
pub(crate) struct DirectoryGate {
    sign_ins: Arc<Semaphore>,
    refreshes: Arc<Semaphore>,
}

impl DirectoryGate {
    /// A gate with [`MAX_DIRECTORY_REQUESTS`] places for each.
    pub(crate) fn new() -> Self {
        let places = || Arc::new(Semaphore::new(MAX_DIRECTORY_REQUESTS));
        Self { sign_ins: places(), refreshes: places() }
    }

    /// A place for a sign-in, held until the permit is dropped.
    ///
    /// # Errors
    /// [`DirectoryFailure::Busy`] when every place is taken.
    pub(super) fn sign_in(&self) -> Result<OwnedSemaphorePermit, DirectoryFailure> {
        enter(&self.sign_ins)
    }

    /// A place for a refresh, held until the permit is dropped.
    ///
    /// # Errors
    /// [`DirectoryFailure::Busy`] when every place is taken.
    pub(super) fn refresh(&self) -> Result<OwnedSemaphorePermit, DirectoryFailure> {
        enter(&self.refreshes)
    }
}

fn enter(places: &Arc<Semaphore>) -> Result<OwnedSemaphorePermit, DirectoryFailure> {
    Arc::clone(places).try_acquire_owned().map_err(|_| DirectoryFailure::Busy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_request_more_than_the_places_is_refused_at_once_and_a_freed_place_is_taken() {
        let gate = DirectoryGate::new();
        let held: Vec<_> = (0..MAX_DIRECTORY_REQUESTS).map(|_| gate.sign_in().unwrap()).collect();
        assert!(matches!(gate.sign_in(), Err(DirectoryFailure::Busy)));
        drop(held);
        assert!(gate.sign_in().is_ok());
    }

    #[test]
    fn sign_ins_take_no_place_from_refreshes() {
        let gate = DirectoryGate::new();
        let _held: Vec<_> = (0..MAX_DIRECTORY_REQUESTS).map(|_| gate.sign_in().unwrap()).collect();
        let held: Vec<_> = (0..MAX_DIRECTORY_REQUESTS).map(|_| gate.refresh().unwrap()).collect();
        assert!(matches!(gate.refresh(), Err(DirectoryFailure::Busy)));
        drop(held);
        assert!(gate.refresh().is_ok());
    }
}
