// SPDX-License-Identifier: AGPL-3.0-only
//! Why a page, or the run facts, could not be used: it did not have the shape the wrapper
//! expects. The build stops, so a page is never left half-wrapped.

/// What was wrong with a page or with `reports/results.json`.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WrapError {
    /// A part every page of its kind has is not there.
    #[error("it has no {0}")]
    Missing(&'static str),
    /// The page already has ERPCraft's header.
    #[error("it is already wrapped")]
    AlreadyWrapped,
    /// A character reference in a title that the wrapper cannot turn into its character.
    #[error("its title has the character reference `&{0}`, which the wrapper does not know")]
    Reference(String),
    /// The run facts are not JSON.
    #[error("it is not JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The run facts are JSON of another shape than `reports/collect-results.py` writes.
    #[error("{0}")]
    Facts(&'static str),
}
