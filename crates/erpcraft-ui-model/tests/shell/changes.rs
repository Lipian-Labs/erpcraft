// SPDX-License-Identifier: AGPL-3.0-only
//! Changes the feed announces: a list loads its first page again (once, however many come), an
//! unedited form reads its record again, an edited one keeps its edits and says so, a deleted
//! record's form goes back to the list, and a list behind a form loads again when Back returns.

use erpcraft_ui_model::{
    Action, Answer, ChangeKind, Effect, Event, Notice, NoticeLevel, Request, Route, Shell,
};
use serde_json::json;

use crate::support::{
    acme, all_rights, answer, at_acme_form, at_company_list, effect, globex, invoke, set, value_of,
};

fn change(shell: &mut Shell, record_type: &str, name: &str) -> Vec<Effect> {
    changed(shell, (record_type, name), ChangeKind::Updated)
}

fn changed(shell: &mut Shell, (record_type, name): (&str, &str), kind: ChangeKind) -> Vec<Effect> {
    shell.handle(Event::Changed {
        record_type: record_type.to_owned(),
        name: name.to_owned(),
        change: kind,
    })
}

fn first_page() -> Request {
    Request::List { path: "companies".to_owned(), cursor: None }
}

fn read_acme() -> Request {
    Request::Read { path: "companies".to_owned(), name: "ACME".to_owned() }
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
    assert_eq!(answer(&mut shell, 6, Answer::Record(newer)), vec![]);
    assert_eq!(value_of(&shell, "employees"), json!(13));
    assert_eq!(shell.snapshot().notice, None);
}

#[test]
fn an_edited_form_keeps_its_edits_and_says_the_record_changed() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    assert_eq!(change(&mut shell, "company", "ACME"), vec![]);
    let text = "This record was changed on the server. Save to write your changes over it, or Discard to load the new version.";
    let notice = Notice { level: NoticeLevel::Error, text: text.to_owned() };
    assert_eq!(shell.snapshot().notice, Some(notice));
    assert_eq!(value_of(&shell, "employees"), json!(40));
    // Discard loads the version on the server.
    assert_eq!(invoke(&mut shell, Action::Discard).unwrap(), vec![effect(6, read_acme())]);
    let mut newer = acme();
    newer.insert("employees".to_owned(), json!(13));
    assert_eq!(answer(&mut shell, 6, Answer::Record(newer)), vec![]);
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
