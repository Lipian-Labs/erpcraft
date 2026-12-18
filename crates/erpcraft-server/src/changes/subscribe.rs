// SPDX-License-Identifier: AGPL-3.0-only
//! Starting a subscription: the id must be new on the connection and within
//! [`MAX_SUBSCRIPTIONS`], the path a record type's route path, a list's filters fields it may
//! filter on (`super::filter`), `after` a cursor of this feed, and the user allowed to read what
//! they watch. A refusal answers `error` naming the
//! subscription; the connection stays open.
//!
//! The subscription then starts from `after`, or from the feed's current position, and is
//! answered `subscribed` with that cursor. With `after`, the released events after it are sent
//! first, from the audit log (`super::deliver`), before live events, with no gap and none
//! twice.

use std::collections::BTreeMap;
use std::time::Duration;

use erpcraft_api::{ApiError, FeedCursor, MAX_SUBSCRIPTIONS, ServerMessage, Target};
use erpcraft_auth::Principal;
use erpcraft_core::permissions::Refusal;
use erpcraft_records::RecordError;

use super::access::{SubscribeAnswer, may_subscribe};
use super::cursor::Position;
use super::protocol::{
    bad_cursor, bad_filter, duplicate_subscription, not_ready, single_list, single_record,
    subscription_error, too_many_subscriptions, unauthenticated,
};
use super::session::{Freshness, Session, Step, Subscription};
use super::targets::{FeedRoutes, Unwatchable, Watch};
use crate::respond::{ServerError, api_error};

/// How long a subscription without `after` waits for the feed's first position (the database
/// away since the server started).
const POSITION_WAIT: Duration = Duration::from_secs(5);

/// A subscription that passed the checks that need no database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Checked {
    /// What it watches.
    pub(super) watch: Watch,
    /// Where it resumes, if it named a place.
    pub(super) after: Option<Position>,
}

/// Checks a subscription against the connection's others and the feed's routes.
///
/// # Errors
/// The error the client is told.
pub(super) fn check(
    (id, target, after): (u32, &Target, Option<&FeedCursor>),
    subscriptions: &BTreeMap<u32, Subscription>,
    routes: &FeedRoutes,
) -> Result<Checked, ApiError> {
    if subscriptions.contains_key(&id) {
        return Err(duplicate_subscription());
    }
    if subscriptions.len() >= MAX_SUBSCRIPTIONS {
        return Err(too_many_subscriptions());
    }
    let watch = routes.resolve(target).map_err(|refusal| match refusal {
        Unwatchable::UnknownPath => {
            let unknown = RecordError::UnknownRecordType(target.path().to_owned());
            api_error(&ServerError::Records(unknown))
        }
        Unwatchable::SingleRecord => single_record(),
        Unwatchable::SingleList => single_list(),
        Unwatchable::BadFilter(bad) => bad_filter(bad),
    })?;
    let after = after.map(|cursor| Position::parse(cursor).ok_or_else(bad_cursor)).transpose()?;
    Ok(Checked { watch, after })
}

impl Session {
    /// Handles `subscribe`.
    pub(super) async fn on_subscribe(
        &mut self,
        id: u32,
        (target, after): (Target, Option<FeedCursor>),
    ) -> Step {
        // The token first (when its check is due): a revoked one learns nothing, not even
        // whether the record exists. The client keeps its cursor and subscribes again after a
        // renewed `auth`.
        match self.freshness().await? {
            Freshness::Valid => {}
            Freshness::Lapsed => return self.send(&subscription_error(id, unauthenticated())),
            Freshness::Failed(error) => {
                return self.send(&subscription_error(id, api_error(&error)));
            }
        }
        let Some(principal) = self.live_principal() else {
            return self.send(&subscription_error(id, unauthenticated()));
        };
        let checked = check((id, &target, after.as_ref()), &self.subscriptions, self.feed.routes());
        let Checked { watch, after } = match checked {
            Ok(checked) => checked,
            Err(error) => return self.send(&subscription_error(id, error)),
        };
        if let Some(refusal) = self.refusal(principal, &watch).await {
            return self.send(&subscription_error(id, refusal));
        }
        let start = match after {
            Some(after) => after,
            None => match self.feed.position(POSITION_WAIT).await {
                Some(position) => position,
                None => return self.send(&subscription_error(id, not_ready())),
            },
        };
        self.subscriptions.insert(id, Subscription { watch, cursor: start });
        self.send(&ServerMessage::Subscribed { id, cursor: start.cursor() })?;
        if after.is_some() { self.catch_up(id).await } else { Ok(()) }
    }

    /// Why `principal` may not watch `watch`, as the client is told; `None` if they may. A
    /// refused record type reads as the record routes' `FORBIDDEN`, a refused record exactly as
    /// a missing one.
    async fn refusal(&self, principal: Principal, watch: &Watch) -> Option<ApiError> {
        match may_subscribe(&self.state, principal, watch).await {
            Ok(SubscribeAnswer::Allowed) => None,
            Ok(SubscribeAnswer::Forbidden) => {
                let refused = ServerError::Records(RecordError::Refused(Refusal::NoRule));
                Some(api_error(&refused))
            }
            Ok(SubscribeAnswer::Missing) => {
                Some(api_error(&ServerError::Hidden(RecordError::NotFound)))
            }
            Err(error) => {
                self.log_failure("a change-feed subscription could not be checked", &error);
                Some(api_error(&error.for_client()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_api::ErrorCode;

    use super::*;

    fn routes() -> FeedRoutes {
        FeedRoutes::build(&erpcraft_core::platform_schema().unwrap()).unwrap()
    }

    fn companies() -> Target {
        Target::RecordType { path: "companies".to_owned() }
    }

    fn held(count: u32) -> BTreeMap<u32, Subscription> {
        let watch = routes().resolve(&companies()).unwrap();
        (0..count)
            .map(|id| (id, Subscription { watch: watch.clone(), cursor: Position::START }))
            .collect()
    }

    fn code(result: Result<Checked, ApiError>) -> ErrorCode {
        result.unwrap_err().code
    }

    #[test]
    fn a_new_id_on_a_known_path_with_a_good_cursor_passes() {
        let cursor = FeedCursor("12.34".to_owned());
        let checked = check((5, &companies(), Some(&cursor)), &held(2), &routes()).unwrap();
        assert_eq!(checked.watch.record_type, "company");
        assert_eq!(checked.after, Some(Position { txid: 12, id: 34 }));
        let from_now = check((5, &companies(), None), &held(0), &routes()).unwrap();
        assert_eq!(from_now.after, None);
    }

    #[test]
    fn a_duplicate_id_and_one_too_many_are_bad_requests() {
        assert_eq!(
            code(check((1, &companies(), None), &held(2), &routes())),
            ErrorCode::BadRequest
        );
        let full = held(u32::try_from(MAX_SUBSCRIPTIONS).unwrap());
        let next = u32::try_from(MAX_SUBSCRIPTIONS).unwrap();
        assert_eq!(
            code(check((next, &companies(), None), &full, &routes())),
            ErrorCode::BadRequest
        );
    }

    #[test]
    fn a_list_of_a_single_record_type_and_a_bad_filter_are_bad_requests() {
        let settings = Target::List { path: "tenant-settings".to_owned(), filters: Vec::new() };
        assert_eq!(code(check((1, &settings, None), &held(0), &routes())), ErrorCode::BadRequest);
        let filters = vec![erpcraft_api::FieldFilter::eq("no_such_field", "x")];
        let list = Target::List { path: "companies".to_owned(), filters };
        let refused = check((1, &list, None), &held(0), &routes()).unwrap_err();
        assert_eq!(refused.code, ErrorCode::BadRequest);
        assert!(refused.message.contains("field"), "{}", refused.message);
    }

    #[test]
    fn an_unknown_path_is_not_found_and_a_bad_cursor_a_bad_request() {
        let unknown = Target::RecordType { path: "no-such-things".to_owned() };
        assert_eq!(code(check((1, &unknown, None), &held(0), &routes())), ErrorCode::NotFound);
        let cursor = FeedCursor("12".to_owned());
        let bad = check((1, &companies(), Some(&cursor)), &held(0), &routes());
        assert_eq!(code(bad), ErrorCode::BadRequest);
    }
}
