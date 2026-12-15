// SPDX-License-Identifier: AGPL-3.0-only
//! [`DirectoryGate`]: at most [`MAX_DIRECTORY_REQUESTS`] directory requests at a time on this
//! server. A request over that is refused at once rather than queued: each one may take up to
//! 15 seconds (erpcraft-directory's limit), so a queue would only make every sign-in slow, and a
//! flood of guesses must not tie up the server's connections or the directory's.

use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::failure::DirectoryFailure;

/// The most directory requests (sign-ins and refreshes) this server makes at a time.
pub(crate) const MAX_DIRECTORY_REQUESTS: usize = 32;

/// The places for directory requests; cheap to clone, shared by the whole server.
#[derive(Clone)]
pub(crate) struct DirectoryGate(Arc<Semaphore>);

impl DirectoryGate {
    /// A gate with [`MAX_DIRECTORY_REQUESTS`] places.
    pub(crate) fn new() -> Self {
        Self(Arc::new(Semaphore::new(MAX_DIRECTORY_REQUESTS)))
    }

    /// A place, held until the permit is dropped.
    ///
    /// # Errors
    /// [`DirectoryFailure::Busy`] when every place is taken.
    pub(super) fn enter(&self) -> Result<OwnedSemaphorePermit, DirectoryFailure> {
        Arc::clone(&self.0).try_acquire_owned().map_err(|_| DirectoryFailure::Busy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_request_more_than_the_places_is_refused_at_once_and_a_freed_place_is_taken() {
        let gate = DirectoryGate::new();
        let held: Vec<_> = (0..MAX_DIRECTORY_REQUESTS).map(|_| gate.enter().unwrap()).collect();
        assert!(matches!(gate.enter(), Err(DirectoryFailure::Busy)));
        drop(held);
        assert!(gate.enter().is_ok());
    }
}
