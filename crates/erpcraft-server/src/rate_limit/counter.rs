// SPDX-License-Identifier: AGPL-3.0-only
//! Rate-limit counters in Postgres (`api_rate_limits`), so every server counts the same
//! requests: fixed one-minute windows, one row per bucket and window, stepped by one statement
//! (`INSERT ... ON CONFLICT ... DO UPDATE SET hits = hits + 1 RETURNING`) on its own, outside any
//! write's transaction, so a refused or rolled-back request still counts. The window follows
//! the database's clock, not the server's, so servers with drifting clocks agree.

use std::net::IpAddr;

use axum::http::{HeaderMap, HeaderValue, header};
use erpcraft_auth::Principal;
use sqlx::postgres::PgPool;

use crate::config::RateLimits;

/// The length of a window, in seconds.
pub(crate) const WINDOW_SECS: i64 = 60;

/// Counts one request in the bucket's current window and returns the count, the window's start
/// and the database's time, both in whole seconds since the epoch.
const HIT: &str = "INSERT INTO api_rate_limits (bucket, window_start, hits) \
     VALUES ($1, to_timestamp((floor(extract(epoch FROM now()))::bigint / $2) * $2), 1) \
     ON CONFLICT (bucket, window_start) DO UPDATE SET hits = api_rate_limits.hits + 1 \
     RETURNING hits, \
               extract(epoch FROM window_start)::bigint, \
               floor(extract(epoch FROM now()))::bigint";

/// The limit headers of every rate-limited response (a browser on another origin reads them
/// through the CORS layer, `crate::edge::cors_layer`).
pub(crate) const LIMIT_HEADER: &str = "x-ratelimit-limit";
pub(crate) const REMAINING_HEADER: &str = "x-ratelimit-remaining";
pub(crate) const RESET_HEADER: &str = "x-ratelimit-reset";

/// What a request is counted against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bucket {
    /// A client address without valid credentials.
    Address(IpAddr),
    /// Every request of one principal.
    Principal(Principal),
    /// The writes of one principal.
    Writes(Principal),
}

impl Bucket {
    /// The row's key: the kind, then the address or the tenant and user.
    fn key(self) -> String {
        match self {
            Self::Address(address) => format!("address:{address}"),
            Self::Principal(who) => format!("principal:{}:{}", who.tenant_id.0, who.user_id.0),
            Self::Writes(who) => format!("write:{}:{}", who.tenant_id.0, who.user_id.0),
        }
    }

    /// The bucket's requests per window under `limits`.
    fn limit(self, limits: &RateLimits) -> u32 {
        match self {
            Self::Address(_) => limits.unauthenticated_per_minute,
            Self::Principal(_) => limits.authenticated_per_minute,
            Self::Writes(_) => limits.writes_per_minute,
        }
    }
}

/// A bucket's state after one request was counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RateStatus {
    /// Requests allowed in the window.
    pub(crate) limit: u32,
    /// Requests counted in the window, this one included.
    pub(crate) hits: u64,
    /// Seconds until the window ends.
    pub(crate) reset_secs: u64,
}

impl RateStatus {
    /// `true` if this request is within the limit.
    pub(crate) fn allowed(&self) -> bool {
        self.hits <= u64::from(self.limit)
    }

    /// Requests left in the window.
    pub(crate) fn remaining(&self) -> u64 {
        u64::from(self.limit).saturating_sub(self.hits)
    }

    /// The tighter of two statuses: the one with fewer requests left.
    pub(crate) fn tighter(self, other: Self) -> Self {
        if other.remaining() < self.remaining() || !other.allowed() { other } else { self }
    }

    /// Writes the `X-RateLimit-*` headers, and `Retry-After` when over the limit.
    pub(crate) fn write_headers(&self, headers: &mut HeaderMap) {
        headers.insert(LIMIT_HEADER, HeaderValue::from(self.limit));
        headers.insert(REMAINING_HEADER, HeaderValue::from(self.remaining()));
        headers.insert(RESET_HEADER, HeaderValue::from(self.reset_secs));
        if !self.allowed() {
            headers.insert(header::RETRY_AFTER, HeaderValue::from(self.reset_secs));
        }
    }
}

/// Counts one request in `bucket`.
///
/// # Errors
/// The database's error.
pub(crate) async fn hit(
    pool: &PgPool,
    bucket: Bucket,
    limits: &RateLimits,
) -> Result<RateStatus, sqlx::Error> {
    let (hits, window_start, now): (i64, i64, i64) =
        sqlx::query_as(HIT).bind(bucket.key()).bind(WINDOW_SECS).fetch_one(pool).await?;
    let seconds_left = window_start.saturating_add(WINDOW_SECS).saturating_sub(now);
    Ok(status(bucket.limit(limits), hits, seconds_left))
}

/// The status from the row's count and the seconds left in its window (at least one).
fn status(limit: u32, hits: i64, seconds_left: i64) -> RateStatus {
    RateStatus {
        limit,
        hits: u64::try_from(hits).unwrap_or(0),
        reset_secs: u64::try_from(seconds_left).unwrap_or(0).max(1),
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use erpcraft_auth::{TenantId, UserId};

    use super::*;

    #[test]
    fn bucket_keys_name_their_kind_and_subject() {
        let who = Principal { tenant_id: TenantId(1), user_id: UserId(7) };
        let address = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
        assert_eq!(Bucket::Address(address).key(), "address:192.0.2.1");
        assert_eq!(Bucket::Principal(who).key(), "principal:1:7");
        assert_eq!(Bucket::Writes(who).key(), "write:1:7");
    }

    #[test]
    fn the_last_allowed_request_has_none_remaining_and_the_next_is_refused() {
        let last = status(3, 3, 42);
        assert!(last.allowed());
        assert_eq!((last.remaining(), last.reset_secs), (0, 42));
        let over = status(3, 4, 0);
        assert!(!over.allowed());
        assert_eq!((over.remaining(), over.reset_secs), (0, 1));
    }

    #[test]
    fn headers_carry_the_limit_and_retry_after_only_when_over() {
        let mut headers = HeaderMap::new();
        status(30, 2, 15).write_headers(&mut headers);
        assert_eq!(headers.get(LIMIT_HEADER).unwrap(), "30");
        assert_eq!(headers.get(REMAINING_HEADER).unwrap(), "28");
        assert_eq!(headers.get(RESET_HEADER).unwrap(), "15");
        assert!(headers.get(header::RETRY_AFTER).is_none());
        status(30, 31, 15).write_headers(&mut headers);
        assert_eq!(headers.get(header::RETRY_AFTER).unwrap(), "15");
    }

    #[test]
    fn the_tighter_status_is_the_one_with_less_left() {
        let all = status(600, 10, 30);
        let writes = status(30, 29, 30);
        assert_eq!(all.tighter(writes), writes);
        assert_eq!(writes.tighter(all), writes);
    }
}
