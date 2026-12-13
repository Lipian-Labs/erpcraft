// SPDX-License-Identifier: AGPL-3.0-only
//! Changes the feed announces: a list loads its first page again (once, however many come), an
//! unedited form reads its record again, an edited one keeps its edits and says so, a deleted
//! record's form goes back to the list, and a list behind a form loads again when Back returns.
//! Also what keeps lists and forms from taking old data as current: a change during a save, a
//! failed refresh, a write whose form was left before its answer, a single record out of date.

use erpcraft_api::{ApiError, ErrorCode};
use erpcraft_ui_model::{
    Action, Answer, ChangeKind, CommandError, Effect, Event, Failure, Notice, NoticeLevel, Request,
    Route, Shell,
};
use serde_json::json;

use crate::support::{
    acme, all_rights, answer, at_acme_form, at_acme_form_at, at_company_list, at_settings_form,
    body, effect, enabled, fail, globex, invoke, open, read_acme, record, set, value_of,
};

fn change(shell: &mut Shell, record_type: &str, name: &str) -> Vec<Effect> {
    changed(shell, (record_type, name), ChangeKind::Updated)
}

/// A change the feed announces by name only, with no id.
fn changed(shell: &mut Shell, (record_type, name): (&str, &str), kind: ChangeKind) -> Vec<Effect> {
    shell.handle(Event::Changed {
        record_type: record_type.to_owned(),
        id: None,
        name: name.to_owned(),
        change: kind,
    })
}

fn first_page() -> Request {
    Request::List { path: "companies".to_owned(), cursor: None }
}

fn keys(shell: &Shell) -> Vec<String> {
    shell.snapshot().table.unwrap().rows.into_iter().map(|row| row.key).collect()
}

#[test]
fn a_list_loads_its_first_page_again_once_however_many_changes_come() {
    let mut shell = at_company_list(all_rights());
    assert_eq!(change(&mut shell, "company", "GLOBEX"), vec![effect(5, first_page())]);
    assert!(shell.snapshot().busy);
    assert_eq!(changed(&mut shell, ("company", "INITECH"), ChangeKind::Created), vec![]);
    assert_eq!(changed(&mut shell, ("company", "ACME"), ChangeKind::Deleted), vec![]);
    // The changes that came while the page was out may not be in it: one more page, not two.
    let page = Answer::Page { records: vec![acme(), globex()], cursor: None };
    assert_eq!(answer(&mut shell, 5, page), vec![effect(6, first_page())]);
    let page = Answer::Page { records: vec![globex()], cursor: None };
    assert_eq!(answer(&mut shell, 6, page), vec![]);
    assert_eq!(keys(&shell), vec!["GLOBEX".to_owned()]);
    assert!(!shell.snapshot().busy);
}

#[test]
fn a_change_to_another_record_type_changes_nothing() {
    let mut shell = at_company_list(all_rights());
    let before = shell.snapshot();
    assert_eq!(change(&mut shell, "currency", "EUR"), vec![]);
    assert_eq!(shell.snapshot(), before);
}

#[test]
fn an_unedited_form_reads_its_record_again() {
    let mut shell = at_acme_form(all_rights());
    assert_eq!(change(&mut shell, "company", "GLOBEX"), vec![]);
    assert_eq!(change(&mut shell, "company", "ACME"), vec![effect(6, read_acme())]);
    let mut newer = acme();
    newer.insert("employees".to_owned(), json!(13));
    assert_eq!(answer(&mut shell, 6, record(newer)), vec![]);
    assert_eq!(value_of(&shell, "employees"), json!(13));
    assert_eq!(shell.snapshot().notice, None);
}

#[test]
fn an_edited_form_with_no_version_keeps_its_edits_and_says_saving_writes_over_the_change() {
    let mut shell = at_acme_form_at(all_rights(), None);
    set(&mut shell, "employees", json!(40)).unwrap();
    assert_eq!(change(&mut shell, "company", "ACME"), vec![]);
    let text = "This record was changed on the server. Save to write your changes over it, or Discard to load the new version.";
    let notice = Notice { level: NoticeLevel::Error, text: text.to_owned() };
    assert_eq!(shell.snapshot().notice, Some(notice));
    assert_eq!(value_of(&shell, "employees"), json!(40));
    // A named record's save sends only the changed field, so it may still be saved.
    assert_eq!(enabled(&shell, Action::Save), Some(true));
    // Discard loads the version on the server.
    assert_eq!(invoke(&mut shell, Action::Discard).unwrap(), vec![effect(6, read_acme())]);
    let mut newer = acme();
    newer.insert("employees".to_owned(), json!(13));
    assert_eq!(answer(&mut shell, 6, record(newer)), vec![]);
    assert_eq!(value_of(&shell, "employees"), json!(13));
}

#[test]
fn a_deleted_records_form_goes_back_to_the_list() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    let asked = changed(&mut shell, ("company", "ACME"), ChangeKind::Deleted);
    assert_eq!(asked, vec![effect(6, first_page())]);
    let list = shell.snapshot();
    assert_eq!(list.route, Route::List { record_type: "company".to_owned() });
    let notice = Notice {
        level: NoticeLevel::Error,
        text: "This record was deleted on the server.".to_owned(),
    };
    assert_eq!(list.notice, Some(notice));
    assert_eq!(keys(&shell), vec!["GLOBEX".to_owned()]);
}

#[test]
fn a_list_behind_a_form_loads_again_when_back_returns_to_it() {
    let mut shell = at_acme_form(all_rights());
    assert_eq!(changed(&mut shell, ("company", "INITECH"), ChangeKind::Created), vec![]);
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![effect(6, first_page())]);

    let mut untouched = at_acme_form(all_rights());
    assert_eq!(change(&mut untouched, "currency", "EUR"), vec![]);
    assert_eq!(invoke(&mut untouched, Action::Back).unwrap(), vec![]);
}

#[test]
fn a_change_announced_during_a_save_reads_the_record_again_after_it() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    assert_eq!(change(&mut shell, "company", "ACME"), vec![]);
    let mut stored = acme();
    stored.insert("employees".to_owned(), json!(40));
    assert_eq!(answer(&mut shell, 6, record(stored)), vec![effect(7, read_acme())]);
    let notice = Notice { level: NoticeLevel::Info, text: "Saved.".to_owned() };
    assert_eq!(shell.snapshot().notice, Some(notice));
}

#[test]
fn undoing_the_last_draft_of_an_out_of_date_form_reads_the_record_again() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    set(&mut shell, "status", json!("Dormant")).unwrap();
    assert_eq!(change(&mut shell, "company", "ACME"), vec![]);
    assert_eq!(set(&mut shell, "employees", json!(12)), Ok(vec![]));
    assert_eq!(set(&mut shell, "status", json!("Active")), Ok(vec![effect(6, read_acme())]));
    assert_eq!(shell.snapshot().notice, None);
}

#[test]
fn a_failed_refresh_leaves_the_list_out_of_date() {
    let mut shell = at_company_list(all_rights());
    assert_eq!(change(&mut shell, "company", "GLOBEX"), vec![effect(5, first_page())]);
    assert_eq!(fail(&mut shell, 5, Failure::Unreachable), vec![]);
    // Load more does not add a page to rows that are not current: it loads the first page.
    assert_eq!(invoke(&mut shell, Action::LoadMore).unwrap(), vec![effect(6, first_page())]);

    let mut returning = at_company_list(all_rights());
    invoke(&mut returning, Action::Reload).unwrap();
    assert_eq!(fail(&mut returning, 5, Failure::Unreachable), vec![]);
    open(&mut returning, "ACME").unwrap();
    assert_eq!(invoke(&mut returning, Action::Back).unwrap(), vec![effect(7, first_page())]);
}

/// At ACME's form with a save of `employees` out (request 6), then back at the list.
fn left_during_a_save() -> Shell {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![]);
    shell
}

#[test]
fn a_write_whose_form_was_left_makes_the_list_load_again_when_it_may_have_landed() {
    let mut saved = left_during_a_save();
    let mut stored = acme();
    stored.insert("employees".to_owned(), json!(40));
    assert_eq!(answer(&mut saved, 6, record(stored)), vec![effect(7, first_page())]);
    assert_eq!(saved.snapshot().route, Route::List { record_type: "company".to_owned() });

    let mut unknown = left_during_a_save();
    assert_eq!(fail(&mut unknown, 6, Failure::OutcomeUnknown), vec![effect(7, first_page())]);

    // Certainly not sent: nothing changed on the server.
    let mut unsent = left_during_a_save();
    assert_eq!(fail(&mut unsent, 6, Failure::Unreachable), vec![]);

    let mut refused = left_during_a_save();
    let refusal = ApiError::new(ErrorCode::Forbidden, "You may not change this record.");
    assert_eq!(fail(&mut refused, 6, Failure::Refused(refusal)), vec![]);
    assert_eq!(refused.snapshot().notice, None);
}

#[test]
fn a_read_whose_form_was_left_is_still_ignored() {
    let mut shell = at_acme_form(all_rights());
    invoke(&mut shell, Action::Reload).unwrap();
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![]);
    let before = shell.snapshot();
    assert_eq!(answer(&mut shell, 6, record(acme())), vec![]);
    assert_eq!(shell.snapshot(), before);
}

#[test]
fn an_out_of_date_single_record_is_not_saved_over_the_other_change() {
    let mut shell = at_settings_form();
    set(&mut shell, "default_language", json!("es")).unwrap();
    assert_eq!(enabled(&shell, Action::Save), Some(true));
    assert_eq!(change(&mut shell, "tenant_settings", ""), vec![]);
    let text = "This record was changed on the server. Discard to load the new version, then make your changes again.";
    let notice = Notice { level: NoticeLevel::Error, text: text.to_owned() };
    assert_eq!(shell.snapshot().notice, Some(notice));
    assert_eq!(enabled(&shell, Action::Save), Some(false));
    assert_eq!(invoke(&mut shell, Action::Save), Err(CommandError::NotAvailable(Action::Save)));
    let read = Request::ReadSingle { path: "tenant-settings".to_owned() };
    assert_eq!(invoke(&mut shell, Action::Discard).unwrap(), vec![effect(5, read)]);
    let newer = record(body(json!({"default_language": "fr"})));
    assert_eq!(answer(&mut shell, 5, newer), vec![]);
    set(&mut shell, "default_language", json!("es")).unwrap();
    assert_eq!(enabled(&shell, Action::Save), Some(true));
}

fn single_changed_notice() -> Option<Notice> {
    let text = "This record was changed on the server. Discard to load the new version, then make your changes again.";
    Some(Notice { level: NoticeLevel::Error, text: text.to_owned() })
}

#[test]
fn a_left_write_that_lands_makes_the_same_record_open_again_stale() {
    let mut shell = left_during_a_save();
    open(&mut shell, "ACME").unwrap();
    assert_eq!(answer(&mut shell, 7, record(acme())), vec![]);
    let mut stored = acme();
    stored.insert("employees".to_owned(), json!(40));
    // No drafts: the form reads its record again.
    assert_eq!(answer(&mut shell, 6, record(stored)), vec![effect(8, read_acme())]);
}

#[test]
fn a_left_write_of_a_single_record_holds_back_the_save_of_the_one_reopened() {
    let mut shell = at_settings_form();
    set(&mut shell, "default_language", json!("es")).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![]);
    open(&mut shell, "tenant_settings").unwrap();
    let described = Answer::Described(Box::new(crate::support::settings_description()));
    let read = Request::ReadSingle { path: "tenant-settings".to_owned() };
    assert_eq!(answer(&mut shell, 6, described), vec![effect(7, read)]);
    let loaded = record(body(json!({"default_language": "en"})));
    assert_eq!(answer(&mut shell, 7, loaded), vec![]);
    set(&mut shell, "default_language", json!("de")).unwrap();
    assert_eq!(enabled(&shell, Action::Save), Some(true));
    assert_eq!(fail(&mut shell, 5, Failure::OutcomeUnknown), vec![]);
    assert_eq!(shell.snapshot().notice, single_changed_notice());
    assert_eq!(enabled(&shell, Action::Save), Some(false));
}

#[test]
fn a_read_that_fails_leaves_a_single_record_stale() {
    let mut shell = at_settings_form();
    set(&mut shell, "default_language", json!("es")).unwrap();
    assert_eq!(change(&mut shell, "tenant_settings", ""), vec![]);
    let read = Request::ReadSingle { path: "tenant-settings".to_owned() };
    assert_eq!(invoke(&mut shell, Action::Discard).unwrap(), vec![effect(5, read)]);
    assert_eq!(fail(&mut shell, 5, Failure::Unreachable), vec![]);
    set(&mut shell, "default_language", json!("de")).unwrap();
    // The old record is still loaded and not known current: it must not be written whole.
    assert_eq!(enabled(&shell, Action::Save), Some(false));
}

#[test]
fn a_read_that_fails_leaves_a_named_record_stale() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    assert_eq!(change(&mut shell, "company", "ACME"), vec![]);
    assert_eq!(invoke(&mut shell, Action::Discard).unwrap(), vec![effect(6, read_acme())]);
    assert_eq!(fail(&mut shell, 6, Failure::Unreachable), vec![]);
    set(&mut shell, "employees", json!(40)).unwrap();
    // Still stale: undoing the last draft reads the record again.
    assert_eq!(set(&mut shell, "employees", json!(12)), Ok(vec![effect(7, read_acme())]));
}

#[test]
fn a_change_announced_while_a_read_is_out_reads_again_after_it() {
    let mut shell = at_acme_form(all_rights());
    assert_eq!(invoke(&mut shell, Action::Reload).unwrap(), vec![effect(6, read_acme())]);
    assert_eq!(change(&mut shell, "company", "ACME"), vec![]);
    assert_eq!(answer(&mut shell, 6, record(acme())), vec![effect(7, read_acme())]);
    assert_eq!(answer(&mut shell, 7, record(acme())), vec![]);
    assert!(!shell.snapshot().busy);
}
