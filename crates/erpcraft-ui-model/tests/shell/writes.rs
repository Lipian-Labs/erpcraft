// SPDX-License-Identifier: AGPL-3.0-only
//! Write safety: a stored record is written by id on the version it was read at, a write made
//! on an old version is refused and the form loads the new one under its drafts, and a write
//! whose answer was lost is sent again exactly, as a repeat of its first attempt.

use erpcraft_api::{ApiError, ErrorCode};
use erpcraft_ui_model::{
    Action, Answer, CommandError, Event, Failure, Notice, NoticeLevel, RecordTarget, Request,
    Route, Shell,
};
use serde_json::json;

use crate::support::{
    acme, all_rights, answer, at_acme_form, at_home, body, effect, enabled, fail, field_of, invoke,
    open, read_acme, retry, set, settings_description, update_acme, value_of, version, versioned,
};

pub fn error(text: &str) -> Option<Notice> {
    Some(Notice { level: NoticeLevel::Error, text: text.to_owned() })
}

fn info(text: &str) -> Option<Notice> {
    Some(Notice { level: NoticeLevel::Info, text: text.to_owned() })
}

pub fn precondition_failed() -> Failure {
    Failure::Refused(ApiError::new(ErrorCode::PreconditionFailed, "The record has changed."))
}

pub const SAVE_CONFLICT: &str = "Someone else changed this record since it was loaded, so your changes were not saved. It is being loaded again with your changes kept on top: check them and save again.";
pub const OUTCOME_UNKNOWN: &str = "It is not known whether the change was saved: the answer was lost. Try again to send the same change (it is not applied twice), or Reload to see the record as it is.";

/// ACME with `employees` set to `employees` and the other fields as stored.
pub fn acme_with(employees: i64) -> serde_json::Map<String, serde_json::Value> {
    let mut record = acme();
    record.insert("employees".to_owned(), json!(employees));
    record
}

#[test]
fn a_save_takes_the_new_version_for_the_next_write() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    let first = update_acme(json!({"employees": 40}), "v1");
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(6, first)]);
    assert_eq!(answer(&mut shell, 6, versioned(acme_with(40), "v2")), vec![]);
    set(&mut shell, "employees", json!(41)).unwrap();
    let second = update_acme(json!({"employees": 41}), "v2");
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(7, second)]);
}

#[test]
fn a_save_on_an_old_version_reloads_the_record_under_the_drafts_that_still_differ() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    set(&mut shell, "status", json!("Dormant")).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    // Refused: the drafts stay, the record is read again at once.
    assert_eq!(fail(&mut shell, 6, precondition_failed()), vec![effect(7, read_acme())]);
    assert_eq!(shell.snapshot().notice, error(SAVE_CONFLICT));
    assert_eq!(value_of(&shell, "employees"), json!(40));
    // Someone else set the status to Dormant too, and the employees to 13.
    let mut newer = acme_with(13);
    newer.insert("status".to_owned(), json!("Dormant"));
    assert_eq!(answer(&mut shell, 7, versioned(newer, "v2")), vec![]);
    assert_eq!(shell.snapshot().notice, error(SAVE_CONFLICT));
    assert_eq!(value_of(&shell, "employees"), json!(40));
    assert_eq!(value_of(&shell, "status"), json!("Dormant"));
    // Only the draft that still differs is saved, on the new version.
    assert_eq!(enabled(&shell, Action::Save), Some(true));
    let update = update_acme(json!({"employees": 40}), "v2");
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(8, update)]);
}

#[test]
fn a_delete_on_an_old_version_stays_on_the_form_and_reloads_it() {
    let mut shell = at_acme_form(all_rights());
    invoke(&mut shell, Action::Delete).unwrap();
    assert_eq!(fail(&mut shell, 6, precondition_failed()), vec![effect(7, read_acme())]);
    let text = "Someone else changed this record since it was loaded, so it was not deleted. It is being loaded again: delete it again if you still want to.";
    let snapshot = shell.snapshot();
    assert_eq!(snapshot.notice, error(text));
    assert_eq!(
        snapshot.route,
        Route::Form { record_type: "company".into(), name: Some("ACME".into()) }
    );
    assert_eq!(answer(&mut shell, 7, versioned(acme_with(13), "v2")), vec![]);
    let delete = Request::Delete {
        path: "companies".to_owned(),
        record: RecordTarget::Id(1),
        expect: Some(version("v2")),
    };
    assert_eq!(invoke(&mut shell, Action::Delete).unwrap(), vec![effect(8, delete)]);
}

/// At Tenant Settings' form, loaded at the version `s1` with `default_language` `en`, then set
/// to `es` (requests 3 and 4).
fn at_versioned_settings_form() -> Shell {
    let mut shell = at_home(all_rights());
    open(&mut shell, "tenant_settings").unwrap();
    let described = Answer::Described(Box::new(settings_description()));
    answer(&mut shell, 3, described);
    let loaded = versioned(body(json!({"default_language": "en"})), "s1");
    assert_eq!(answer(&mut shell, 4, loaded), vec![]);
    set(&mut shell, "default_language", json!("es")).unwrap();
    shell
}

#[test]
fn a_versioned_single_record_out_of_date_may_still_be_saved_and_is_checked() {
    let mut shell = at_versioned_settings_form();
    let changed = Event::Changed {
        record_type: "tenant_settings".to_owned(),
        id: None,
        name: String::new(),
        change: erpcraft_ui_model::ChangeKind::Updated,
    };
    assert_eq!(shell.handle(changed), vec![]);
    let text = "This record was changed on the server. Your changes are kept: saving will load the new version under them first, and Discard drops them.";
    assert_eq!(shell.snapshot().notice, error(text));
    assert_eq!(enabled(&shell, Action::Save), Some(true));
    let replace = Request::ReplaceSingle {
        path: "tenant-settings".to_owned(),
        body: body(json!({"default_language": "es"})),
        expect: Some(version("s1")),
    };
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(5, replace)]);
    let read = Request::ReadSingle { path: "tenant-settings".to_owned() };
    assert_eq!(fail(&mut shell, 5, precondition_failed()), vec![effect(6, read)]);
    let newer = versioned(body(json!({"default_language": "fr"})), "s2");
    assert_eq!(answer(&mut shell, 6, newer), vec![]);
    assert_eq!(value_of(&shell, "default_language"), json!("es"));
    let replace = Request::ReplaceSingle {
        path: "tenant-settings".to_owned(),
        body: body(json!({"default_language": "es"})),
        expect: Some(version("s2")),
    };
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(7, replace)]);
}

/// At ACME's form, a save of `employees` 40 sent as request 6 and its outcome lost.
pub fn after_a_lost_save() -> Shell {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    assert_eq!(fail(&mut shell, 6, Failure::OutcomeUnknown), vec![]);
    shell
}

#[test]
fn a_lost_save_makes_the_form_read_only_and_offers_retry() {
    let mut shell = after_a_lost_save();
    let snapshot = shell.snapshot();
    assert_eq!(snapshot.notice, error(OUTCOME_UNKNOWN));
    assert!(field_of(&shell, "company_name").read_only);
    assert_eq!(value_of(&shell, "employees"), json!(40));
    assert_eq!(
        set(&mut shell, "employees", json!(41)),
        Err(CommandError::ReadOnly("employees".into()))
    );
    let offered: Vec<(Action, bool)> =
        snapshot.actions.iter().map(|state| (state.action, state.enabled)).collect();
    let expected = vec![
        (Action::Back, true),
        (Action::Reload, true),
        (Action::Save, false),
        (Action::Discard, true),
        (Action::Retry, true),
        (Action::Delete, false),
        (Action::SignOut, true),
    ];
    assert_eq!(offered, expected);
    assert_eq!(
        snapshot.actions.iter().find(|s| s.action == Action::Retry).unwrap().label,
        "Try again"
    );
}

#[test]
fn a_retry_sends_the_same_write_and_always_points_at_the_first_attempt() {
    let mut shell = after_a_lost_save();
    let update = update_acme(json!({"employees": 40}), "v1");
    assert_eq!(invoke(&mut shell, Action::Retry).unwrap(), vec![retry(7, update.clone(), 6)]);
    assert_eq!(fail(&mut shell, 7, Failure::OutcomeUnknown), vec![]);
    assert_eq!(shell.snapshot().notice, error(OUTCOME_UNKNOWN));
    assert_eq!(invoke(&mut shell, Action::Retry).unwrap(), vec![retry(8, update.clone(), 6)]);
    // Not sent at all: the first attempt's outcome is still not known.
    assert_eq!(fail(&mut shell, 8, Failure::Unreachable), vec![]);
    let text = "The change could not be sent again, and it is still not known whether it was saved. Check the connection and try again.";
    assert_eq!(shell.snapshot().notice, error(text));
    assert_eq!(invoke(&mut shell, Action::Retry).unwrap(), vec![retry(9, update, 6)]);
    // The answer may be the one stored for the first attempt: the record is read again.
    assert_eq!(
        answer(&mut shell, 9, versioned(acme_with(40), "v2")),
        vec![effect(10, read_acme())]
    );
    assert_eq!(shell.snapshot().notice, info("Saved."));
    assert_eq!(enabled(&shell, Action::Retry), None);
    assert!(!field_of(&shell, "employees").read_only);
}

#[test]
fn reload_gives_up_on_a_lost_save_and_keeps_only_the_drafts_it_did_not_apply() {
    let mut shell = after_a_lost_save();
    assert_eq!(invoke(&mut shell, Action::Reload).unwrap(), vec![effect(7, read_acme())]);
    // It had been applied: the draft now agrees with the record and goes.
    assert_eq!(answer(&mut shell, 7, versioned(acme_with(40), "v2")), vec![]);
    assert_eq!(enabled(&shell, Action::Retry), None);
    assert_eq!(enabled(&shell, Action::Discard), Some(false));
    assert_eq!(value_of(&shell, "employees"), json!(40));
    assert!(!field_of(&shell, "employees").read_only);
}

#[test]
fn discard_gives_up_on_a_lost_save_and_reads_the_record() {
    let mut shell = after_a_lost_save();
    assert_eq!(invoke(&mut shell, Action::Discard).unwrap(), vec![effect(7, read_acme())]);
    assert_eq!(answer(&mut shell, 7, versioned(acme(), "v1")), vec![]);
    assert_eq!(value_of(&shell, "employees"), json!(12));
    assert_eq!(enabled(&shell, Action::Retry), None);
}

#[test]
fn a_lost_save_makes_the_list_behind_load_again() {
    let mut shell = after_a_lost_save();
    let first = Request::List { path: "companies".to_owned(), cursor: None };
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![effect(7, first)]);
}

#[test]
fn a_lost_delete_is_retried_as_the_same_delete() {
    let mut shell = at_acme_form(all_rights());
    let delete = Request::Delete {
        path: "companies".to_owned(),
        record: RecordTarget::Id(1),
        expect: Some(version("v1")),
    };
    assert_eq!(invoke(&mut shell, Action::Delete).unwrap(), vec![effect(6, delete.clone())]);
    assert_eq!(fail(&mut shell, 6, Failure::OutcomeUnknown), vec![]);
    assert_eq!(invoke(&mut shell, Action::Retry).unwrap(), vec![retry(7, delete, 6)]);
    let first = Request::List { path: "companies".to_owned(), cursor: None };
    assert_eq!(answer(&mut shell, 7, Answer::Done), vec![effect(8, first)]);
    assert_eq!(shell.snapshot().notice, info("Deleted."));
}

#[test]
fn a_save_that_could_not_be_sent_keeps_the_drafts_and_offers_no_retry() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    assert_eq!(fail(&mut shell, 6, Failure::Unreachable), vec![]);
    let text = "The server could not be reached. Check the connection and try again.";
    assert_eq!(shell.snapshot().notice, error(text));
    assert_eq!(enabled(&shell, Action::Retry), None);
    assert_eq!(enabled(&shell, Action::Save), Some(true));
    assert_eq!(value_of(&shell, "employees"), json!(40));
}
