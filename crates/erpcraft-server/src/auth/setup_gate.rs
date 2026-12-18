// SPDX-License-Identifier: AGPL-3.0-only
//! A tenant's rule that requires two-factor sign-in, held at the one place a caller is
//! established: a person it covers whose factor is off may use their session for the routes of
//! [`OPEN_UNTIL_SET_UP`] and nothing else, refused as `SECOND_FACTOR_SETUP_REQUIRED` (403).
//!
//! - erpcraft-auth says whether the rule leaves the session good only for turning the factor on
//!   (`AuthenticatedSession::must_set_up_second_factor`), read with the token on every request,
//!   so a session older than the rule is held to it as well. API keys are never held to it.
//! - [`OPEN_UNTIL_SET_UP`] is the whole list of routes behind the record gate that stay open: the
//!   five routes of the person's own factor. Signing out and refreshing the token are not behind
//!   that gate (`crate::auth::auth_routes`, under the address gate alone) and need no exemption;
//!   there is no who-am-I route.
//! - A route is known by the path pattern axum matched ([`MatchedPath`]), never by the path as
//!   sent; a request without one is held to the rule (closed by default). The change feed has
//!   no route here: it is held to the rule whatever it asks.

use axum::extract::MatchedPath;
use axum::http::Extensions;
use erpcraft_api::{
    TWO_FACTOR_CONFIRM_PATH, TWO_FACTOR_DISABLE_PATH, TWO_FACTOR_PATH,
    TWO_FACTOR_RECOVERY_CODES_PATH, TWO_FACTOR_SETUP_PATH,
};

/// The routes a person whose organisation requires two-factor sign-in may ask while theirs is
/// off: the status, setting up, confirming, new recovery codes and turning it off (which
/// erpcraft-auth refuses while the rule covers them, with its own `409`).
pub(crate) const OPEN_UNTIL_SET_UP: [&str; 5] = [
    TWO_FACTOR_PATH,
    TWO_FACTOR_SETUP_PATH,
    TWO_FACTOR_CONFIRM_PATH,
    TWO_FACTOR_RECOVERY_CODES_PATH,
    TWO_FACTOR_DISABLE_PATH,
];

/// Whether a request is for a route that stays open until the factor is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    /// One of [`OPEN_UNTIL_SET_UP`].
    OpenUntilSetUp,
    /// Any other route, the change feed, or a request whose route is not known.
    HeldToTheRule,
}

impl Route {
    /// The route of a request with these `extensions`, by the path pattern axum matched.
    pub(crate) fn of(extensions: &Extensions) -> Self {
        let matched = extensions.get::<MatchedPath>().map(MatchedPath::as_str);
        Self::of_pattern(matched)
    }

    /// The route of the path pattern `matched`, if one was matched.
    fn of_pattern(matched: Option<&str>) -> Self {
        match matched {
            Some(pattern) if OPEN_UNTIL_SET_UP.contains(&pattern) => Self::OpenUntilSetUp,
            _ => Self::HeldToTheRule,
        }
    }
}

/// Whether a session the rule leaves good only for turning the factor on (`must_set_up`) may ask
/// for `route`.
pub(crate) const fn admits(must_set_up: bool, route: Route) -> bool {
    !must_set_up || matches!(route, Route::OpenUntilSetUp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_five_two_factor_routes_stay_open() {
        let open = [
            "/api/v1/two-factor",
            "/api/v1/two-factor/setup",
            "/api/v1/two-factor/confirm",
            "/api/v1/two-factor/recovery-codes",
            "/api/v1/two-factor/disable",
        ];
        assert_eq!(OPEN_UNTIL_SET_UP, open);
        for pattern in open {
            assert_eq!(Route::of_pattern(Some(pattern)), Route::OpenUntilSetUp, "{pattern}");
        }
    }

    #[test]
    fn every_other_route_and_an_unknown_one_are_held_to_the_rule() {
        let held = [
            Some("/api/v1/users"),
            Some("/api/v1/resource/{doctype}"),
            Some("/api/v1/two-factor/"),
            Some("/API/V1/TWO-FACTOR"),
            Some(""),
            None,
        ];
        for matched in held {
            assert_eq!(Route::of_pattern(matched), Route::HeldToTheRule, "{matched:?}");
        }
        assert_eq!(Route::of(&Extensions::new()), Route::HeldToTheRule);
    }

    #[test]
    fn a_session_held_to_the_rule_is_admitted_only_to_the_open_routes() {
        let cases = [
            (false, Route::HeldToTheRule, true),
            (false, Route::OpenUntilSetUp, true),
            (true, Route::OpenUntilSetUp, true),
            (true, Route::HeldToTheRule, false),
        ];
        for (must_set_up, route, admitted) in cases {
            assert_eq!(admits(must_set_up, route), admitted, "{must_set_up} {route:?}");
        }
    }
}
