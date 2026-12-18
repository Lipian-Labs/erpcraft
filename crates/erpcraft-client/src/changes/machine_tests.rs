// SPDX-License-Identifier: AGPL-3.0-only
//! The state machine's tests: messages in, frames and deliveries out, with no socket.

use std::collections::BTreeSet;

use erpcraft_api::{Change, Operation};

use super::*;
use crate::credentials::Bearer;

/// What the machine did.
#[derive(Debug, Default)]
struct Record {
    sent: Vec<ClientMessage>,
    delivered: Vec<(Key, FeedEvent)>,
    ended: Vec<(Key, Option<ClientError>)>,
    /// Subscriptions whose buffer is full.
    full: BTreeSet<Key>,
}

impl Effects for Record {
    fn send(&mut self, message: ClientMessage) {
        self.sent.push(message);
    }

    fn deliver(&mut self, key: Key, event: FeedEvent) -> bool {
        if self.full.contains(&key) {
            return false;
        }
        self.delivered.push((key, event));
        true
    }

    fn end(&mut self, key: Key, error: Option<ClientError>) {
        self.ended.push((key, error));
    }
}

const LINEAGE: u64 = 7;

fn origin() -> Origin {
    Origin { lineage: LINEAGE, tenant: "acme".to_owned() }
}

/// Session credentials of the feed's lineage at `generation`, with token `token`.
fn session_auth(generation: u64, token: &str) -> Option<FeedAuth> {
    let bearer = Bearer { tenant: "acme".to_owned(), token: token.to_owned() };
    Some(FeedAuth { bearer, stamp: Stamp { generation, lineage: LINEAGE }, is_session: true })
}

fn auth_message(token: &str) -> ClientMessage {
    ClientMessage::Auth { tenant: "acme".to_owned(), token: token.to_owned() }
}

fn companies() -> Target {
    Target::RecordType { path: "companies".to_owned() }
}

fn subscribe_message(id: u32, after: Option<&str>) -> ClientMessage {
    let after = after.map(|cursor| FeedCursor(cursor.to_owned()));
    ClientMessage::Subscribe { id, target: companies(), after }
}

fn change(record_id: i64) -> Change {
    Change {
        path: "companies".to_owned(),
        record_id,
        operation: Operation::Change,
        fields: vec!["abbr".to_owned()],
        at: "2026-12-11T10:00:00Z".to_owned(),
        left: false,
    }
}

fn event(subscription: u32, cursor: &str, record_id: i64) -> ServerMessage {
    let cursor = FeedCursor(cursor.to_owned());
    ServerMessage::Event { subscription, cursor, change: change(record_id) }
}

fn subscribed(id: u32, cursor: &str) -> ServerMessage {
    ServerMessage::Subscribed { id, cursor: FeedCursor(cursor.to_owned()) }
}

fn refusal(subscription: Option<u32>, code: ErrorCode) -> ServerMessage {
    ServerMessage::Error { subscription, error: ApiError::new(code, "Refused.") }
}

/// A machine connected, authenticated with `t1` and ready, its frames cleared.
fn ready(out: &mut Record) -> Machine {
    let mut machine = Machine::new(origin());
    machine.connected();
    assert!(matches!(machine.authenticate(session_auth(1, "t1"), out), AuthStep::Sent));
    machine.on_message(ServerMessage::Ready, out);
    assert!(machine.is_ready());
    out.sent.clear();
    machine
}

/// Drops the connection and brings up a new one with `t1`, ready; returns the frames sent on
/// the new one.
fn reconnect(machine: &mut Machine, out: &mut Record) -> Vec<ClientMessage> {
    out.sent.clear();
    machine.disconnected();
    assert!(!machine.is_ready());
    machine.connected();
    assert!(matches!(machine.authenticate(session_auth(1, "t1"), out), AuthStep::Sent));
    machine.on_message(ServerMessage::Ready, out);
    std::mem::take(&mut out.sent)
}

#[test]
fn the_handshake_sends_auth_first_and_subscriptions_once_ready() {
    let mut out = Record::default();
    let mut machine = Machine::new(origin());
    machine.subscribe(10, (companies(), None), &mut out);
    assert!(out.sent.is_empty(), "nothing is sent before a connection is ready");
    machine.connected();
    assert!(matches!(machine.authenticate(session_auth(1, "t1"), &mut out), AuthStep::Sent));
    assert_eq!(out.sent, [auth_message("t1")]);
    assert!(!machine.is_ready());
    machine.on_message(ServerMessage::Ready, &mut out);
    assert_eq!(out.sent, [auth_message("t1"), subscribe_message(1, None)]);
}

#[test]
fn a_subscription_added_when_ready_is_sent_at_once() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    machine.subscribe(11, (companies(), None), &mut out);
    assert_eq!(out.sent, [subscribe_message(1, None), subscribe_message(2, None)]);
}

#[test]
fn an_event_is_delivered_once_and_moves_the_cursor() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    machine.on_message(subscribed(1, "5.0"), &mut out);
    let directive = machine.on_message(event(1, "5.1", 3), &mut out);
    assert!(matches!(directive, Directive::Continue));
    assert_eq!(out.delivered, [(10, FeedEvent::Live), (10, FeedEvent::Changed(change(3)))]);
    // The cursor moved to 5.1: a reconnect resumes after it, under a fresh id.
    let frames = reconnect(&mut machine, &mut out);
    assert_eq!(frames, [auth_message("t1"), subscribe_message(2, Some("5.1"))]);
    assert_eq!(out.delivered.len(), 2, "the machine replays nothing of its own");
}

#[test]
fn live_is_delivered_at_the_first_subscribed_only() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    assert!(out.delivered.is_empty(), "not live before the server takes it");
    machine.on_message(subscribed(1, "5.0"), &mut out);
    assert_eq!(out.delivered, [(10, FeedEvent::Live)]);
    // After a reconnect the subscription resumes from 5.0, and is not announced again.
    let frames = reconnect(&mut machine, &mut out);
    assert_eq!(frames, [auth_message("t1"), subscribe_message(2, Some("5.0"))]);
    machine.on_message(subscribed(2, "5.0"), &mut out);
    assert_eq!(out.delivered, [(10, FeedEvent::Live)]);
}

#[test]
fn live_is_not_announced_again_after_a_pause() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    machine.on_message(subscribed(1, "5.0"), &mut out);
    out.full.insert(10);
    machine.on_message(event(1, "5.1", 3), &mut out);
    out.full.clear();
    machine.resume(10, &mut out);
    machine.on_message(subscribed(2, "5.0"), &mut out);
    machine.on_message(event(2, "5.1", 3), &mut out);
    assert_eq!(out.delivered, [(10, FeedEvent::Live), (10, FeedEvent::Changed(change(3)))]);
}

#[test]
fn a_full_buffer_at_the_first_subscribed_pauses_and_announces_on_resume() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    out.full.insert(10);
    machine.on_message(subscribed(1, "5.0"), &mut out);
    assert_eq!(out.sent, [subscribe_message(1, None), ClientMessage::Unsubscribe { id: 1 }]);
    out.full.clear();
    out.sent.clear();
    machine.resume(10, &mut out);
    // It resumes from the position the server gave, so nothing is missed meanwhile.
    assert_eq!(out.sent, [subscribe_message(2, Some("5.0"))]);
    machine.on_message(subscribed(2, "5.0"), &mut out);
    assert_eq!(out.delivered, [(10, FeedEvent::Live)]);
}

#[test]
fn a_reset_is_delivered_and_moves_the_cursor() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    let reset = ServerMessage::Reset { subscription: 1, cursor: FeedCursor("9.0".to_owned()) };
    machine.on_message(reset, &mut out);
    assert_eq!(out.delivered, [(10, FeedEvent::Reset)]);
    let frames = reconnect(&mut machine, &mut out);
    assert_eq!(frames, [auth_message("t1"), subscribe_message(2, Some("9.0"))]);
}

#[test]
fn a_reconnect_resubscribes_each_subscription_after_its_own_cursor() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    machine.subscribe(11, (companies(), None), &mut out);
    machine.subscribe(12, (companies(), None), &mut out);
    machine.on_message(subscribed(1, "1.0"), &mut out);
    machine.on_message(subscribed(2, "1.0"), &mut out);
    machine.on_message(event(1, "1.4", 3), &mut out);
    machine.on_message(event(2, "1.2", 4), &mut out);
    // Subscription 12 never got `Subscribed`: it resumes from now.
    let expected = [
        auth_message("t1"),
        subscribe_message(4, Some("1.4")),
        subscribe_message(5, Some("1.2")),
        subscribe_message(6, None),
    ];
    assert_eq!(reconnect(&mut machine, &mut out), expected);
}

#[test]
fn an_event_under_an_old_connection_id_is_dropped() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    reconnect(&mut machine, &mut out);
    machine.on_message(event(1, "2.0", 3), &mut out);
    assert!(out.delivered.is_empty());
    machine.on_message(event(2, "2.1", 4), &mut out);
    assert_eq!(out.delivered, [(10, FeedEvent::Changed(change(4)))]);
}

#[test]
fn unauthenticated_refreshes_once_then_sends_the_new_token() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    out.sent.clear();
    let directive = machine.on_message(refusal(None, ErrorCode::Unauthenticated), &mut out);
    assert!(matches!(directive, Directive::Authenticate));
    // The store still holds the token the server refused: refresh.
    let step = machine.authenticate(session_auth(1, "t1"), &mut out);
    assert!(matches!(step, AuthStep::Refresh(_)), "{step:?}");
    machine.refreshed();
    assert!(matches!(machine.authenticate(session_auth(2, "t2"), &mut out), AuthStep::Sent));
    assert_eq!(out.sent, [auth_message("t2")]);
    // Ready again: the server kept the subscription, so nothing is sent again.
    machine.on_message(ServerMessage::Ready, &mut out);
    assert_eq!(out.sent, [auth_message("t2")]);
    machine.on_message(event(1, "3.0", 5), &mut out);
    assert_eq!(out.delivered, [(10, FeedEvent::Changed(change(5)))]);
}

#[test]
fn a_token_refreshed_elsewhere_is_sent_without_refreshing() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.on_message(refusal(None, ErrorCode::Unauthenticated), &mut out);
    assert!(matches!(machine.authenticate(session_auth(4, "t4"), &mut out), AuthStep::Sent));
    assert_eq!(out.sent, [auth_message("t4")]);
}

#[test]
fn a_refreshed_token_refused_again_stops_the_feed_with_the_refusal() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    machine.on_message(refusal(None, ErrorCode::Unauthenticated), &mut out);
    machine.refreshed();
    assert!(matches!(machine.authenticate(session_auth(2, "t2"), &mut out), AuthStep::Sent));
    machine.on_message(refusal(None, ErrorCode::Unauthenticated), &mut out);
    let AuthStep::Stop(fatal) = machine.authenticate(session_auth(2, "t2"), &mut out) else {
        panic!("a second refusal after a refresh stops the feed");
    };
    let ClientError::FeedClosed { source } = fatal.error() else { panic!("FeedClosed") };
    assert_eq!(source.code(), Some(ErrorCode::Unauthenticated));
    machine.fail(&fatal, &mut out);
    let [(10, Some(ClientError::FeedClosed { .. }))] = out.ended.as_slice() else {
        panic!("{:?}", out.ended);
    };
}

#[test]
fn credentials_of_another_session_close_the_feed() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    machine.subscribe(11, (companies(), None), &mut out);
    machine.on_message(refusal(None, ErrorCode::Unauthenticated), &mut out);
    let bearer = Bearer { tenant: "acme".to_owned(), token: "other".to_owned() };
    let stamp = Stamp { generation: 9, lineage: 8 };
    assert!(!machine.owns(stamp));
    let other = Some(FeedAuth { bearer, stamp, is_session: true });
    let AuthStep::Stop(fatal) = machine.authenticate(other, &mut out) else { panic!("stop") };
    machine.fail(&fatal, &mut out);
    let ended: Vec<(Key, bool)> = out
        .ended
        .iter()
        .map(|(key, error)| (*key, matches!(error, Some(ClientError::CredentialsChanged))))
        .collect();
    assert_eq!(ended, [(10, true), (11, true)]);
    assert!(!out.sent.iter().any(|message| matches!(message, ClientMessage::Auth { .. })));
}

#[test]
fn a_subscription_refused_ends_alone() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    machine.subscribe(11, (companies(), None), &mut out);
    machine.on_message(refusal(Some(1), ErrorCode::NotFound), &mut out);
    let [(10, Some(refused))] = out.ended.as_slice() else { panic!("{:?}", out.ended) };
    assert_eq!(refused.code(), Some(ErrorCode::NotFound));
    machine.on_message(event(2, "4.0", 6), &mut out);
    assert_eq!(out.delivered, [(11, FeedEvent::Changed(change(6)))]);
    // The refused one is not sent again on a reconnect.
    let frames = reconnect(&mut machine, &mut out);
    assert_eq!(frames, [auth_message("t1"), subscribe_message(3, Some("4.0"))]);
}

#[test]
fn another_connection_error_asks_for_a_reconnect() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    let directive = machine.on_message(refusal(None, ErrorCode::Unavailable), &mut out);
    let Directive::Reconnect(cause) = directive else { panic!("{directive:?}") };
    assert_eq!(cause.code(), Some(ErrorCode::Unavailable));
}

#[test]
fn only_unauthenticated_asks_for_new_credentials_not_another_code_a_401_carries() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    let directive = machine.on_message(refusal(None, ErrorCode::SecondFactorInvalid), &mut out);
    let Directive::Reconnect(cause) = directive else { panic!("{directive:?}") };
    assert_eq!(cause.code(), Some(ErrorCode::SecondFactorInvalid));
    // On a subscription it ends that subscription, which `UNAUTHENTICATED` would keep.
    machine.on_message(refusal(Some(1), ErrorCode::SecondFactorInvalid), &mut out);
    let [(10, Some(refused))] = out.ended.as_slice() else { panic!("{:?}", out.ended) };
    assert_eq!(refused.code(), Some(ErrorCode::SecondFactorInvalid));
}

#[test]
fn a_full_buffer_pauses_and_resumes_after_the_last_delivered_cursor() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    machine.on_message(event(1, "6.1", 3), &mut out);
    out.full.insert(10);
    machine.on_message(event(1, "6.2", 4), &mut out);
    assert_eq!(out.sent, [subscribe_message(1, None), ClientMessage::Unsubscribe { id: 1 }]);
    // Events already on their way for the old id are dropped, not delivered.
    machine.on_message(event(1, "6.3", 5), &mut out);
    assert_eq!(out.delivered, [(10, FeedEvent::Changed(change(3)))]);
    out.full.clear();
    out.sent.clear();
    machine.resume(10, &mut out);
    assert_eq!(out.sent, [subscribe_message(2, Some("6.1"))]);
    machine.resume(10, &mut out);
    assert_eq!(out.sent.len(), 1, "a second resume sends nothing");
}

#[test]
fn a_paused_subscription_waits_for_its_reader_across_a_reconnect() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    out.full.insert(10);
    machine.on_message(event(1, "6.1", 3), &mut out);
    assert_eq!(reconnect(&mut machine, &mut out), [auth_message("t1")]);
    machine.resume(10, &mut out);
    assert_eq!(out.sent, [subscribe_message(2, None)]);
}

#[test]
fn a_dropped_subscription_is_unsubscribed_and_hears_nothing_more() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    machine.unsubscribe(10, &mut out);
    assert_eq!(out.sent, [subscribe_message(1, None), ClientMessage::Unsubscribe { id: 1 }]);
    machine.on_message(event(1, "7.0", 3), &mut out);
    assert!(out.delivered.is_empty());
    assert_eq!(reconnect(&mut machine, &mut out), [auth_message("t1")]);
}

#[test]
fn debug_never_shows_a_token() {
    let mut out = Record::default();
    let machine = ready(&mut out);
    let mut out = Record::default();
    let mut connecting = Machine::new(origin());
    connecting.connected();
    connecting.authenticate(session_auth(1, "secret-token"), &mut out);
    let shown = format!("{machine:?} {connecting:?} {out:?}");
    assert!(shown.contains("acme") && !shown.contains("secret"), "{shown}");
}

#[test]
fn a_subscription_refused_for_a_lapsed_token_waits_for_the_new_one() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    machine.on_message(subscribed(1, "8.0"), &mut out);
    machine.on_message(event(1, "8.1", 3), &mut out);
    // The token lapses: the connection's error comes first, then (as the server answers in
    // order) a subscription-scoped refusal; the subscription is kept with its cursor.
    machine.on_message(refusal(None, ErrorCode::Unauthenticated), &mut out);
    assert!(matches!(machine.authenticate(session_auth(2, "t2"), &mut out), AuthStep::Sent));
    let directive = machine.on_message(refusal(Some(1), ErrorCode::Unauthenticated), &mut out);
    assert!(matches!(directive, Directive::Continue));
    assert!(out.ended.is_empty(), "a lapsed token ends no subscription");
    out.sent.clear();
    machine.on_message(ServerMessage::Ready, &mut out);
    assert_eq!(out.sent, [subscribe_message(2, Some("8.1"))]);
}

#[test]
fn a_subscription_refused_for_a_lapsed_token_when_ready_authenticates_again() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    let directive = machine.on_message(refusal(Some(1), ErrorCode::Unauthenticated), &mut out);
    assert!(matches!(directive, Directive::Authenticate));
    let step = machine.authenticate(session_auth(1, "t1"), &mut out);
    assert!(matches!(step, AuthStep::Refresh(_)), "{step:?}");
    machine.refreshed();
    out.sent.clear();
    assert!(matches!(machine.authenticate(session_auth(2, "t2"), &mut out), AuthStep::Sent));
    machine.on_message(ServerMessage::Ready, &mut out);
    assert_eq!(out.sent, [auth_message("t2"), subscribe_message(2, None)]);
    assert!(out.ended.is_empty());
}

#[test]
fn a_subscription_the_server_ends_hands_back_its_last_cursor() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    machine.subscribe(10, (companies(), None), &mut out);
    machine.subscribe(11, (companies(), None), &mut out);
    machine.on_message(subscribed(1, "9.0"), &mut out);
    machine.on_message(event(1, "9.4", 3), &mut out);
    machine.on_message(refusal(Some(1), ErrorCode::Unavailable), &mut out);
    machine.on_message(refusal(Some(2), ErrorCode::Internal), &mut out);
    let ended: Vec<(Key, Option<ErrorCode>, Option<FeedCursor>)> = out
        .ended
        .iter()
        .map(|(key, error)| {
            let error = error.as_ref();
            let cursor = error.and_then(|error| error.resume_cursor().cloned());
            (*key, error.and_then(ClientError::code), cursor)
        })
        .collect();
    let expected = [
        (10, Some(ErrorCode::Unavailable), Some(FeedCursor("9.4".to_owned()))),
        (11, Some(ErrorCode::Internal), None),
    ];
    assert_eq!(ended, expected);
}

#[test]
fn a_subscription_from_a_cursor_resumes_after_it_and_is_announced_live() {
    let mut out = Record::default();
    let mut machine = ready(&mut out);
    let after = Some(FeedCursor("9.4".to_owned()));
    machine.subscribe(10, (companies(), after), &mut out);
    assert_eq!(out.sent, [subscribe_message(1, Some("9.4"))]);
    machine.on_message(subscribed(1, "9.4"), &mut out);
    machine.on_message(event(1, "9.5", 3), &mut out);
    assert_eq!(out.delivered, [(10, FeedEvent::Live), (10, FeedEvent::Changed(change(3)))]);
    // Refused before the server took it, it hands back the cursor it was asked from.
    machine.subscribe(11, (companies(), Some(FeedCursor("9.0".to_owned()))), &mut out);
    machine.on_message(refusal(Some(2), ErrorCode::Unavailable), &mut out);
    let [(11, Some(refused))] = out.ended.as_slice() else { panic!("{:?}", out.ended) };
    assert_eq!(refused.resume_cursor(), Some(&FeedCursor("9.0".to_owned())));
}
