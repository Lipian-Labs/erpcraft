// SPDX-License-Identifier: AGPL-3.0-only
//! Hand-built record types, records and expected screens, and short ways to drive a shell.
//! Nothing here comes from another crate's output: a small Company-like record type and a
//! single settings record type, written out by hand.

use erpcraft_api::{
    ApiError, ErrorCode, FieldAccess, FieldKind, FormField, FormSection, FormView, ListColumn,
    ListView, RecordTypeDescription, RecordTypeKind, RecordTypeSummary, Rights,
};
use erpcraft_ui_model::{
    Action, ActionState, Answer, Command, CommandError, Credentials, Effect, Event, Failure,
    FieldState, Notice, RecordBody, RecordTarget, RecordVersion, RecoveryCodeList, Request,
    RequestId, SectionState, SetUpProof, Shell, SignInMethods, SignInProvider, SignInProviderKind,
    TwoFactorSecret, TwoFactorStatus,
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
        sensitive: false,
        scannable: false,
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

/// The one effect `effects` holds, checked to be no retry.
pub fn only(effects: Vec<Effect>) -> Effect {
    assert_eq!(effects.len(), 1, "{effects:?}");
    let effect = effects.into_iter().next().unwrap();
    assert_eq!(effect.retry_of, None);
    effect
}

/// The server's refusal with `code` and `message`.
pub fn refused(code: ErrorCode, message: &str) -> Failure {
    Failure::Refused(ApiError::new(code, message))
}

/// The ways a person signs in, each giving the two-factor screen something else to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// ERPCraft's own password.
    Password,
    /// The tenant's directory, as `CONTOSO\ana`.
    Directory,
    /// The tenant's provider, in the browser.
    Browser,
}

/// Every way of signing in.
pub const WAYS: [Way; 3] = [Way::Password, Way::Directory, Way::Browser];

/// The password the directory's sign-ins and set-ups type.
pub const DIRECTORY_PASSWORD: &str = "Correct horse 1";

/// What a set-up sends for a person who signed in `way`.
pub fn proof(way: Way) -> SetUpProof {
    match way {
        Way::Password => {
            SetUpProof { user_name: None, current_password: Some("hunter2-hunter2".to_owned()) }
        }
        Way::Directory => SetUpProof {
            user_name: Some("CONTOSO\\ana".to_owned()),
            current_password: Some(DIRECTORY_PASSWORD.to_owned()),
        },
        Way::Browser => SetUpProof { user_name: None, current_password: None },
    }
}

/// Signed in `way`, at home with its record types loaded.
pub fn signed_in(way: Way) -> Shell {
    if way == Way::Password {
        return at_home(all_rights());
    }
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    let asked = only(shell.dispatch(Command::LeaveField { name: "tenant".to_owned() }).unwrap());
    let kind = match way {
        Way::Browser => SignInProviderKind::Browser,
        Way::Password | Way::Directory => SignInProviderKind::Directory,
    };
    let provider = SignInProvider { label: "Contoso".to_owned(), kind };
    let methods = SignInMethods { password: true, provider: Some(provider) };
    assert_eq!(answer(&mut shell, asked.id.0, Answer::SignInMethods(methods)), vec![]);
    let action = if way == Way::Browser {
        Action::SignInWithProvider
    } else {
        set(&mut shell, "email", json!("CONTOSO\\ana")).unwrap();
        set(&mut shell, "password", json!(DIRECTORY_PASSWORD)).unwrap();
        Action::SignInWithDirectory
    };
    let sign_in = only(invoke(&mut shell, action).unwrap());
    let types = only(answer(&mut shell, sign_in.id.0, Answer::SignedIn));
    assert_eq!(types.request, Request::RecordTypes);
    let summaries = vec![company_summary(all_rights())];
    assert_eq!(answer(&mut shell, types.id.0, Answer::RecordTypes(summaries)), vec![]);
    shell
}

/// Signed in `way`, the two-factor screen opened from home and its status answered as `status`.
pub fn at_two_factor(way: Way, status: TwoFactorStatus) -> Shell {
    let mut shell = signed_in(way);
    let read = only(invoke(&mut shell, Action::TwoFactor).unwrap());
    assert_eq!(read.request, Request::TwoFactorStatus);
    assert_eq!(answer(&mut shell, read.id.0, Answer::TwoFactorStatus(status)), vec![]);
    shell
}

/// Off, and the server can set it up; as a server too old to name the set-up's proof says it.
pub fn off() -> TwoFactorStatus {
    TwoFactorStatus {
        is_on: false,
        recovery_codes_left: 0,
        is_available: true,
        is_required: false,
        setup_proof: None,
    }
}

/// On, with `left` recovery codes, and the server can check codes from the app.
pub fn on(left: u32) -> TwoFactorStatus {
    TwoFactorStatus {
        is_on: true,
        recovery_codes_left: left,
        is_available: true,
        is_required: false,
        setup_proof: None,
    }
}

/// The secret a set-up answers with, from a server too old to give the set-up an id.
pub fn app_secret() -> TwoFactorSecret {
    TwoFactorSecret {
        secret: "JBSWY3DPEHPK3PXP".to_owned(),
        otpauth_uri: "otpauth://totp/ERPCraft:ana?secret=JBSWY3DPEHPK3PXP".to_owned(),
        setup_id: None,
    }
}

/// Ten recovery codes, as a confirm or new codes answer with.
pub fn recovery_codes() -> RecoveryCodeList {
    RecoveryCodeList((0..10).map(|n| format!("RCVR-CODE-0000-000{n}")).collect())
}

/// Signed in `way`, the factor off, a set-up sent and answered with [`app_secret`].
pub fn setting_up(way: Way) -> Shell {
    let mut shell = at_two_factor(way, off());
    if way != Way::Browser {
        set(&mut shell, "password", json!(proof(way).current_password)).unwrap();
    }
    let set_up = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
    assert_eq!(set_up.request, Request::SetUpTwoFactor(proof(way)));
    assert_eq!(answer(&mut shell, set_up.id.0, Answer::TwoFactorSecret(app_secret())), vec![]);
    shell
}

/// `code` typed into the code field and sent with `action`: the request sent.
pub fn send_code(shell: &mut Shell, action: Action, code: &str) -> Effect {
    set(shell, "code", json!(code)).unwrap();
    only(invoke(shell, action).unwrap())
}

/// The open screen's notice.
pub fn notice_of(shell: &Shell) -> Notice {
    shell.snapshot().notice.expect("a notice")
}

/// The names of the fields the open screen shows.
pub fn field_names(shell: &Shell) -> Vec<String> {
    let snapshot = shell.snapshot();
    snapshot.sections.into_iter().flat_map(|section| section.fields).map(|f| f.name).collect()
}

/// `levels` arrays, one inside the other, around `null`, built without recursion.
pub fn nested(levels: usize) -> Value {
    let mut value = Value::Null;
    for _ in 0..levels {
        value = Value::Array(vec![value]);
    }
    value
}
