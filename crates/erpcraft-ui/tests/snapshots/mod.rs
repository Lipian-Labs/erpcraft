// SPDX-License-Identifier: AGPL-3.0-only
//! Snapshots written out by hand: a company's form, the list of companies, the sign-in form, and
//! the sign-in form with a provider and while it waits for the browser, with the helpers they
//! are built from. The views' tests (`tests/screens`) and the pictures (`tests/pictures`) both
//! include this module, so each of them must use every function here, itself or through
//! another one: an unused one is a warning in that crate.

use erpcraft_api::FieldKind;
use erpcraft_ui_model::{
    Action, ActionState, ColumnState, FieldState, Notice, NoticeLevel, Route, RowState,
    SectionState, Snapshot, TableContent, TableState,
};
use serde_json::{Value, json};

/// An empty field that may be changed and need not be filled.
pub fn field(name: &str, label: &str, kind: FieldKind) -> FieldState {
    FieldState {
        name: name.to_owned(),
        label: label.to_owned(),
        kind,
        value: Value::Null,
        required: false,
        read_only: false,
        secret: false,
        sensitive: false,
        scannable: false,
        error: None,
    }
}

/// An action as a screen lists it.
pub fn action(action: Action, label: &str, enabled: bool) -> ActionState {
    ActionState { action, label: label.to_owned(), enabled }
}

/// A company's form: a name, an abbreviation, a head count, a checkbox; Save, Discard and a
/// disabled Delete.
pub fn company_form() -> Snapshot {
    Snapshot {
        route: Route::Form { record_type: "company".to_owned(), name: Some("Acme Ltd".to_owned()) },
        title: "Acme Ltd".to_owned(),
        busy: false,
        notice: None,
        sections: vec![SectionState {
            label: Some("Details".to_owned()),
            fields: vec![
                FieldState {
                    value: json!("Acme Ltd"),
                    ..field("company_name", "Company name", FieldKind::Data { max_length: 140 })
                },
                field("abbr", "Abbreviation", FieldKind::Data { max_length: 10 }),
                field("employees", "Employees", FieldKind::Int),
                FieldState {
                    value: json!(true),
                    ..field("is_group", "Is group", FieldKind::Check { default: false })
                },
            ],
        }],
        table: None,
        actions: vec![
            action(Action::Save, "Save", true),
            action(Action::Discard, "Discard", true),
            action(Action::Delete, "Delete", false),
        ],
    }
}

/// The list of companies: two rows.
pub fn company_list() -> Snapshot {
    let row = |key: &str, abbr: &str| RowState {
        key: key.to_owned(),
        cells: vec![json!(key), json!(abbr)],
    };
    Snapshot {
        route: Route::List { record_type: "company".to_owned() },
        title: "Companies".to_owned(),
        busy: false,
        notice: None,
        sections: Vec::new(),
        table: Some(TableState {
            columns: vec![
                ColumnState {
                    field: "name".to_owned(),
                    label: "Name".to_owned(),
                    kind: FieldKind::Data { max_length: 140 },
                },
                ColumnState {
                    field: "abbr".to_owned(),
                    label: "Abbreviation".to_owned(),
                    kind: FieldKind::Data { max_length: 10 },
                },
            ],
            rows: vec![row("Acme Ltd", "AC"), row("Globex", "GX")],
            has_more: false,
            content: TableContent::Rows,
        }),
        actions: vec![action(Action::New, "New", true)],
    }
}

/// The sign-in form.
pub fn sign_in_form() -> Snapshot {
    Snapshot {
        route: Route::SignIn,
        title: "Sign in".to_owned(),
        busy: false,
        notice: None,
        sections: vec![SectionState {
            label: None,
            fields: vec![
                field("tenant", "Tenant", FieldKind::Data { max_length: 140 }),
                field("email", "Email", FieldKind::Data { max_length: 140 }),
                FieldState {
                    secret: true,
                    ..field("password", "Password", FieldKind::Data { max_length: 140 })
                },
            ],
        }],
        table: None,
        actions: vec![action(Action::SignIn, "Sign in", true)],
    }
}

/// The sign-in form for a tenant whose provider, Contoso, comes before the password (passwords
/// are off but for local administrators).
pub fn sign_in_with_provider() -> Snapshot {
    let mut snapshot = sign_in_form();
    let mut fields = snapshot.sections.iter_mut().flat_map(|section| section.fields.iter_mut());
    if let Some(tenant) = fields.next() {
        tenant.value = json!("acme");
    }
    snapshot.actions = vec![
        action(Action::SignInWithProvider, "Sign in with Contoso", true),
        action(Action::SignIn, "Sign in with password", false),
    ];
    snapshot
}

/// The same form while the browser is out: busy, saying so, and offering Cancel.
pub fn waiting_for_browser() -> Snapshot {
    let mut snapshot = sign_in_with_provider();
    snapshot.busy = true;
    snapshot.notice = Some(Notice {
        level: NoticeLevel::Info,
        text: "Your browser has opened your organisation's sign-in page. Sign in there, then come back to this window. Cancel stops waiting.".to_owned(),
    });
    for state in &mut snapshot.actions {
        state.enabled = false;
    }
    snapshot.actions.push(action(Action::Cancel, "Cancel", true));
    snapshot
}
