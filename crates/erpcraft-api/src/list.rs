// SPDX-License-Identifier: AGPL-3.0-only
//! A list's query string.

use serde::{Deserialize, Serialize};

/// Records in a page when the query names no limit.
pub const DEFAULT_LIMIT: u32 = 20;

/// The most records one page holds; a larger `limit` is refused, not cut down.
pub const MAX_LIMIT: u32 = 100;

/// The query of a list: `?cursor=…&limit=…`, both optional. Records come in id order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListQuery {
    /// Where the page starts: `meta.cursor` of the page before. Opaque to the client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// How many records at most, from 1 to [`MAX_LIMIT`]; [`DEFAULT_LIMIT`] when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}
