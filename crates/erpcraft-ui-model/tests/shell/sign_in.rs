// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-in form and the home screen it leads to.

use erpcraft_api::{ApiError, ErrorCode, FieldKind, RecordTypeKind, RecordTypeSummary, Rights};
use erpcraft_ui_model::{
    Action, Answer, ColumnState, Command, CommandError, Credentials, Failure, FieldState, Notice,
    NoticeLevel, Request, Route, RowState, SectionState, Shell, Snapshot, TableContent, TableState,
};
use serde_json::{Value, json};

use crate::support::{
    act, all_rights, answer, at_home, company_summary, credentials, data, effect, enabled, fail,
    field, filled_sign_in, invoke, reader, set, settings_summary,
};

fn sign_in_fields(tenant: Value, email: Value) -> Vec<SectionState> {
    let fields = vec![
        FieldState { value: tenant, required: true, ..field("tenant", "Tenant", data(140)) },
        FieldState { value: email, required: true, ..field("email", "Email", data(254)) },
        FieldState { required: true, secret: true, ..field("password", "Password", data(128)) },
    ];
    vec![SectionState { label: None, fields }]
}

#[test]
fn a_new_shell_shows_the_empty_sign_in_form() {
    let expected = Snapshot {
        route: Route::SignIn,
        title: "Sign in".to_owned(),
        busy: false,
        notice: None,
        sections: sign_in_fields(Value::Null, Value::Null),
        table: None,
        actions: vec![act(Action::SignIn, "Sign in", false)],
    };
    assert_eq!(Shell::new().snapshot(), expected);
}

#[test]
fn sign_in_is_enabled_only_when_all_three_fields_are_filled() {
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    set(&mut shell, "email", json!("ana@example.com")).unwrap();
    assert_eq!(enabled(&shell, Action::SignIn), Some(false));
    assert_eq!(invoke(&mut shell, Action::SignIn), Err(CommandError::NotAvailable(Action::SignIn)));
    set(&mut shell, "password", json!("hunter2-hunter2")).unwrap();
    assert_eq!(enabled(&shell, Action::SignIn), Some(true));
    set(&mut shell, "email", json!("")).unwrap();
    assert_eq!(enabled(&shell, Action::SignIn), Some(false));
}

#[test]
fn the_tenants_name_is_sent_without_white_space_at_either_end() {
    let mut shell = filled_sign_in();
    set(&mut shell, "tenant", json!(" \tacme  ltd \n")).unwrap();
    // Inner spaces are part of the name and stay.
    let sent = Credentials { tenant: "acme  ltd".to_owned(), ..credentials() };
    assert_eq!(invoke(&mut shell, Action::SignIn).unwrap(), vec![effect(1, Request::SignIn(sent))]);
}

#[test]
fn a_tenant_name_of_only_white_space_does_not_enable_sign_in() {
    let mut shell = filled_sign_in();
    set(&mut shell, "tenant", json!("  \t ")).unwrap();
    assert_eq!(enabled(&shell, Action::SignIn), Some(false));
}

#[test]
fn a_sign_in_field_keeps_what_was_sent_and_says_what_is_wrong_with_it() {
    let mut shell = filled_sign_in();
    assert_eq!(set(&mut shell, "tenant", json!(7)), Ok(vec![]));
    let too_long = "x".repeat(129);
    assert_eq!(set(&mut shell, "password", json!(too_long)), Ok(vec![]));
    let tenant = FieldState {
        value: json!(7),
        required: true,
        error: Some("Enter text.".to_owned()),
        ..field("tenant", "Tenant", data(140))
    };
    let password = FieldState {
        required: true,
        secret: true,
        sensitive: false,
        error: Some("Enter at most 128 characters.".to_owned()),
        ..field("password", "Password", data(128))
    };
    let fields = &shell.snapshot().sections[0].fields;
    assert_eq!((&fields[0], &fields[2]), (&tenant, &password));
    assert_eq!(enabled(&shell, Action::SignIn), Some(false));
    assert_eq!(invoke(&mut shell, Action::SignIn), Err(CommandError::NotAvailable(Action::SignIn)));
    set(&mut shell, "tenant", json!("acme")).unwrap();
    set(&mut shell, "password", json!("hunter2-hunter2")).unwrap();
    assert_eq!(enabled(&shell, Action::SignIn), Some(true));
}

#[test]
fn a_sign_in_field_refuses_an_unknown_name_and_a_value_over_the_cap() {
    let mut shell = Shell::new();
    assert_eq!(set(&mut shell, "role", json!("x")), Err(CommandError::NoSuchField("role".into())));
    let huge = "x".repeat(65_537);
    assert_eq!(
        set(&mut shell, "password", json!(huge)),
        Err(CommandError::TooLarge("password".into()))
    );
    assert_eq!(shell.snapshot(), Shell::new().snapshot());
}

#[test]
fn a_commands_debug_output_never_holds_a_fields_value() {
    let set_password = Command::SetField { name: "password".to_owned(), value: json!("hunter2") };
    assert_eq!(format!("{set_password:?}"), r#"SetField { name: "password", .. }"#);
    let invoke = Command::Invoke { action: Action::SignIn };
    assert_eq!(format!("{invoke:?}"), "Invoke { action: SignIn }");
    let open = Command::OpenRow { key: "ACME".to_owned() };
    assert_eq!(format!("{open:?}"), r#"OpenRow { key: "ACME" }"#);
}

#[test]
fn signing_in_opens_home_with_the_record_types_the_user_may_read() {
    let mut shell = filled_sign_in();
    assert_eq!(
        invoke(&mut shell, Action::SignIn).unwrap(),
        vec![effect(1, Request::SignIn(credentials()))]
    );
    let busy = shell.snapshot();
    assert!(busy.busy);
    assert_eq!(busy.actions, vec![act(Action::SignIn, "Sign in", false)]);
    assert_eq!(answer(&mut shell, 1, Answer::SignedIn), vec![effect(2, Request::RecordTypes)]);
    assert_eq!(shell.snapshot().route, Route::Home);
    assert!(shell.snapshot().busy);
    let unreadable = renamed(company_summary(Rights { write: true, ..Rights::default() }), "item");
    let owner_only =
        RecordTypeSummary { owner_only: reader(), ..renamed(company_summary(reader()), "note") };
    let unknown = RecordTypeSummary {
        kind: RecordTypeKind::Unknown,
        ..renamed(company_summary(reader()), "board")
    };
    let types =
        vec![unknown, unreadable, company_summary(all_rights()), owner_only, settings_summary()];
    assert_eq!(answer(&mut shell, 2, Answer::RecordTypes(types)), vec![]);
    assert_eq!(shell.snapshot(), home_snapshot());
}

/// `summary` under another name (and label).
fn renamed(summary: RecordTypeSummary, name: &str) -> RecordTypeSummary {
    RecordTypeSummary { name: name.to_owned(), label: name.to_uppercase(), ..summary }
}

fn home_snapshot() -> Snapshot {
    let text_column = |field: &str, label: &str| ColumnState {
        field: field.to_owned(),
        label: label.to_owned(),
        kind: FieldKind::Text,
    };
    let row = |key: &str, label: &str| RowState {
        key: key.to_owned(),
        cells: vec![json!(label), json!(key)],
    };
    Snapshot {
        route: Route::Home,
        title: "Record types".to_owned(),
        busy: false,
        notice: None,
        sections: vec![],
        table: Some(TableState {
            columns: vec![text_column("label", "Record type"), text_column("name", "Name")],
            rows: vec![row("company", "Company"), row("tenant_settings", "Tenant Settings")],
            has_more: false,
            content: TableContent::Rows,
        }),
        actions: vec![
            act(Action::Reload, "Reload", true),
            act(Action::TwoFactor, "Two-factor sign-in", true),
            act(Action::SignOut, "Sign out", true),
        ],
    }
}

#[test]
fn home_is_the_same_after_the_usual_sign_in() {
    assert_eq!(at_home(all_rights()).snapshot(), home_snapshot());
}

#[test]
fn a_refused_sign_in_shows_the_message_and_clears_the_password() {
    let mut shell = filled_sign_in();
    invoke(&mut shell, Action::SignIn).unwrap();
    let refusal = ApiError::new(ErrorCode::Unauthenticated, "Invalid credentials.");
    assert_eq!(fail(&mut shell, 1, Failure::Refused(refusal)), vec![]);
    let expected = Snapshot {
        route: Route::SignIn,
        title: "Sign in".to_owned(),
        busy: false,
        notice: Some(Notice { level: NoticeLevel::Error, text: "Invalid credentials.".to_owned() }),
        sections: sign_in_fields(json!("acme"), json!("ana@example.com")),
        table: None,
        actions: vec![act(Action::SignIn, "Sign in", false)],
    };
    assert_eq!(shell.snapshot(), expected);
    // Typing the password again is enough to try again.
    set(&mut shell, "password", json!("hunter2-hunter2")).unwrap();
    assert_eq!(
        invoke(&mut shell, Action::SignIn).unwrap(),
        vec![effect(2, Request::SignIn(credentials()))]
    );
}

#[test]
fn the_password_is_never_in_a_snapshot_or_in_debug_output() {
    let mut shell = filled_sign_in();
    let secret = "hunter2-hunter2";
    let typed = shell.snapshot();
    assert_eq!(typed.sections[0].fields[2].value, Value::Null);
    assert!(!serde_json::to_string(&typed).unwrap().contains(secret));
    assert!(!format!("{shell:?}").contains(secret));
    let sent = invoke(&mut shell, Action::SignIn).unwrap();
    assert!(!format!("{sent:?}").contains(secret));
    assert!(!format!("{shell:?}").contains(secret));
    assert!(!serde_json::to_string(&shell.snapshot()).unwrap().contains(secret));
}

#[test]
fn nothing_is_typed_or_sent_while_the_sign_in_is_out() {
    let mut shell = filled_sign_in();
    invoke(&mut shell, Action::SignIn).unwrap();
    assert_eq!(set(&mut shell, "tenant", json!("other")), Err(CommandError::Busy));
    assert_eq!(invoke(&mut shell, Action::SignIn), Err(CommandError::Busy));
}

#[test]
fn an_unreachable_server_at_sign_in_says_so() {
    let mut shell = filled_sign_in();
    invoke(&mut shell, Action::SignIn).unwrap();
    assert_eq!(fail(&mut shell, 1, Failure::Unreachable), vec![]);
    let notice = shell.snapshot().notice.unwrap();
    assert_eq!(notice.level, NoticeLevel::Error);
    assert_eq!(notice.text, "The server could not be reached. Check the connection and try again.");
    assert_eq!(shell.snapshot().route, Route::SignIn);
}
