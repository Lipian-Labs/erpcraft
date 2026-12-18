// SPDX-License-Identifier: AGPL-3.0-only
//! Moving between screens: home to a list to a form and back, paging, signing out, a session
//! that ends, an unreachable server, answers that come too late, a single record type, and
//! whether a table with no rows is still loading, empty or failed.

use erpcraft_api::Rights;
use erpcraft_ui_model::{
    Action, Answer, ColumnState, CommandError, Event, Failure, FieldState, Notice, NoticeLevel,
    Request, RequestId, Route, RowState, SectionState, Shell, Snapshot, TableContent, TableState,
};
use serde_json::json;

use crate::support::{
    acme_sections, act, all_rights, answer, at_acme_form, at_company_list, at_home, body,
    currency_link, data, effect, enabled, fail, field, invoke, open, read_acme, reader, record,
    set, settings_description,
};

fn company_row(key: &str, company_name: &str, currency: &str) -> RowState {
    RowState { key: key.to_owned(), cells: vec![json!(key), json!(company_name), json!(currency)] }
}

fn company_columns() -> Vec<ColumnState> {
    let column = |field: &str, label: &str, kind| ColumnState {
        field: field.to_owned(),
        label: label.to_owned(),
        kind,
    };
    vec![
        column("name", "Name", data(140)),
        column("company_name", "Company Name", data(140)),
        column("default_currency", "Default Currency", currency_link()),
    ]
}

fn unreachable() -> Option<Notice> {
    Some(Notice {
        level: NoticeLevel::Error,
        text: "The server could not be reached. Check the connection and try again.".to_owned(),
    })
}

#[test]
fn home_opens_a_list_and_the_list_opens_a_form() {
    let list = at_company_list(all_rights());
    let expected_list = Snapshot {
        route: Route::List { record_type: "company".to_owned() },
        title: "Companies".to_owned(),
        busy: false,
        notice: None,
        sections: vec![],
        table: Some(TableState {
            columns: company_columns(),
            rows: vec![
                company_row("ACME", "Acme Ltd", "EUR"),
                company_row("GLOBEX", "Globex Corp", "USD"),
            ],
            has_more: true,
            content: TableContent::Rows,
        }),
        actions: vec![
            act(Action::Back, "Back", true),
            act(Action::Reload, "Reload", true),
            act(Action::New, "New", true),
            act(Action::LoadMore, "Load more", true),
            act(Action::SignOut, "Sign out", true),
        ],
    };
    assert_eq!(list.snapshot(), expected_list);

    let form = at_acme_form(all_rights());
    let expected_form = Snapshot {
        route: Route::Form { record_type: "company".to_owned(), name: Some("ACME".to_owned()) },
        title: "Company: ACME".to_owned(),
        busy: false,
        notice: None,
        sections: acme_sections(),
        table: None,
        actions: vec![
            act(Action::Back, "Back", true),
            act(Action::Reload, "Reload", true),
            act(Action::Save, "Save", false),
            act(Action::Discard, "Discard", false),
            act(Action::Delete, "Delete", true),
            act(Action::SignOut, "Sign out", true),
        ],
    };
    assert_eq!(form.snapshot(), expected_form);
}

#[test]
fn a_list_waits_for_its_description_before_it_has_a_table() {
    let mut shell = at_home(all_rights());
    open(&mut shell, "company").unwrap();
    let opening = shell.snapshot();
    assert_eq!(opening.route, Route::List { record_type: "company".to_owned() });
    assert_eq!(opening.title, "Company");
    assert!(opening.busy);
    assert_eq!(opening.table, None);
    assert_eq!(open(&mut shell, "nothing"), Err(CommandError::Busy));
}

#[test]
fn back_follows_the_history_and_keeps_what_was_loaded() {
    let mut shell = at_acme_form(all_rights());
    let list = at_company_list(all_rights()).snapshot();
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![]);
    assert_eq!(shell.snapshot(), list);
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![]);
    assert_eq!(shell.snapshot(), at_home(all_rights()).snapshot());
    assert_eq!(enabled(&shell, Action::Back), None);
    assert_eq!(invoke(&mut shell, Action::Back), Err(CommandError::NotAvailable(Action::Back)));
}

#[test]
fn an_answer_the_shell_no_longer_waits_for_changes_nothing_but_a_session_that_ended() {
    let mut shell = at_home(all_rights());
    open(&mut shell, "company").unwrap();
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![]);
    let home = shell.snapshot();
    assert!(!home.busy);
    let late = Answer::Described(Box::new(crate::support::company_description(all_rights())));
    assert_eq!(answer(&mut shell, 3, late), vec![]);
    // A request never made is not this session's.
    assert_eq!(fail(&mut shell, 99, Failure::SignedOut), vec![]);
    assert_eq!(shell.snapshot(), home);
    // One this session made and left with Back is: its session ended, so this one did.
    assert_eq!(fail(&mut shell, 3, Failure::SignedOut), vec![]);
    assert_eq!(shell.snapshot().route, Route::SignIn);
}

#[test]
fn while_busy_only_back_and_sign_out_are_taken() {
    let mut shell = at_acme_form(all_rights());
    assert_eq!(invoke(&mut shell, Action::Reload).unwrap(), vec![effect(6, read_acme())]);
    let busy = shell.snapshot();
    assert!(busy.busy);
    assert_eq!(set(&mut shell, "employees", json!(3)), Err(CommandError::Busy));
    assert_eq!(invoke(&mut shell, Action::Reload), Err(CommandError::Busy));
    assert_eq!(invoke(&mut shell, Action::Delete), Err(CommandError::Busy));
    assert_eq!(shell.snapshot(), busy);
    let usable: Vec<Action> =
        busy.actions.iter().filter(|state| state.enabled).map(|state| state.action).collect();
    assert_eq!(usable, vec![Action::Back, Action::SignOut]);
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![]);
    assert!(!shell.snapshot().busy);
}

#[test]
fn signing_out_returns_to_sign_in_whatever_the_answer() {
    let mut shell = at_acme_form(all_rights());
    assert_eq!(invoke(&mut shell, Action::SignOut).unwrap(), vec![effect(6, Request::SignOut)]);
    let out = shell.snapshot();
    assert_eq!(out.route, Route::SignIn);
    assert!(out.busy);
    assert_eq!(set(&mut shell, "tenant", json!("acme")), Err(CommandError::Busy));
    assert_eq!(answer(&mut shell, 6, Answer::SessionEnded { revoked: true }), vec![]);
    assert_eq!(shell.snapshot(), Shell::new().snapshot());

    // Not known to have ended on the server: said so, and the form can still be used.
    let unconfirmed = Some(Notice {
        level: NoticeLevel::Info,
        text: "You are signed out here. The server could not confirm that the session ended; it ends by itself when it expires.".to_owned(),
    });
    let outcomes = [
        Ok(Answer::SessionEnded { revoked: false }),
        Err(Failure::Unreachable),
        Err(Failure::OutcomeUnknown),
    ];
    for outcome in outcomes {
        let mut again = at_home(all_rights());
        assert_eq!(invoke(&mut again, Action::SignOut).unwrap(), vec![effect(3, Request::SignOut)]);
        let event = Event::Answered { id: RequestId(3), outcome: outcome.clone() };
        assert_eq!(again.handle(event), vec![], "{outcome:?}");
        let expected = Snapshot { notice: unconfirmed.clone(), ..Shell::new().snapshot() };
        assert_eq!(again.snapshot(), expected, "{outcome:?}");
        assert_eq!(set(&mut again, "tenant", json!("acme")), Ok(vec![]));
    }
}

#[test]
fn a_session_that_ended_returns_to_sign_in_with_a_notice() {
    let mut shell = at_company_list(all_rights());
    invoke(&mut shell, Action::LoadMore).unwrap();
    assert_eq!(fail(&mut shell, 5, Failure::SignedOut), vec![]);
    let notice =
        Notice { level: NoticeLevel::Error, text: "Your session has ended. Sign in again.".into() };
    let expected = Snapshot { notice: Some(notice), ..Shell::new().snapshot() };
    assert_eq!(shell.snapshot(), expected);
}

#[test]
fn an_unreachable_server_keeps_the_screen_and_reload_asks_again() {
    let mut shell = at_company_list(all_rights());
    let before = shell.snapshot();
    let first = Request::List { path: "companies".to_owned(), cursor: None };
    assert_eq!(invoke(&mut shell, Action::Reload).unwrap(), vec![effect(5, first.clone())]);
    assert_eq!(fail(&mut shell, 5, Failure::Unreachable), vec![]);
    assert_eq!(shell.snapshot(), Snapshot { notice: unreachable(), ..before });
    assert_eq!(invoke(&mut shell, Action::Reload).unwrap(), vec![effect(6, first)]);
    assert_eq!(shell.snapshot().notice, None);
}

#[test]
fn a_description_that_did_not_come_is_asked_for_again() {
    let mut shell = at_home(all_rights());
    open(&mut shell, "company").unwrap();
    assert_eq!(fail(&mut shell, 3, Failure::Unreachable), vec![]);
    assert_eq!(shell.snapshot().notice, unreachable());
    assert_eq!(enabled(&shell, Action::New), None);
    let describe = Request::Describe { record_type: "company".to_owned() };
    assert_eq!(invoke(&mut shell, Action::Reload).unwrap(), vec![effect(4, describe)]);
}

#[test]
fn request_ids_count_up_from_one_in_each_shell() {
    let mut first = crate::support::filled_sign_in();
    let mut second = crate::support::filled_sign_in();
    assert_eq!(invoke(&mut first, Action::SignIn).unwrap()[0].id.0, 1);
    assert_eq!(invoke(&mut second, Action::SignIn).unwrap()[0].id.0, 1);
    assert_eq!(answer(&mut first, 1, Answer::SignedIn)[0].id.0, 2);
}

#[test]
fn load_more_adds_the_next_page_while_there_is_one() {
    let mut shell = at_company_list(all_rights());
    let next = Request::List { path: "companies".to_owned(), cursor: Some("c2".to_owned()) };
    assert_eq!(invoke(&mut shell, Action::LoadMore).unwrap(), vec![effect(5, next)]);
    let initech = body(json!({"id": 3, "name": "INITECH", "company_name": "Initech"}));
    let page = Answer::Page { records: vec![initech], cursor: None };
    assert_eq!(answer(&mut shell, 5, page), vec![]);
    let table = shell.snapshot().table.unwrap();
    let rows = vec![
        company_row("ACME", "Acme Ltd", "EUR"),
        company_row("GLOBEX", "Globex Corp", "USD"),
        RowState {
            key: "INITECH".to_owned(),
            cells: vec![json!("INITECH"), json!("Initech"), json!(null)],
        },
    ];
    let content = TableContent::Rows;
    let expected = TableState { columns: company_columns(), rows, has_more: false, content };
    assert_eq!(table, expected);
    assert_eq!(enabled(&shell, Action::LoadMore), Some(false));
    assert_eq!(
        invoke(&mut shell, Action::LoadMore),
        Err(CommandError::NotAvailable(Action::LoadMore))
    );
}

#[test]
fn there_is_no_new_without_the_create_right() {
    let mut shell = at_company_list(Rights { write: true, ..reader() });
    let listed: Vec<Action> = shell.snapshot().actions.iter().map(|state| state.action).collect();
    assert_eq!(listed, vec![Action::Back, Action::Reload, Action::LoadMore, Action::SignOut]);
    assert_eq!(invoke(&mut shell, Action::New), Err(CommandError::NotAvailable(Action::New)));
    assert_eq!(open(&mut shell, "NOBODY"), Err(CommandError::NoSuchRow("NOBODY".into())));
}

#[test]
fn a_single_record_type_opens_its_form_directly() {
    let mut shell = at_home(all_rights());
    let describe = Request::Describe { record_type: "tenant_settings".to_owned() };
    assert_eq!(open(&mut shell, "tenant_settings").unwrap(), vec![effect(3, describe)]);
    let opening = shell.snapshot();
    assert_eq!(opening.route, Route::Form { record_type: "tenant_settings".into(), name: None });
    assert_eq!((opening.busy, opening.sections), (true, vec![]));
    let described = Answer::Described(Box::new(settings_description()));
    let read = Request::ReadSingle { path: "tenant-settings".to_owned() };
    assert_eq!(answer(&mut shell, 3, described), vec![effect(4, read)]);
    let loaded = record(body(json!({"default_language": "en"})));
    assert_eq!(answer(&mut shell, 4, loaded), vec![]);
    let language = FieldState {
        value: json!("en"),
        ..field("default_language", "Default Language", data(35))
    };
    let expected = Snapshot {
        route: Route::Form { record_type: "tenant_settings".to_owned(), name: None },
        title: "Tenant Settings".to_owned(),
        busy: false,
        notice: None,
        sections: vec![SectionState { label: None, fields: vec![language] }],
        table: None,
        actions: vec![
            act(Action::Back, "Back", true),
            act(Action::Reload, "Reload", true),
            act(Action::Save, "Save", false),
            act(Action::Discard, "Discard", false),
            act(Action::SignOut, "Sign out", true),
        ],
    };
    assert_eq!(shell.snapshot(), expected);

    set(&mut shell, "default_language", json!("es")).unwrap();
    // The server sent no version: the record is written unchecked.
    let replace = Request::ReplaceSingle {
        path: "tenant-settings".to_owned(),
        body: body(json!({"default_language": "es"})),
        expect: None,
    };
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(5, replace)]);
    let saved = record(body(json!({"default_language": "es"})));
    assert_eq!(answer(&mut shell, 5, saved), vec![]);
    let after = shell.snapshot();
    assert_eq!(after.route, Route::Form { record_type: "tenant_settings".into(), name: None });
    assert_eq!(after.notice, Some(Notice { level: NoticeLevel::Info, text: "Saved.".into() }));
    assert_eq!(invoke(&mut shell, Action::Back).unwrap(), vec![]);
    assert_eq!(shell.snapshot().route, Route::Home);
}

/// What the open screen's table has to show, if it has a table.
fn content(shell: &Shell) -> Option<TableContent> {
    shell.snapshot().table.map(|table| table.content)
}

/// At Company's list, its description come and its first page asked for (request 4).
fn at_company_list_loading() -> Shell {
    let mut shell = at_home(all_rights());
    open(&mut shell, "company").unwrap();
    let described = Answer::Described(Box::new(crate::support::company_description(all_rights())));
    let first = Request::List { path: "companies".to_owned(), cursor: None };
    assert_eq!(answer(&mut shell, 3, described), vec![effect(4, first)]);
    shell
}

#[test]
fn a_list_is_loading_until_a_page_comes_and_empty_only_after_one_with_no_rows() {
    let mut shell = at_company_list_loading();
    assert!(shell.snapshot().busy);
    assert_eq!(content(&shell), Some(TableContent::Loading));
    let page = Answer::Page { records: vec![], cursor: None };
    assert_eq!(answer(&mut shell, 4, page), vec![]);
    assert!(!shell.snapshot().busy);
    assert_eq!(content(&shell), Some(TableContent::Empty));
    // Loading again is not empty either, until the new page has come.
    invoke(&mut shell, Action::Reload).unwrap();
    assert_eq!(content(&shell), Some(TableContent::Loading));
}

#[test]
fn a_list_whose_first_page_failed_is_failed_not_empty() {
    let mut shell = at_company_list_loading();
    assert_eq!(fail(&mut shell, 4, Failure::Unreachable), vec![]);
    let failed = shell.snapshot();
    assert_eq!(failed.notice, unreachable());
    assert_eq!(failed.table.map(|table| table.content), Some(TableContent::Failed));
    invoke(&mut shell, Action::Reload).unwrap();
    assert_eq!(content(&shell), Some(TableContent::Loading));
}

#[test]
fn home_is_loading_until_its_record_types_come() {
    let mut shell = crate::support::filled_sign_in();
    invoke(&mut shell, Action::SignIn).unwrap();
    assert_eq!(answer(&mut shell, 1, Answer::SignedIn), vec![effect(2, Request::RecordTypes)]);
    assert_eq!(content(&shell), Some(TableContent::Loading));
    assert_eq!(answer(&mut shell, 2, Answer::RecordTypes(vec![])), vec![]);
    assert_eq!(content(&shell), Some(TableContent::Empty));
}
