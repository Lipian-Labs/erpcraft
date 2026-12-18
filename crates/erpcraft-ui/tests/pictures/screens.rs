// SPDX-License-Identifier: AGPL-3.0-only
//! The screens the pictures show, each as `erpcraft-ui-model` would give it (its title, its
//! actions and which of them are enabled), filled so that there is something to look at.

use erpcraft_api::FieldKind;
use erpcraft_ui_model::{
    Action, ColumnState, FieldState, Notice, NoticeLevel, Route, RowState, SectionState, Snapshot,
    TableContent, TableState,
};
use serde_json::json;

use crate::snapshots::{
    action, company_form, company_list, field, sign_in_form, sign_in_with_provider,
    waiting_for_browser,
};

/// Every screen, under the name its pictures' files start with.
pub fn all() -> [(&'static str, Snapshot); 8] {
    [
        ("sign-in", sign_in()),
        ("sign-in-provider", sign_in_with_provider()),
        ("sign-in-browser", waiting_for_browser()),
        ("home", home()),
        ("list", list()),
        ("form", form()),
        ("two-factor", two_factor()),
        ("two-factor-required", two_factor_required()),
    ]
}

/// The sign-in form with the password still to type, so it cannot be sent yet.
fn sign_in() -> Snapshot {
    let mut snapshot = sign_in_form();
    for state in snapshot.sections.iter_mut().flat_map(|section| section.fields.iter_mut()) {
        state.required = true;
        match state.name.as_str() {
            "tenant" => state.value = json!("acme"),
            "email" => state.value = json!("clerk@acme.example"),
            _ => {}
        }
    }
    snapshot.actions = vec![action(Action::SignIn, "Sign in", false)];
    snapshot
}

/// The record types the user may see.
fn home() -> Snapshot {
    let column = |field: &str, label: &str| ColumnState {
        field: field.to_owned(),
        label: label.to_owned(),
        kind: FieldKind::Text,
    };
    let row = |name: &str, label: &str| RowState {
        key: name.to_owned(),
        cells: vec![json!(label), json!(name)],
    };
    Snapshot {
        route: Route::Home,
        title: "Record types".to_owned(),
        busy: false,
        notice: None,
        sections: Vec::new(),
        table: Some(TableState {
            columns: vec![column("label", "Record type"), column("name", "Name")],
            rows: vec![
                row("currency", "Currency"),
                row("country", "Country"),
                row("company", "Company"),
                row("tenant_settings", "Tenant Settings"),
                row("role", "Role"),
                row("user", "User"),
            ],
            has_more: false,
            content: TableContent::Rows,
        }),
        actions: vec![
            action(Action::Reload, "Reload", true),
            action(Action::TwoFactor, "Two-factor sign-in", true),
            action(Action::SignOut, "Sign out", true),
        ],
    }
}

/// The list of companies, with more rows to load.
fn list() -> Snapshot {
    let mut snapshot = company_list();
    if let Some(table) = &mut snapshot.table {
        let more = [("Initech", "IN"), ("Sample Foods", "SF"), ("Umbrella Repairs", "UR")];
        table.rows.extend(more.map(|(name, abbr)| RowState {
            key: name.to_owned(),
            cells: vec![json!(name), json!(abbr)],
        }));
        table.has_more = true;
    }
    snapshot.actions = vec![
        action(Action::Back, "Back", true),
        action(Action::Reload, "Reload", true),
        action(Action::New, "New", true),
        action(Action::LoadMore, "Load more", true),
        action(Action::SignOut, "Sign out", true),
    ];
    snapshot
}

/// A company's form being edited: required fields, an abbreviation that is too long (so Save
/// waits, and Reload too while there are changes), a checkbox, and a second section with a date
/// and a select.
fn form() -> Snapshot {
    let mut snapshot = company_form();
    snapshot.title = "Company: Acme Ltd".to_owned();
    for state in snapshot.sections.iter_mut().flat_map(|section| section.fields.iter_mut()) {
        match state.name.as_str() {
            "company_name" => state.required = true,
            "abbr" => {
                state.required = true;
                state.value = json!("ACME-LIMITED");
                state.error = Some("Enter at most 10 characters.".to_owned());
            }
            "employees" => state.value = json!(42),
            _ => {}
        }
    }
    let methods = ["FIFO", "Moving Average"].map(str::to_owned).to_vec();
    snapshot.sections.push(SectionState {
        label: Some("Defaults".to_owned()),
        fields: vec![
            FieldState {
                value: json!("2019-04-01"),
                ..field("date_of_establishment", "Date of establishment", FieldKind::Date)
            },
            FieldState {
                value: json!("Moving Average"),
                ..field(
                    "valuation_method",
                    "Valuation method",
                    FieldKind::Select { options: methods },
                )
            },
        ],
    });
    snapshot.actions = vec![
        action(Action::Back, "Back", true),
        action(Action::Reload, "Reload", false),
        action(Action::Save, "Save", false),
        action(Action::Discard, "Discard", true),
        action(Action::Delete, "Delete", true),
        action(Action::SignOut, "Sign out", true),
    ];
    snapshot
}

/// The two-factor set-up's address, as the server writes it.
const OTPAUTH_URI: &str = concat!(
    "otpauth://totp/ERPCraft:clerk%40acme.example",
    "?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=ERPCraft",
    "&algorithm=SHA1&digits=6&period=30",
);

/// The two-factor screen once the set-up has begun: the secret and its `otpauth://` address shown
/// read-only, the address drawn as a QR code too, the app's first code still to type (so Turn on
/// waits), and Cancel.
fn two_factor() -> Snapshot {
    let shown = |name: &str, label: &str, value: &str| FieldState {
        value: json!(value),
        read_only: true,
        ..field(name, label, FieldKind::Text)
    };
    let code = FieldState {
        required: true,
        ..field("code", "Code from your authenticator app", FieldKind::Data { max_length: 64 })
    };
    Snapshot {
        route: Route::TwoFactor,
        title: "Two-factor sign-in".to_owned(),
        busy: false,
        notice: Some(Notice {
            level: NoticeLevel::Info,
            text: "Scan the QR code with your authenticator app, or type the key into it, or give the app the address below. Then enter the six-digit code the app shows and choose Turn on.".to_owned(),
        }),
        sections: vec![SectionState {
            label: None,
            fields: vec![
                shown(
                    "secret",
                    "Key for your authenticator app",
                    "JBSW Y3DP EHPK 3PXP JBSW Y3DP EHPK 3PXP",
                ),
                FieldState {
                    scannable: true,
                    ..shown("otpauth_uri", "Address for your authenticator app", OTPAUTH_URI)
                },
                code,
            ],
        }],
        table: None,
        actions: vec![
            action(Action::ConfirmTwoFactor, "Turn on", false),
            action(Action::Cancel, "Cancel", true),
        ],
    }
}

/// The two-factor screen as the shell opens it by itself when the person's organisation requires
/// the factor and theirs is off: why they are here, the password a set-up needs still to type
/// (so Set up waits), and Sign out; no Back until the factor is on.
fn two_factor_required() -> Snapshot {
    let password = FieldState {
        required: true,
        secret: true,
        ..field("password", "Password", FieldKind::Data { max_length: 128 })
    };
    Snapshot {
        route: Route::TwoFactor,
        title: "Two-factor sign-in".to_owned(),
        busy: false,
        notice: Some(Notice {
            level: NoticeLevel::Info,
            text: "Your organisation requires two-factor sign-in, and nothing else can be done until it is on: signing in will then also ask for a code from an authenticator app on your phone. Enter your password and choose Set up.".to_owned(),
        }),
        sections: vec![SectionState { label: None, fields: vec![password] }],
        table: None,
        actions: vec![
            action(Action::SetUpTwoFactor, "Set up", false),
            action(Action::SignOut, "Sign out", true),
        ],
    }
}
