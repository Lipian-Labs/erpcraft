// SPDX-License-Identifier: AGPL-3.0-only
//! Recovering a write: retries that settle nothing, a retry that cannot be sent, a retry the
//! runner refused before sending, a lost create, the read owed after a stale write, a give-up
//! read that fails, a change during a recovery read, a reset during a create, and the read after
//! every retry that succeeds.

use erpcraft_api::{ApiError, ErrorCode};
use erpcraft_ui_model::{Action, Answer, Event, Failure, RecordTarget, Request, Shell};
use serde_json::{Value, json};

use crate::feed::{creating_initech, first_page, initech};
use crate::support::{
    acme, all_rights, at_acme_form, body, effect, enabled, fail, field_of, globex, invoke,
    read_acme, retry, set, update_acme, value_of, versioned,
};
use crate::writes::{
    OUTCOME_UNKNOWN, SAVE_CONFLICT, acme_with, after_a_lost_save, error, precondition_failed,
};

/// What the runner says of a write it refused before sending, as for a link with no single id.
const LINKS_CHANGED: &str =
    "This record's links changed while it was open, so this change was not sent.";

/// A write the runner refused before sending: nothing was sent this time.
fn not_sent() -> Failure {
    Failure::NotSent(ApiError::new(ErrorCode::PreconditionFailed, LINKS_CHANGED))
}

const CANNOT_RETRY: &str = "It is not known whether the change was made, and it can no longer be sent again safely. Reload to check whether it is there, and make it again if it is not.";
const OUTCOME_UNKNOWN_NEW: &str = "It is not known whether the record was created: the answer was lost. Try again to send the same record (it is not created twice), or go Back to the list to see whether it is there. Discard empties this form and gives the change up.";

fn lost_save_update() -> Request {
    update_acme(json!({"employees": 40}), "v1")
}

fn create_initech() -> Request {
    Request::Create {
        path: "companies".to_owned(),
        body: body(json!({
            "company_name": "Initech", "abbr": "IN", "default_currency": null, "founded": null,
            "employees": null, "is_group": false, "status": null
        })),
    }
}

fn read_initech() -> Request {
    Request::Read { path: "companies".to_owned(), record: RecordTarget::Id(3) }
}

/// The enabled state of each action the open screen lists, in order.
fn actions(shell: &Shell) -> Vec<(Action, bool)> {
    shell.snapshot().actions.into_iter().map(|state| (state.action, state.enabled)).collect()
}

#[test]
fn a_retry_that_cannot_be_sent_drops_retry_and_says_to_check() {
    let mut shell = after_a_lost_save();
    assert_eq!(invoke(&mut shell, Action::Retry).unwrap(), vec![retry(7, lost_save_update(), 6)]);
    assert_eq!(fail(&mut shell, 7, Failure::CannotRetry), vec![]);
    assert_eq!(shell.snapshot().notice, error(CANNOT_RETRY));
    let expected = vec![
        (Action::Back, true),
        (Action::Reload, true),
        (Action::Save, false),
        (Action::Discard, true),
        (Action::Delete, false),
        (Action::SignOut, true),
    ];
    assert_eq!(actions(&shell), expected);
    assert!(field_of(&shell, "employees").read_only);
}

#[test]
fn a_rate_limited_retry_keeps_the_write_not_known_and_shows_the_servers_message() {
    let mut shell = after_a_lost_save();
    invoke(&mut shell, Action::Retry).unwrap();
    let limited = ApiError::new(ErrorCode::RateLimited, "Too many requests. Try again shortly.");
    assert_eq!(fail(&mut shell, 7, Failure::Refused(limited)), vec![]);
    assert_eq!(shell.snapshot().notice, error("Too many requests. Try again shortly."));
    assert_eq!(enabled(&shell, Action::Retry), Some(true));
    assert_eq!(invoke(&mut shell, Action::Retry).unwrap(), vec![retry(8, lost_save_update(), 6)]);
}

#[test]
fn a_retry_refused_before_sending_keeps_the_write_not_known_with_its_first_attempt() {
    let mut shell = after_a_lost_save();
    assert_eq!(invoke(&mut shell, Action::Retry).unwrap(), vec![retry(7, lost_save_update(), 6)]);
    assert_eq!(fail(&mut shell, 7, not_sent()), vec![]);
    // Why this retry did not go, then that the first attempt is still not known.
    let notice = format!("{LINKS_CHANGED} {OUTCOME_UNKNOWN}");
    assert_eq!(shell.snapshot().notice, error(&notice));
    assert_eq!(enabled(&shell, Action::Retry), Some(true));
    assert_eq!(enabled(&shell, Action::Save), Some(false));
    assert!(field_of(&shell, "employees").read_only);
    // Retry still repeats the first attempt, so the runner sends it with the same key.
    assert_eq!(invoke(&mut shell, Action::Retry).unwrap(), vec![retry(8, lost_save_update(), 6)]);
}

#[test]
fn a_retry_answered_after_one_refused_before_sending_settles_the_write() {
    let mut shell = after_a_lost_save();
    invoke(&mut shell, Action::Retry).unwrap();
    fail(&mut shell, 7, not_sent());
    invoke(&mut shell, Action::Retry).unwrap();
    // The answer may be the one stored for the first attempt: the record is read again.
    let saved = versioned(acme_with(40), "v2");
    assert_eq!(crate::support::answer(&mut shell, 8, saved), vec![effect(9, read_acme())]);
    assert_eq!(enabled(&shell, Action::Retry), None);
    assert!(!field_of(&shell, "employees").read_only);
}

#[test]
fn a_first_save_refused_before_sending_settles_as_a_stale_write() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    // Nothing was applied: no Retry, and the record is read again under the drafts.
    assert_eq!(fail(&mut shell, 6, not_sent()), vec![effect(7, read_acme())]);
    assert_eq!(shell.snapshot().notice, error(SAVE_CONFLICT));
    assert_eq!(enabled(&shell, Action::Retry), None);
    assert_eq!(value_of(&shell, "employees"), json!(40));
}

#[test]
fn any_other_refusal_of_a_retry_settles_the_write() {
    let mut shell = after_a_lost_save();
    invoke(&mut shell, Action::Retry).unwrap();
    let refusal = ApiError::new(ErrorCode::Forbidden, "You may not change this record.");
    assert_eq!(fail(&mut shell, 7, Failure::Refused(refusal)), vec![]);
    assert_eq!(shell.snapshot().notice, error("You may not change this record."));
    assert_eq!(enabled(&shell, Action::Retry), None);
    assert!(!field_of(&shell, "employees").read_only);
    assert_eq!(value_of(&shell, "employees"), json!(40));
}

#[test]
fn a_lost_create_offers_retry_and_back_but_nothing_to_reload() {
    let mut shell = creating_initech();
    assert_eq!(fail(&mut shell, 5, Failure::OutcomeUnknown), vec![]);
    assert_eq!(shell.snapshot().notice, error(OUTCOME_UNKNOWN_NEW));
    let expected = vec![
        (Action::Back, true),
        (Action::Reload, false),
        (Action::Save, false),
        (Action::Discard, true),
        (Action::Retry, true),
        (Action::SignOut, true),
    ];
    assert_eq!(actions(&shell), expected);
    // The list behind loads again, to show whether the record is there.
    let mut back = creating_initech();
    fail(&mut back, 5, Failure::OutcomeUnknown);
    assert_eq!(invoke(&mut back, Action::Back).unwrap(), vec![effect(6, first_page())]);
}

#[test]
fn discard_empties_a_lost_creates_form_without_a_request() {
    let mut shell = creating_initech();
    fail(&mut shell, 5, Failure::OutcomeUnknown);
    assert_eq!(invoke(&mut shell, Action::Discard).unwrap(), vec![]);
    assert_eq!(value_of(&shell, "company_name"), Value::Null);
    assert_eq!(enabled(&shell, Action::Retry), None);
    assert_eq!(shell.snapshot().notice, None);
    assert!(!field_of(&shell, "company_name").read_only);
}

#[test]
fn a_lost_create_that_cannot_be_retried_says_to_check_the_list() {
    let mut shell = creating_initech();
    fail(&mut shell, 5, Failure::OutcomeUnknown);
    assert_eq!(invoke(&mut shell, Action::Retry).unwrap(), vec![retry(6, create_initech(), 5)]);
    assert_eq!(fail(&mut shell, 6, Failure::CannotRetry), vec![]);
    let text = "It is not known whether the record was created, and it can no longer be sent again safely. Go Back to the list to check whether it is there, and create it again if it is not.";
    assert_eq!(shell.snapshot().notice, error(text));
    assert_eq!(enabled(&shell, Action::Retry), None);
}

#[test]
fn a_create_retried_successfully_reads_the_record_by_its_new_id() {
    let mut shell = creating_initech();
    fail(&mut shell, 5, Failure::OutcomeUnknown);
    invoke(&mut shell, Action::Retry).unwrap();
    assert_eq!(crate::support::answer(&mut shell, 6, initech()), vec![effect(7, read_initech())]);
}

#[test]
fn a_read_owed_after_a_stale_save_holds_save_and_lets_reload_keep_the_drafts() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    assert_eq!(fail(&mut shell, 6, precondition_failed()), vec![effect(7, read_acme())]);
    assert_eq!(fail(&mut shell, 7, Failure::Unreachable), vec![]);
    // Still on the refused version: no save until the new one has been read.
    assert_eq!(enabled(&shell, Action::Save), Some(false));
    assert_eq!(enabled(&shell, Action::Delete), Some(false));
    assert_eq!(enabled(&shell, Action::Reload), Some(true));
    assert_eq!(invoke(&mut shell, Action::Reload).unwrap(), vec![effect(8, read_acme())]);
    assert_eq!(crate::support::answer(&mut shell, 8, versioned(acme_with(13), "v2")), vec![]);
    assert_eq!(value_of(&shell, "employees"), json!(40));
    let update = update_acme(json!({"employees": 40}), "v2");
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(9, update)]);
}

#[test]
fn a_give_up_read_that_fails_keeps_the_write_not_known_and_retry() {
    let mut shell = after_a_lost_save();
    assert_eq!(invoke(&mut shell, Action::Reload).unwrap(), vec![effect(7, read_acme())]);
    assert_eq!(fail(&mut shell, 7, Failure::Unreachable), vec![]);
    assert_eq!(enabled(&shell, Action::Save), Some(false));
    assert_eq!(enabled(&shell, Action::Retry), Some(true));
    assert_eq!(invoke(&mut shell, Action::Retry).unwrap(), vec![retry(8, lost_save_update(), 6)]);
}

#[test]
fn a_recovery_read_overtaken_by_a_change_keeps_every_draft_and_reads_again() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    assert_eq!(fail(&mut shell, 6, precondition_failed()), vec![effect(7, read_acme())]);
    let changed = Event::Changed {
        record_type: "company".to_owned(),
        id: Some(1),
        name: "ACME".to_owned(),
        change: erpcraft_ui_model::ChangeKind::Updated,
    };
    assert_eq!(shell.handle(changed), vec![]);
    // The answer agrees with the draft, but may be older than the change: the draft stays.
    let older = versioned(acme_with(40), "v2");
    assert_eq!(crate::support::answer(&mut shell, 7, older), vec![effect(8, read_acme())]);
    // The later answer holds the other change: the draft is still there, on top of it.
    let later = versioned(acme_with(55), "v3");
    assert_eq!(crate::support::answer(&mut shell, 8, later), vec![]);
    assert_eq!(value_of(&shell, "employees"), json!(40));
    assert_eq!(enabled(&shell, Action::Discard), Some(true));
    let update = update_acme(json!({"employees": 40}), "v3");
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(9, update)]);
}

#[test]
fn a_change_seen_before_a_lost_create_still_counts_when_a_retry_names_it() {
    let mut shell = creating_initech();
    let changed = Event::Changed {
        record_type: "company".to_owned(),
        id: Some(3),
        name: "INITECH".to_owned(),
        change: erpcraft_ui_model::ChangeKind::Updated,
    };
    assert_eq!(shell.handle(changed.clone()), vec![]);
    fail(&mut shell, 5, Failure::OutcomeUnknown);
    // Seen while the outcome is not known: kept too.
    assert_eq!(shell.handle(changed), vec![]);
    invoke(&mut shell, Action::Retry).unwrap();
    assert_eq!(crate::support::answer(&mut shell, 6, initech()), vec![effect(7, read_initech())]);
}

#[test]
fn a_reset_during_a_create_is_followed_by_a_read_once_it_is_created() {
    let mut shell = creating_initech();
    assert_eq!(shell.handle(Event::Reset), vec![]);
    assert_eq!(crate::support::answer(&mut shell, 5, initech()), vec![effect(6, read_initech())]);

    // A create refused meanwhile was never made: the reset is forgotten with it.
    let mut refused = creating_initech();
    assert_eq!(refused.handle(Event::Reset), vec![]);
    let refusal = ApiError::new(ErrorCode::ValidationFailed, "The record has errors.");
    assert_eq!(fail(&mut refused, 5, Failure::Refused(refusal)), vec![]);
    assert_eq!(invoke(&mut refused, Action::Save).unwrap(), vec![effect(6, create_initech())]);
    assert_eq!(crate::support::answer(&mut refused, 6, initech()), vec![]);
}

#[test]
fn a_left_retry_that_settles_nothing_makes_the_list_load_again() {
    let limited = ApiError::new(ErrorCode::RateLimited, "Too many requests. Try again shortly.");
    let unsettled =
        [Failure::Unreachable, Failure::CannotRetry, Failure::Refused(limited), not_sent()];
    for failure in unsettled {
        let mut shell = after_a_lost_save();
        assert_eq!(
            invoke(&mut shell, Action::Retry).unwrap(),
            vec![retry(7, lost_save_update(), 6)]
        );
        assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![effect(8, first_page())]);
        let page = Answer::Page { records: vec![acme(), globex()], cursor: None };
        assert_eq!(crate::support::answer(&mut shell, 8, page), vec![]);
        // The first attempt may have landed after that page was read.
        assert_eq!(
            fail(&mut shell, 7, failure.clone()),
            vec![effect(9, first_page())],
            "{failure:?}"
        );
    }
}

/// `count` changes to other companies (ids from 10), announced by the feed.
fn changes_to_others(shell: &mut Shell, count: i64) {
    for id in (10_i64..).take(usize::try_from(count).unwrap()) {
        let changed = Event::Changed {
            record_type: "company".to_owned(),
            id: Some(id),
            name: format!("OTHER-{id}"),
            change: erpcraft_ui_model::ChangeKind::Updated,
        };
        assert_eq!(shell.handle(changed), vec![]);
    }
}

#[test]
fn a_create_reads_its_record_once_the_changes_seen_overflowed() {
    let mut shell = creating_initech();
    let changed = Event::Changed {
        record_type: "company".to_owned(),
        id: Some(3),
        name: "INITECH".to_owned(),
        change: erpcraft_ui_model::ChangeKind::Updated,
    };
    assert_eq!(shell.handle(changed), vec![]);
    // Sixteen more push the change to INITECH out of the memory.
    changes_to_others(&mut shell, 16);
    assert_eq!(crate::support::answer(&mut shell, 5, initech()), vec![effect(6, read_initech())]);

    // Sixteen changes, none to INITECH, fit: no read.
    let mut within = creating_initech();
    changes_to_others(&mut within, 16);
    assert_eq!(crate::support::answer(&mut within, 5, initech()), vec![]);
}
