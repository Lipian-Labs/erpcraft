// SPDX-License-Identifier: AGPL-3.0-only
//! A record's form: editing, saving only what changed, creating, validation refusals, Discard,
//! Delete, rights and field access, field types, grids.

use erpcraft_api::{ApiError, ErrorCode, ErrorDetail, FieldKind, Rights};
use erpcraft_ui_model::{
    Action, Answer, CommandError, Failure, FieldState, Notice, NoticeLevel, Request, Route,
    SectionState,
};
use serde_json::{Value, json};

use crate::support::{
    acme, acme_sections, act, addresses_table, all_rights, answer, at_acme_form, at_company_list,
    body, currency_link, data, effect, enabled, fail, field, field_of, invoke, nested, reader, set,
    status_select, value_of,
};

fn info(text: &str) -> Option<Notice> {
    Some(Notice { level: NoticeLevel::Info, text: text.to_owned() })
}

fn error(text: &str) -> Option<Notice> {
    Some(Notice { level: NoticeLevel::Error, text: text.to_owned() })
}

#[test]
fn an_edit_and_a_save_send_only_the_changed_field() {
    let mut shell = at_acme_form(all_rights());
    assert_eq!(set(&mut shell, "company_name", json!("Acme Group")).unwrap(), vec![]);
    assert_eq!(value_of(&shell, "company_name"), json!("Acme Group"));
    assert_eq!(enabled(&shell, Action::Save), Some(true));
    assert_eq!(enabled(&shell, Action::Reload), Some(false));
    let update = Request::Update {
        path: "companies".to_owned(),
        name: "ACME".to_owned(),
        changes: body(json!({"company_name": "Acme Group"})),
    };
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(6, update)]);
    assert!(shell.snapshot().busy);
    let mut stored = acme();
    stored.insert("company_name".to_owned(), json!("Acme Group"));
    assert_eq!(answer(&mut shell, 6, Answer::Record(stored)), vec![]);
    let saved = shell.snapshot();
    assert_eq!(saved.notice, info("Saved."));
    assert_eq!(value_of(&shell, "company_name"), json!("Acme Group"));
    assert_eq!(enabled(&shell, Action::Save), Some(false));
    assert_eq!(enabled(&shell, Action::Discard), Some(false));
}

#[test]
fn a_field_set_back_to_its_loaded_value_is_no_change() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    // Not out of date: going back to the loaded value asks for nothing.
    assert_eq!(set(&mut shell, "employees", json!(12)), Ok(vec![]));
    assert_eq!(enabled(&shell, Action::Save), Some(false));
    assert_eq!(enabled(&shell, Action::Discard), Some(false));
    assert_eq!(shell.snapshot().sections, acme_sections());
}

#[test]
fn a_new_record_starts_empty_and_is_created_whole_once_its_required_fields_are_filled() {
    let mut shell = at_company_list(all_rights());
    assert_eq!(invoke(&mut shell, Action::New).unwrap(), vec![]);
    let new = shell.snapshot();
    assert_eq!(new.route, Route::Form { record_type: "company".to_owned(), name: None });
    assert_eq!(new.title, "New Company");
    let main = vec![
        FieldState { required: true, ..field("company_name", "Company Name", data(140)) },
        FieldState { required: true, ..field("abbr", "Abbreviation", data(5)) },
        field("default_currency", "Default Currency", currency_link()),
    ];
    let details = vec![
        field("founded", "Founded", FieldKind::Date),
        field("employees", "Employees", FieldKind::Int),
        FieldState {
            value: json!(false),
            ..field("is_group", "Is Group", FieldKind::Check { default: false })
        },
        field("status", "Status", status_select()),
        FieldState { read_only: true, ..field("lft", "Lft", FieldKind::Int) },
        FieldState { read_only: true, ..field("tax_id", "Tax Id", data(20)) },
        FieldState {
            value: json!([]),
            read_only: true,
            ..field("addresses", "Addresses", addresses_table())
        },
    ];
    let sections = vec![
        SectionState { label: None, fields: main },
        SectionState { label: Some("Details".to_owned()), fields: details },
    ];
    assert_eq!(new.sections, sections);
    let actions = vec![
        act(Action::Back, "Back", true),
        act(Action::Reload, "Reload", false),
        act(Action::Save, "Save", false),
        act(Action::Discard, "Discard", false),
        act(Action::SignOut, "Sign out", true),
    ];
    assert_eq!(new.actions, actions);

    set(&mut shell, "company_name", json!("Initech")).unwrap();
    assert_eq!(enabled(&shell, Action::Save), Some(false));
    set(&mut shell, "abbr", json!("IN")).unwrap();
    assert_eq!(enabled(&shell, Action::Save), Some(true));
    let create = Request::Create {
        path: "companies".to_owned(),
        body: body(json!({
            "company_name": "Initech", "abbr": "IN", "default_currency": null, "founded": null,
            "employees": null, "is_group": false, "status": null
        })),
    };
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(5, create)]);
    let stored = body(json!({"id": 3, "name": "INITECH", "company_name": "Initech", "abbr": "IN"}));
    assert_eq!(answer(&mut shell, 5, Answer::Record(stored)), vec![]);
    let created = shell.snapshot();
    assert_eq!(
        created.route,
        Route::Form { record_type: "company".into(), name: Some("INITECH".into()) }
    );
    assert_eq!(created.title, "Company: INITECH");
    assert_eq!(created.notice, info("Saved."));
    assert_eq!(enabled(&shell, Action::Delete), Some(true));
    // The list behind loads again, since it does not have the new record.
    let first = Request::List { path: "companies".to_owned(), cursor: None };
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![effect(6, first)]);
}

#[test]
fn a_validation_refusal_lands_on_its_fields() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "abbr", json!("ACM")).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    let issue = |field: &str, issue: &str| ErrorDetail { field: field.into(), issue: issue.into() };
    let refusal = ApiError::new(ErrorCode::ValidationFailed, "The record has errors.")
        .with_details(vec![
            issue("abbr", "Already used by another company."),
            issue("addresses[0].street", "Required."),
            issue("unknown_field", "Not allowed."),
        ]);
    assert_eq!(fail(&mut shell, 6, Failure::Refused(refusal)), vec![]);
    let snapshot = shell.snapshot();
    assert_eq!(snapshot.notice, error("The record has errors. unknown_field: Not allowed."));
    let abbr = field_of(&shell, "abbr");
    assert_eq!(
        (abbr.value, abbr.error),
        (json!("ACM"), Some("Already used by another company.".into()))
    );
    assert_eq!(field_of(&shell, "addresses").error, Some("addresses[0].street: Required.".into()));
    assert_eq!(field_of(&shell, "company_name").error, None);
    // Changing the field clears its error; the edit is still there to save.
    set(&mut shell, "abbr", json!("AX")).unwrap();
    assert_eq!(field_of(&shell, "abbr").error, None);
    assert_eq!(enabled(&shell, Action::Save), Some(true));
}

#[test]
fn a_refusal_that_names_no_field_keeps_the_edits() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    let refusal = ApiError::new(ErrorCode::Forbidden, "You may not change this record.");
    assert_eq!(fail(&mut shell, 6, Failure::Refused(refusal)), vec![]);
    assert_eq!(shell.snapshot().notice, error("You may not change this record."));
    assert_eq!(value_of(&shell, "employees"), json!(40));
}

#[test]
fn discard_restores_the_loaded_values() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    set(&mut shell, "status", json!("Dormant")).unwrap();
    assert_eq!(enabled(&shell, Action::Discard), Some(true));
    assert_eq!(invoke(&mut shell, Action::Discard).unwrap(), vec![]);
    assert_eq!(shell.snapshot().sections, acme_sections());
    assert_eq!(enabled(&shell, Action::Discard), Some(false));
}

#[test]
fn without_the_write_right_every_field_is_read_only_and_there_is_no_delete() {
    let mut shell = at_acme_form(reader());
    let snapshot = shell.snapshot();
    let read_only: Vec<SectionState> = acme_sections()
        .into_iter()
        .map(|section| SectionState {
            fields: section
                .fields
                .into_iter()
                .map(|f| FieldState { read_only: true, ..f })
                .collect(),
            ..section
        })
        .collect();
    assert_eq!(snapshot.sections, read_only);
    let listed: Vec<Action> = snapshot.actions.iter().map(|state| state.action).collect();
    let expected =
        vec![Action::Back, Action::Reload, Action::Save, Action::Discard, Action::SignOut];
    assert_eq!(listed, expected);
    assert_eq!(
        set(&mut shell, "company_name", json!("X")),
        Err(CommandError::ReadOnly("company_name".into()))
    );
}

#[test]
fn field_access_makes_a_field_read_only_or_hides_it() {
    let mut shell = at_acme_form(all_rights());
    assert!(field_of(&shell, "tax_id").read_only);
    assert_eq!(
        set(&mut shell, "tax_id", json!("ES9")),
        Err(CommandError::ReadOnly("tax_id".into()))
    );
    assert_eq!(set(&mut shell, "lft", json!(2)), Err(CommandError::ReadOnly("lft".into())));
    // The hidden field, and the section that held only it, are not shown at all.
    let labels: Vec<Option<String>> =
        shell.snapshot().sections.into_iter().map(|s| s.label).collect();
    assert_eq!(labels, vec![None, Some("Details".to_owned())]);
    assert_eq!(
        set(&mut shell, "internal_note", json!("x")),
        Err(CommandError::NoSuchField("internal_note".into()))
    );
}

#[test]
fn a_grid_is_shown_with_its_rows_and_cannot_be_changed_yet() {
    let mut shell = at_acme_form(all_rights());
    let addresses = field_of(&shell, "addresses");
    assert_eq!((addresses.value, addresses.read_only), (json!([{"street": "1 Main St"}]), true));
    assert_eq!(
        set(&mut shell, "addresses", json!([])),
        Err(CommandError::ReadOnly("addresses".into()))
    );
}

#[test]
fn a_value_the_field_type_does_not_take_is_kept_with_an_error_and_holds_the_save_back() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "company_name", json!("Acme Group")).unwrap();
    assert_eq!(enabled(&shell, Action::Save), Some(true));
    let drafts = [
        ("employees", json!("many"), "Enter a whole number."),
        ("employees", json!(2.5), "Enter a whole number."),
        ("founded", json!("2026-02-30"), "Enter a date as YYYY-MM-DD."),
        ("status", json!("Closed"), "Choose one of the options."),
        ("is_group", Value::Null, "Choose yes or no."),
        ("abbr", json!("TOOLONG"), "Enter at most 5 characters."),
        ("default_currency", json!(["EUR"]), "Enter text."),
    ];
    for (name, value, issue) in drafts {
        assert_eq!(set(&mut shell, name, value.clone()), Ok(vec![]), "{name}");
        let shown = field_of(&shell, name);
        assert_eq!((shown.value, shown.error), (value, Some(issue.to_owned())), "{name}");
        assert_eq!(enabled(&shell, Action::Save), Some(false), "{name}");
    }
    assert_eq!(invoke(&mut shell, Action::Save), Err(CommandError::NotAvailable(Action::Save)));
    assert_eq!(invoke(&mut shell, Action::Discard).unwrap(), vec![]);
    assert_eq!(shell.snapshot().sections, acme_sections());
    assert_eq!(
        set(&mut shell, "unknown", json!(1)),
        Err(CommandError::NoSuchField("unknown".into()))
    );
}

#[test]
fn a_draft_fixed_lets_the_save_send_its_saved_form() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!("forty")).unwrap();
    set(&mut shell, "employees", json!(40)).unwrap();
    assert_eq!(field_of(&shell, "employees").error, None);
    set(&mut shell, "default_currency", json!("")).unwrap();
    let update = Request::Update {
        path: "companies".to_owned(),
        name: "ACME".to_owned(),
        changes: body(json!({"employees": 40, "default_currency": null})),
    };
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(6, update)]);
}

#[test]
fn a_value_over_the_cap_is_refused_and_changes_nothing() {
    let mut shell = at_acme_form(all_rights());
    let huge = json!("x".repeat(65_537));
    assert_eq!(
        set(&mut shell, "company_name", huge),
        Err(CommandError::TooLarge("company_name".into()))
    );
    let many = Value::Array(vec![json!(1); 40_000]);
    assert_eq!(set(&mut shell, "employees", many), Err(CommandError::TooLarge("employees".into())));
    assert_eq!(shell.snapshot().sections, acme_sections());
}

#[test]
fn an_emptied_required_field_holds_the_save_back() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "company_name", json!("")).unwrap();
    assert_eq!(value_of(&shell, "company_name"), json!(""));
    assert_eq!(enabled(&shell, Action::Save), Some(false));
    assert_eq!(invoke(&mut shell, Action::Save), Err(CommandError::NotAvailable(Action::Save)));
}

#[test]
fn delete_goes_back_to_the_list_without_the_record() {
    let mut shell = at_acme_form(all_rights());
    let delete = Request::Delete { path: "companies".to_owned(), name: "ACME".to_owned() };
    assert_eq!(invoke(&mut shell, Action::Delete).unwrap(), vec![effect(6, delete)]);
    let first = Request::List { path: "companies".to_owned(), cursor: None };
    assert_eq!(answer(&mut shell, 6, Answer::Done), vec![effect(7, first)]);
    let list = shell.snapshot();
    assert_eq!(list.route, Route::List { record_type: "company".to_owned() });
    assert_eq!(list.notice, info("Deleted."));
    let keys: Vec<String> = list.table.unwrap().rows.into_iter().map(|row| row.key).collect();
    assert_eq!(keys, vec!["GLOBEX".to_owned()]);
}

#[test]
fn there_is_no_delete_without_the_delete_right() {
    let mut shell = at_acme_form(Rights { write: true, ..reader() });
    assert_eq!(enabled(&shell, Action::Delete), None);
    assert_eq!(invoke(&mut shell, Action::Delete), Err(CommandError::NotAvailable(Action::Delete)));
    // Write alone still lets the user edit.
    assert!(!field_of(&shell, "company_name").read_only);
}

#[test]
fn a_value_nested_too_deep_is_refused_before_anything_else() {
    let mut shell = at_acme_form(all_rights());
    assert_eq!(
        set(&mut shell, "company_name", nested(33)),
        Err(CommandError::TooLarge("company_name".into()))
    );
    // Far deeper than the stack would take, were it dropped the usual way.
    assert_eq!(
        set(&mut shell, "no_such_field", nested(200_000)),
        Err(CommandError::TooLarge("no_such_field".into()))
    );
    assert_eq!(shell.snapshot().sections, acme_sections());
    assert_eq!(set(&mut shell, "company_name", nested(32)), Ok(vec![]));
    assert_eq!(field_of(&shell, "company_name").error, Some("Enter text.".to_owned()));
}

#[test]
fn a_save_that_renames_the_record_follows_its_new_name() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "company_name", json!("Acme Group")).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    let mut renamed = acme();
    renamed.insert("name".to_owned(), json!("ACME-GROUP"));
    renamed.insert("company_name".to_owned(), json!("Acme Group"));
    assert_eq!(answer(&mut shell, 6, Answer::Record(renamed)), vec![]);
    let saved = shell.snapshot();
    let route = Route::Form { record_type: "company".into(), name: Some("ACME-GROUP".into()) };
    assert_eq!((saved.route, saved.title), (route, "Company: ACME-GROUP".to_owned()));
    let read = Request::Read { path: "companies".to_owned(), name: "ACME-GROUP".to_owned() };
    assert_eq!(invoke(&mut shell, Action::Reload).unwrap(), vec![effect(7, read)]);
    assert_eq!(answer(&mut shell, 7, Answer::Record(acme())), vec![]);
    // The list still has the old name: it loads again.
    let first = Request::List { path: "companies".to_owned(), cursor: None };
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![effect(8, first)]);
}
