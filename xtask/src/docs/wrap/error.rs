// SPDX-License-Identifier: AGPL-3.0-only
//! Why a page, or the run facts, could not be used: it did not have the shape the record writer
//! expects. The build stops before the site is built from a part of the pages.

/// What was wrong with a page or with `reports/results.json`.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WrapError {
    /// A part every page of its kind has is not there.
    #[error("it has no {0}")]
    Missing(&'static str),
    /// A character reference in a title that the record writer cannot turn into its character.
    #[error("its title has the character reference `&{0}`, which xtask does not know")]
    Reference(String),
    /// The run facts are not JSON.
    #[error("it is not JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The run facts are JSON of another shape than `reports/collect-results.py` writes.
    #[error("{0}")]
    Facts(&'static str),
}
