// SPDX-License-Identifier: AGPL-3.0-only
//! The change feed and ids: a form matches a change by its record's id once it knows it, by
//! name before; a change seen while a new record's save is out counts once the answer names
//! that record; and the feed's reset puts every list and form out of date.

use erpcraft_ui_model::{
    Action, ChangeKind, Effect, Event, Notice, NoticeLevel, RecordTarget, Request, Shell,
};
use serde_json::json;

use crate::support::{
    acme, all_rights, answer, at_acme_form, at_company_list, at_home, body, effect, invoke, open,
    read_acme, record, set, value_of,
};

fn change(shell: &mut Shell, id: Option<i64>, name: &str) -> Vec<Effect> {
    shell.handle(Event::Changed {
        record_type: "company".to_owned(),
        id,
        name: name.to_owned(),
        change: ChangeKind::Updated,
    })
}

pub fn first_page() -> Request {
    Request::List { path: "companies".to_owned(), cursor: None }
}

#[test]
fn a_form_that_knows_its_id_matches_a_change_by_id_not_by_name() {
    let mut renamed = at_acme_form(all_rights());
    assert_eq!(change(&mut renamed, Some(1), "ACME-NEW"), vec![effect(6, read_acme())]);

    let mut reused = at_acme_form(all_rights());
    assert_eq!(change(&mut reused, Some(2), "ACME"), vec![]);
    assert!(!reused.snapshot().busy);
}

#[test]
fn a_form_that_does_not_know_its_id_yet_matches_by_name() {
    let mut shell = at_company_list(all_rights());
    open(&mut shell, "ACME").unwrap();
    assert_eq!(change(&mut shell, Some(1), "ACME"), vec![]);
    // The read was asked before the change: read again, now by the id that came with it.
    assert_eq!(answer(&mut shell, 5, record(acme())), vec![effect(6, read_acme())]);
}

/// At a new Company's form, Initech's create sent as request 5.
pub fn creating_initech() -> Shell {
    let mut shell = at_company_list(all_rights());
    invoke(&mut shell, Action::New).unwrap();
    set(&mut shell, "company_name", json!("Initech")).unwrap();
    set(&mut shell, "abbr", json!("IN")).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    shell
}

pub fn initech() -> erpcraft_ui_model::Answer {
    record(body(json!({"id": 3, "name": "INITECH", "company_name": "Initech", "abbr": "IN"})))
}

#[test]
fn a_change_seen_during_a_create_counts_once_the_answer_names_its_record() {
    let mut shell = creating_initech();
    assert_eq!(change(&mut shell, Some(3), "INITECH"), vec![]);
    let read = Request::Read { path: "companies".to_owned(), record: RecordTarget::Id(3) };
    assert_eq!(answer(&mut shell, 5, initech()), vec![effect(6, read)]);

    let mut other = creating_initech();
    assert_eq!(change(&mut other, Some(4), "UMBRELLA"), vec![]);
    assert_eq!(answer(&mut other, 5, initech()), vec![]);
}

#[test]
fn a_reset_reloads_the_open_list() {
    let mut shell = at_company_list(all_rights());
    assert_eq!(shell.handle(Event::Reset), vec![effect(5, first_page())]);
}

#[test]
fn a_reset_reads_an_unedited_form_again_and_the_list_behind_when_back_returns() {
    let mut shell = at_acme_form(all_rights());
    assert_eq!(shell.handle(Event::Reset), vec![effect(6, read_acme())]);
    assert_eq!(answer(&mut shell, 6, record(acme())), vec![]);
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![effect(7, first_page())]);
}

#[test]
fn a_reset_keeps_an_edited_forms_drafts_and_says_so() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    assert_eq!(shell.handle(Event::Reset), vec![]);
    let text = "This record was changed on the server. Your changes are kept: saving will load the new version under them first, and Discard drops them.";
    let notice = Notice { level: NoticeLevel::Error, text: text.to_owned() };
    assert_eq!(shell.snapshot().notice, Some(notice));
    assert_eq!(value_of(&shell, "employees"), json!(40));
    assert_eq!(invoke(&mut shell, Action::Discard).unwrap(), vec![effect(6, read_acme())]);
}

#[test]
fn a_reset_leaves_home_and_a_new_form_as_they_are() {
    let mut home = at_home(all_rights());
    let before = home.snapshot();
    assert_eq!(home.handle(Event::Reset), vec![]);
    assert_eq!(home.snapshot(), before);

    let mut new = at_company_list(all_rights());
    invoke(&mut new, Action::New).unwrap();
    let before = new.snapshot();
    assert_eq!(new.handle(Event::Reset), vec![]);
    assert_eq!(new.snapshot(), before);
    // The list behind is out of date all the same.
    assert_eq!(invoke(&mut new, Action::Back).unwrap(), vec![effect(5, first_page())]);
}
