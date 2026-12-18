// SPDX-License-Identifier: AGPL-3.0-only
//! Hand-built record types, records and expected screens, and short ways to drive a shell.
//! Nothing here comes from another crate's output: a small Company-like record type and a
//! single settings record type, written out by hand.

use erpcraft_api::{
    FieldAccess, FieldKind, FormField, FormSection, FormView, ListColumn, ListView,
    RecordTypeDescription, RecordTypeKind, RecordTypeSummary, Rights,
};
use erpcraft_ui_model::{
    Action, ActionState, Answer, Command, CommandError, Credentials, Effect, Event, Failure,
    FieldState, RecordBody, RecordTarget, RecordVersion, Request, RequestId, SectionState, Shell,
};
use serde_json::{Value, json};

/// Every right the screens use.
pub fn all_rights() -> Rights {
    Rights { read: true, write: true, create: true, delete: true, ..Rights::default() }
}

/// Read only.
pub fn reader() -> Rights {
    Rights { read: true, ..Rights::default() }
}

pub fn data(max_length: u16) -> FieldKind {
    FieldKind::Data { max_length }
}

pub fn currency_link() -> FieldKind {
    FieldKind::Link { target: "currency".to_owned() }
}

pub fn status_select() -> FieldKind {
    FieldKind::Select { options: vec!["Active".to_owned(), "Dormant".to_owned()] }
}

pub fn addresses_table() -> FieldKind {
    FieldKind::Table { child: "company_address".to_owned() }
}

pub fn company_summary(rights: Rights) -> RecordTypeSummary {
    RecordTypeSummary {
        name: "company".to_owned(),
        label: "Company".to_owned(),
        path: "companies".to_owned(),
        kind: RecordTypeKind::Standalone,
        rights,
        owner_only: Rights::default(),
    }
}

pub fn settings_summary() -> RecordTypeSummary {
    RecordTypeSummary {
        name: "tenant_settings".to_owned(),
        label: "Tenant Settings".to_owned(),
        path: "tenant-settings".to_owned(),
        kind: RecordTypeKind::Single,
        rights: Rights { read: true, write: true, ..Rights::default() },
        owner_only: Rights::default(),
    }
}

fn form_field(name: &str, label: &str, kind: FieldKind) -> FormField {
    FormField {
        name: name.to_owned(),
        label: label.to_owned(),
        kind,
        required: false,
        read_only: false,
        columns: None,
    }
}

/// Company: a name and an abbreviation (both required), a currency, a Details section with one
/// field of each other kind, a field set by ERPCraft (`lft`), one the user may not change
/// (`tax_id`), a grid, and a Private section whose only field the user may not see.
pub fn company_description(rights: Rights) -> RecordTypeDescription {
    let main = vec![
        FormField { required: true, ..form_field("company_name", "Company Name", data(140)) },
        FormField { required: true, ..form_field("abbr", "Abbreviation", data(5)) },
        form_field("default_currency", "Default Currency", currency_link()),
    ];
    let details = vec![
        form_field("founded", "Founded", FieldKind::Date),
        form_field("employees", "Employees", FieldKind::Int),
        form_field("is_group", "Is Group", FieldKind::Check { default: false }),
        form_field("status", "Status", status_select()),
        FormField { read_only: true, ..form_field("lft", "Lft", FieldKind::Int) },
        form_field("tax_id", "Tax Id", data(20)),
        FormField {
            columns: Some(vec![form_field("street", "Street", data(140))]),
            ..form_field("addresses", "Addresses", addresses_table())
        },
    ];
    let private = vec![form_field("internal_note", "Internal Note", FieldKind::Text)];
    RecordTypeDescription {
        name: "company".to_owned(),
        label: "Company".to_owned(),
        path: "companies".to_owned(),
        kind: RecordTypeKind::Standalone,
        rights,
        owner_only: Rights::default(),
        list_view: Some(ListView {
            record_type: "company".to_owned(),
            label: "Companies".to_owned(),
            columns: vec![
                ListColumn { field: "name".to_owned(), label: "Name".to_owned(), kind: data(140) },
                ListColumn {
                    field: "company_name".to_owned(),
                    label: "Company Name".to_owned(),
                    kind: data(140),
                },
                ListColumn {
                    field: "default_currency".to_owned(),
                    label: "Default Currency".to_owned(),
                    kind: currency_link(),
                },
            ],
        }),
        form_view: FormView {
            record_type: "company".to_owned(),
            label: "Company".to_owned(),
            sections: vec![
                FormSection { label: None, fields: main },
                FormSection { label: Some("Details".to_owned()), fields: details },
                FormSection { label: Some("Private".to_owned()), fields: private },
            ],
        },
        fields: vec![
            FieldAccess { field: "tax_id".to_owned(), read: true, write: false },
            FieldAccess { field: "internal_note".to_owned(), read: false, write: false },
        ],
    }
}

/// Tenant Settings: one record per tenant, one field.
pub fn settings_description() -> RecordTypeDescription {
    RecordTypeDescription {
        name: "tenant_settings".to_owned(),
        label: "Tenant Settings".to_owned(),
        path: "tenant-settings".to_owned(),
        kind: RecordTypeKind::Single,
        rights: Rights { read: true, write: true, ..Rights::default() },
        owner_only: Rights::default(),
        list_view: None,
        form_view: FormView {
            record_type: "tenant_settings".to_owned(),
            label: "Tenant Settings".to_owned(),
            sections: vec![FormSection {
                label: None,
                fields: vec![form_field("default_language", "Default Language", data(35))],
            }],
        },
        fields: Vec::new(),
    }
}

pub fn body(value: Value) -> RecordBody {
    match value {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

pub fn acme() -> RecordBody {
    body(json!({
        "id": 1, "name": "ACME", "company_name": "Acme Ltd", "abbr": "AC",
        "default_currency": "EUR", "founded": "2001-05-17", "employees": 12, "is_group": false,
        "status": "Active", "lft": 1, "tax_id": "ES123", "internal_note": null,
        "addresses": [{"street": "1 Main St"}]
    }))
}

pub fn globex() -> RecordBody {
    body(json!({
        "id": 2, "name": "GLOBEX", "company_name": "Globex Corp", "abbr": "GX",
        "default_currency": "USD", "founded": null, "employees": null, "is_group": true,
        "status": "Dormant", "lft": 3, "tax_id": null, "internal_note": "private",
        "addresses": []
    }))
}

pub fn effect(id: u64, request: Request) -> Effect {
    Effect { id: RequestId(id), request, retry_of: None }
}

/// Request `id`, a repeat of attempt `first`.
pub fn retry(id: u64, request: Request, first: u64) -> Effect {
    Effect { id: RequestId(id), request, retry_of: Some(RequestId(first)) }
}

pub fn version(token: &str) -> RecordVersion {
    RecordVersion::new(token).unwrap()
}

/// A record answered with no version.
pub fn record(record: RecordBody) -> Answer {
    Answer::Record { record, version: None }
}

/// A record answered with the version `token`.
pub fn versioned(record: RecordBody, token: &str) -> Answer {
    Answer::Record { record, version: Some(version(token)) }
}

/// ACME's change of `changes`, by id, on the version `token`.
pub fn update_acme(changes: Value, token: &str) -> Request {
    Request::Update {
        path: "companies".to_owned(),
        record: RecordTarget::Id(1),
        changes: body(changes),
        expect: Some(version(token)),
    }
}

/// ACME read again, by id.
pub fn read_acme() -> Request {
    Request::Read { path: "companies".to_owned(), record: RecordTarget::Id(1) }
}

pub fn act(action: Action, label: &str, enabled: bool) -> ActionState {
    ActionState { action, label: label.to_owned(), enabled }
}

/// A field as a snapshot shows it: empty, optional and editable unless the test says otherwise.
pub fn field(name: &str, label: &str, kind: FieldKind) -> FieldState {
    FieldState {
        name: name.to_owned(),
        label: label.to_owned(),
        kind,
        value: Value::Null,
        required: false,
        read_only: false,
        secret: false,
        error: None,
    }
}

/// ACME's form as a user with every right sees it.
pub fn acme_sections() -> Vec<SectionState> {
    let main = vec![
        FieldState {
            value: json!("Acme Ltd"),
            required: true,
            ..field("company_name", "Company Name", data(140))
        },
        FieldState { value: json!("AC"), required: true, ..field("abbr", "Abbreviation", data(5)) },
        FieldState {
            value: json!("EUR"),
            ..field("default_currency", "Default Currency", currency_link())
        },
    ];
    let details = vec![
        FieldState { value: json!("2001-05-17"), ..field("founded", "Founded", FieldKind::Date) },
        FieldState { value: json!(12), ..field("employees", "Employees", FieldKind::Int) },
        FieldState {
            value: json!(false),
            ..field("is_group", "Is Group", FieldKind::Check { default: false })
        },
        FieldState { value: json!("Active"), ..field("status", "Status", status_select()) },
        FieldState { value: json!(1), read_only: true, ..field("lft", "Lft", FieldKind::Int) },
        FieldState {
            value: json!("ES123"),
            read_only: true,
            ..field("tax_id", "Tax Id", data(20))
        },
        FieldState {
            value: json!([{"street": "1 Main St"}]),
            read_only: true,
            ..field("addresses", "Addresses", addresses_table())
        },
    ];
    vec![
        SectionState { label: None, fields: main },
        SectionState { label: Some("Details".to_owned()), fields: details },
    ]
}

pub fn set(shell: &mut Shell, name: &str, value: Value) -> Result<Vec<Effect>, CommandError> {
    shell.dispatch(Command::SetField { name: name.to_owned(), value })
}

pub fn invoke(shell: &mut Shell, action: Action) -> Result<Vec<Effect>, CommandError> {
    shell.dispatch(Command::Invoke { action })
}

pub fn open(shell: &mut Shell, key: &str) -> Result<Vec<Effect>, CommandError> {
    shell.dispatch(Command::OpenRow { key: key.to_owned() })
}

pub fn answer(shell: &mut Shell, id: u64, answer: Answer) -> Vec<Effect> {
    shell.handle(Event::Answered { id: RequestId(id), outcome: Ok(answer) })
}

pub fn fail(shell: &mut Shell, id: u64, failure: Failure) -> Vec<Effect> {
    shell.handle(Event::Answered { id: RequestId(id), outcome: Err(failure) })
}

pub fn credentials() -> Credentials {
    Credentials {
        tenant: "acme".to_owned(),
        email: "ana@example.com".to_owned(),
        password: "hunter2-hunter2".to_owned(),
        code: None,
    }
}

/// The sign-in form filled in.
pub fn filled_sign_in() -> Shell {
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    set(&mut shell, "email", json!("ana@example.com")).unwrap();
    set(&mut shell, "password", json!("hunter2-hunter2")).unwrap();
    shell
}

/// Signed in, at home with Company and Tenant Settings (requests 1 and 2 answered).
pub fn at_home(rights: Rights) -> Shell {
    let mut shell = filled_sign_in();
    let sent = invoke(&mut shell, Action::SignIn).unwrap();
    assert_eq!(sent, vec![effect(1, Request::SignIn(credentials()))]);
    let asked = answer(&mut shell, 1, Answer::SignedIn);
    assert_eq!(asked, vec![effect(2, Request::RecordTypes)]);
    let types = vec![company_summary(rights), settings_summary()];
    assert_eq!(answer(&mut shell, 2, Answer::RecordTypes(types)), vec![]);
    shell
}

/// At Company's list with ACME and GLOBEX loaded and a next page to come (requests 3 and 4).
pub fn at_company_list(rights: Rights) -> Shell {
    let mut shell = at_home(rights);
    let asked = open(&mut shell, "company").unwrap();
    let describe = Request::Describe { record_type: "company".to_owned() };
    assert_eq!(asked, vec![effect(3, describe)]);
    let described = Answer::Described(Box::new(company_description(rights)));
    let first = Request::List { path: "companies".to_owned(), cursor: None };
    assert_eq!(answer(&mut shell, 3, described), vec![effect(4, first)]);
    let page = Answer::Page { records: vec![acme(), globex()], cursor: Some("c2".to_owned()) };
    assert_eq!(answer(&mut shell, 4, page), vec![]);
    shell
}

/// At ACME's form, loaded at the version `v1` (request 5).
pub fn at_acme_form(rights: Rights) -> Shell {
    at_acme_form_at(rights, Some("v1"))
}

/// At ACME's form, loaded with the version `token`, or with none (request 5). The list row is
/// read by name; the id comes with the record.
pub fn at_acme_form_at(rights: Rights, token: Option<&str>) -> Shell {
    let mut shell = at_company_list(rights);
    let read =
        Request::Read { path: "companies".to_owned(), record: RecordTarget::Name("ACME".into()) };
    assert_eq!(open(&mut shell, "ACME").unwrap(), vec![effect(5, read)]);
    let loaded = Answer::Record { record: acme(), version: token.map(version) };
    assert_eq!(answer(&mut shell, 5, loaded), vec![]);
    shell
}

/// The value field `name` shows on the open screen.
pub fn value_of(shell: &Shell, name: &str) -> Value {
    field_of(shell, name).value
}

/// Field `name` as the open screen shows it.
pub fn field_of(shell: &Shell, name: &str) -> FieldState {
    shell
        .snapshot()
        .sections
        .into_iter()
        .flat_map(|section| section.fields)
        .find(|field| field.name == name)
        .unwrap_or_else(|| panic!("no field {name}"))
}

/// Whether `action` is listed and enabled on the open screen.
pub fn enabled(shell: &Shell, action: Action) -> Option<bool> {
    shell.snapshot().actions.into_iter().find(|state| state.action == action).map(|s| s.enabled)
}

/// At Tenant Settings' form, loaded with `default_language` `en` (requests 3 and 4).
pub fn at_settings_form() -> Shell {
    let mut shell = at_home(all_rights());
    let describe = Request::Describe { record_type: "tenant_settings".to_owned() };
    assert_eq!(open(&mut shell, "tenant_settings").unwrap(), vec![effect(3, describe)]);
    let described = Answer::Described(Box::new(settings_description()));
    let read = Request::ReadSingle { path: "tenant-settings".to_owned() };
    assert_eq!(answer(&mut shell, 3, described), vec![effect(4, read)]);
    assert_eq!(answer(&mut shell, 4, record(body(json!({"default_language": "en"})))), vec![]);
    shell
}

/// `levels` arrays, one inside the other, around `null`, built without recursion.
pub fn nested(levels: usize) -> Value {
    let mut value = Value::Null;
    for _ in 0..levels {
        value = Value::Array(vec![value]);
    }
    value
}
