// SPDX-License-Identifier: AGPL-3.0-only
//! Sending events: live rows from the reader, and catching a subscription up from the audit log
//! (after `after`, after the receiver fell behind, after a lapsed token was renewed).
//!
//! - Each subscription keeps the last position it dealt with; a row at or before it is never
//!   sent to it again, which is what makes a catch-up and the live rows meet with no duplicate.
//!   A row is dealt with whether it was sent or refused.
//! - A live row is checked once per connection, not once per subscription: the token (if its
//!   last check is old), then whether the user may read the record now (with its values when a
//!   list subscription wants them). Each subscription then decides on that answer
//!   (`super::filter::verdict`): sent, sent with `left`, or not sent.
//! - A catch-up checks the token (when due) before it sends anything, and again before each
//!   row it replays; a lapsed token stops it with the cursor where it got to, and a renewed
//!   `auth` resumes from there.
//! - A catch-up reads at most the catch-up limit plus one rows of the subscription's tenant,
//!   record type and record; more than the limit, or an `after` beyond the feed, answers
//!   `reset` with the current position instead. The rows are counted before any is checked, so
//!   a subscriber restricted by user permissions or a list's filters can learn that more than
//!   the limit of its record type's rows changed in its tenant since its cursor (not which, nor
//!   how many): accepted (#49), since counting only the rows it may see would mean reading and
//!   checking an unbounded number of rows, and it may read the record type already.
//! - A check or read that fails ends the subscriptions it was for with an `error` naming
//!   each; the client subscribes again from its last cursor and misses nothing.

use std::sync::Arc;

use erpcraft_api::{Change, ServerMessage};
use erpcraft_auth::Principal;
use tokio::sync::broadcast::error::RecvError;

use super::access::{Needs, Sight, sight};
use super::cursor::Position;
use super::error::FeedError;
use super::filter::verdict;
use super::protocol::{Ending, subscription_error};
use super::row::{FeedRow, RawRow, parse_row, position_of};
use super::session::{Freshness, Session, Step};
use super::source::{OneTenant, frontier, released_for_tenant};
use super::targets::Watch;
use crate::respond::{ServerError, api_error};

/// What a catch-up found in the audit log.
enum Missed {
    /// The rows to replay, all of them.
    Rows(Vec<RawRow>),
    /// Too many, or `after` beyond the feed: start again from this position.
    Reset(Position),
}

/// The event of `row` for subscription `id`, which watches `watch`, with `left` as decided.
fn event(id: u32, watch: &Watch, (row, left): (&FeedRow, bool)) -> ServerMessage {
    ServerMessage::Event {
        subscription: id,
        cursor: row.position.cursor(),
        change: Change {
            path: watch.path.clone(),
            record_id: row.record_id,
            operation: row.operation,
            fields: row.fields.clone(),
            at: row.at.clone(),
            left,
        },
    }
}

impl Session {
    /// Handles what the reader's receiver gave.
    pub(crate) async fn on_received(&mut self, received: Result<Arc<FeedRow>, RecvError>) -> Step {
        match received {
            Ok(row) => self.on_row(&row).await,
            Err(RecvError::Lagged(missed)) => {
                tracing::debug!(
                    request_id = self.request_id.as_str(),
                    missed,
                    "change feed lagged"
                );
                self.on_lag().await
            }
            Err(RecvError::Closed) => Err(Ending::Shutdown),
        }
    }

    /// The ids of the subscriptions `row` is new to, for a live session's tenant.
    fn matching(&self, row: &FeedRow) -> Vec<u32> {
        let Some(principal) = self.live_principal() else { return Vec::new() };
        let tenant = principal.tenant_id.0;
        self.subscriptions
            .iter()
            .filter(|(_, held)| row.position > held.cursor && held.watch.matches(tenant, row))
            .map(|(id, _)| *id)
            .collect()
    }

    /// What checking a row for subscriptions `ids` needs; `None` when there are none.
    fn needs(&self, ids: &[u32]) -> Option<Needs> {
        let first = ids.first().and_then(|id| self.subscriptions.get(id))?;
        let values = ids
            .iter()
            .filter_map(|id| self.subscriptions.get(id))
            .any(|held| !held.watch.filters.is_empty());
        Some(Needs { single: first.watch.single, values })
    }

    async fn on_row(&mut self, row: &FeedRow) -> Step {
        let ids = self.matching(row);
        let Some(needs) = self.needs(&ids) else { return Ok(()) };
        let Some(principal) = self.fresh_for(&ids).await? else { return Ok(()) };
        match sight(&self.state, principal, (row, needs)).await {
            Ok(seen) => self.deal_with(row, (&ids, &seen)),
            Err(error) => {
                self.log_failure("a change-feed event could not be checked", &error);
                self.end_subscriptions(&ids, &error.for_client())
            }
        }
    }

    /// The principal, once its token is checked again if the check is due, before anything is
    /// sent to subscriptions `ids`. `None` when nothing may be sent: the session is lapsed (the
    /// cursors stay, so a renewed `auth` resumes from them) or the check failed (`ids` are
    /// ended, the client told why).
    async fn fresh_for(&mut self, ids: &[u32]) -> Result<Option<Principal>, Ending> {
        match self.freshness().await? {
            Freshness::Valid => Ok(self.live_principal()),
            Freshness::Lapsed => Ok(None),
            Freshness::Failed(error) => {
                self.end_subscriptions(ids, &error)?;
                Ok(None)
            }
        }
    }

    /// Moves subscriptions `ids` past `row`, and sends it to each that its verdict on `seen`
    /// says.
    fn deal_with(&mut self, row: &FeedRow, (ids, seen): (&[u32], &Sight)) -> Step {
        for id in ids {
            let message = match self.subscriptions.get_mut(id) {
                Some(held) => {
                    held.cursor = row.position;
                    let left = verdict(&held.watch.filters, row, seen);
                    left.map(|left| event(*id, &held.watch, (row, left)))
                }
                None => None,
            };
            if let Some(message) = message {
                self.send(&message)?;
            }
        }
        Ok(())
    }

    /// Ends subscriptions `ids`, telling the client `error` for each.
    fn end_subscriptions(&mut self, ids: &[u32], error: &ServerError) -> Step {
        let shown = api_error(error);
        for id in ids {
            if self.subscriptions.remove(id).is_some() {
                self.send(&subscription_error(*id, shown.clone()))?;
            }
        }
        Ok(())
    }

    /// After the receiver fell behind: every subscription catches up from its own cursor.
    async fn on_lag(&mut self) -> Step {
        // Waiting or lapsed: nothing was due; a renewed sign-in catches up anyway. Live: each
        // catch-up checks the token itself.
        if self.live_principal().is_none() { Ok(()) } else { self.recover_all().await }
    }

    /// Catches every subscription up from its own cursor.
    pub(super) async fn recover_all(&mut self) -> Step {
        let ids: Vec<u32> = self.subscriptions.keys().copied().collect();
        for id in ids {
            self.catch_up(id).await?;
        }
        Ok(())
    }

    /// Catches subscription `id` up from its cursor, from the audit log. The token is checked
    /// first (when due), so a revoked one is sent nothing, not even a reset; and again before
    /// each replayed row.
    pub(super) async fn catch_up(&mut self, id: u32) -> Step {
        if !self.subscriptions.contains_key(&id) {
            return Ok(());
        }
        let Some(principal) = self.fresh_for(&[id]).await? else { return Ok(()) };
        let Some(held) = self.subscriptions.get(&id) else { return Ok(()) };
        let (watch, after) = (held.watch.clone(), held.cursor);
        let slice = OneTenant {
            tenant: principal.tenant_id,
            after,
            record_type: &watch.record_type,
            record_id: watch.record_id,
            limit: self.state.config().change_feed.catch_up_limit.saturating_add(1),
        };
        match self.read_missed(slice).await {
            Ok(Missed::Rows(rows)) => self.replay(id, &watch, rows).await,
            Ok(Missed::Reset(position)) => {
                if let Some(held) = self.subscriptions.get_mut(&id) {
                    held.cursor = position;
                }
                self.send(&ServerMessage::Reset { subscription: id, cursor: position.cursor() })
            }
            Err(error) => {
                self.log_failure("a change-feed catch-up could not be read", &error);
                self.end_subscriptions(&[id], &error.for_client())
            }
        }
    }

    /// The rows `slice` names, or a reset when there are too many or `after` is beyond the
    /// feed.
    async fn read_missed(&self, slice: OneTenant<'_>) -> Result<Missed, FeedError> {
        let pool = self.state.pool();
        // Every tenant's frontier, on the pool with no tenant set; the rows in a transaction
        // for the subscription's tenant.
        let newest = frontier(pool).await.map_err(FeedError::Database)?;
        if slice.after > newest {
            return Ok(Missed::Reset(newest));
        }
        let rows = released_for_tenant(pool, slice).await.map_err(FeedError::Database)?;
        let limit = self.state.config().change_feed.catch_up_limit;
        if rows.len() > usize::try_from(limit).unwrap_or(usize::MAX) {
            let last = rows.last().map_or(newest, position_of);
            return Ok(Missed::Reset(newest.max(last)));
        }
        Ok(Missed::Rows(rows))
    }

    /// Sends the rows a catch-up found to subscription `id`, each checked as a live row is: the
    /// token too, so a long replay is cut short once the token lapses, its cursor left at the
    /// last row dealt with.
    async fn replay(&mut self, id: u32, watch: &Watch, rows: Vec<RawRow>) -> Step {
        let needs = Needs { single: watch.single, values: !watch.filters.is_empty() };
        for raw in rows {
            let Some(principal) = self.fresh_for(&[id]).await? else { return Ok(()) };
            let position = position_of(&raw);
            let row = match parse_row(raw) {
                Ok(row) => row,
                Err(error) => {
                    self.log_failure("an audit row could not be read; skipped", &error);
                    self.step_past(id, position);
                    continue;
                }
            };
            match sight(&self.state, principal, (&row, needs)).await {
                Ok(seen) => self.deal_with(&row, (&[id], &seen))?,
                Err(error) => {
                    self.log_failure("a change-feed event could not be checked", &error);
                    return self.end_subscriptions(&[id], &error.for_client());
                }
            }
        }
        Ok(())
    }

    /// Moves subscription `id` past `position` without sending anything.
    fn step_past(&mut self, id: u32, position: Position) {
        if let Some(held) = self.subscriptions.get_mut(&id) {
            held.cursor = held.cursor.max(position);
        }
    }
}
