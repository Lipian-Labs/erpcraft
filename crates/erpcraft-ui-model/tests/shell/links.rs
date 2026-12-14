// SPDX-License-Identifier: AGPL-3.0-only
//! Link ids on a form's saves: a link sent as it was read carries the `_links` entry read with
//! it, in the record and in each row; a link changed, emptied or not sent carries none; a
//! record read without `_links` is saved as before. Every body is written out by hand.

use erpcraft_api::{
    FieldKind, FormField, FormSection, FormView, RecordTypeDescription, RecordTypeKind, Rights,
};
use erpcraft_ui_model::{Action, Answer, RecordTarget, Request, Shell};
use serde_json::{Value, json};

use crate::support::{
    acme, all_rights, answer, at_company_list, at_home, body, data, effect, invoke, open, set,
    update_acme, version, versioned,
};

fn currency_field(name: &str, label: &str) -> FormField {
    FormField {
        name: name.to_owned(),
        label: label.to_owned(),
        kind: FieldKind::Link { target: "currency".to_owned() },
        required: false,
        read_only: false,
        columns: None,
    }
}

/// Tenant Settings with two links of its own and a grid whose rows each link to a currency.
fn currency_settings_description() -> RecordTypeDescription {
    let language = FormField {
        kind: data(35),
        ..currency_field("default_language", "Default Language")
    };
    let rate = FormField { kind: data(20), ..currency_field("rate", "Rate") };
    let rates = FormField {
        kind: FieldKind::Table { child: "exchange_rate".to_owned() },
        columns: Some(vec![currency_field("currency", "Currency"), rate]),
        ..currency_field("rates", "Rates")
    };
    let fields = vec![
        language,
        currency_field("default_currency", "Default Currency"),
        currency_field("fallback_currency", "Fallback Currency"),
        rates,
    ];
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
            sections: vec![FormSection { label: None, fields }],
        },
        fields: Vec::new(),
    }
}

/// The settings as read: one link filled, one empty, two rows.
fn settings_read() -> Value {
    json!({
        "default_language": "en", "default_currency": "EUR", "fallback_currency": null,
        "_links": {"default_currency": {"id": 7, "name": "EUR"}, "fallback_currency": null},
        "rates": [
            {"currency": "USD", "rate": "110", "_links": {"currency": {"id": 8, "name": "USD"}}},
            {"currency": "GBP", "rate": "85", "_links": {"currency": {"id": 9, "name": "GBP"}}}
        ]
    })
}

/// At the settings' form, loaded with `read` at the version `s1` (requests 3 and 4).
fn at_currency_settings_form(read: Value) -> Shell {
    let mut shell = at_home(all_rights());
    let describe = Request::Describe { record_type: "tenant_settings".to_owned() };
    assert_eq!(open(&mut shell, "tenant_settings").unwrap(), vec![effect(3, describe)]);
    let described = Answer::Described(Box::new(currency_settings_description()));
    let read_single = Request::ReadSingle { path: "tenant-settings".to_owned() };
    assert_eq!(answer(&mut shell, 3, described), vec![effect(4, read_single)]);
    assert_eq!(answer(&mut shell, 4, versioned(body(read), "s1")), vec![]);
    shell
}

/// The settings written whole as `whole`, on the version `token`.
fn replace_settings(whole: Value, token: &str) -> Request {
    Request::ReplaceSingle {
        path: "tenant-settings".to_owned(),
        body: body(whole),
        expect: Some(version(token)),
    }
}

/// ACME as read with its currency's id.
fn linked_acme(currency: &str, id: i64) -> Value {
    let mut read = acme();
    read.insert("default_currency".to_owned(), json!(currency));
    read.insert("_links".to_owned(), json!({"default_currency": {"id": id, "name": currency}}));
    Value::Object(read)
}

/// At ACME's form, loaded with its currency EUR, id 7, at the version `v1` (request 5).
fn at_linked_acme_form() -> Shell {
    let mut shell = at_company_list(all_rights());
    let read =
        Request::Read { path: "companies".to_owned(), record: RecordTarget::Name("ACME".into()) };
    assert_eq!(open(&mut shell, "ACME").unwrap(), vec![effect(5, read)]);
    assert_eq!(answer(&mut shell, 5, versioned(body(linked_acme("EUR", 7)), "v1")), vec![]);
    shell
}

#[test]
fn a_stored_records_save_sends_no_entry_for_a_link_it_does_not_send_changes_or_empties() {
    let mut shell = at_linked_acme_form();
    // The link is not among the changed fields: it is not sent, and neither is its entry.
    set(&mut shell, "employees", json!(40)).unwrap();
    let update = update_acme(json!({"employees": 40}), "v1");
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(6, update)]);
    let mut stored = body(linked_acme("EUR", 7));
    stored.insert("employees".to_owned(), json!(40));
    assert_eq!(answer(&mut shell, 6, versioned(stored, "v2")), vec![]);
    // Changed: sent by its new name only.
    set(&mut shell, "default_currency", json!("USD")).unwrap();
    let update = update_acme(json!({"default_currency": "USD"}), "v2");
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(7, update)]);
    let mut stored = body(linked_acme("USD", 8));
    stored.insert("employees".to_owned(), json!(40));
    assert_eq!(answer(&mut shell, 7, versioned(stored, "v3")), vec![]);
    // Emptied: `null`, and no entry.
    set(&mut shell, "default_currency", json!("")).unwrap();
    let update = update_acme(json!({"default_currency": null}), "v3");
    assert_eq!(invoke(&mut shell, Action::Save).unwrap(), vec![effect(8, update)]);
}

#[test]
fn a_record_written_whole_sends_the_entries_of_the_links_it_leaves_alone() {
    let mut shell = at_currency_settings_form(settings_read());
    set(&mut shell, "default_language", json!("es")).unwrap();
    // The link read empty has no entry to send; each row carries its own, as read.
    let whole = json!({
        "default_language": "es", "default_currency": "EUR", "fallback_currency": null,
        "_links": {"default_currency": {"id": 7, "name": "EUR"}},
        "rates": [
            {"currency": "USD", "rate": "110", "_links": {"currency": {"id": 8, "name": "USD"}}},
            {"currency": "GBP", "rate": "85", "_links": {"currency": {"id": 9, "name": "GBP"}}}
        ]
    });
    let sent = invoke(&mut shell, Action::Save).unwrap();
    assert_eq!(sent, vec![effect(5, replace_settings(whole, "s1"))]);
}

#[test]
fn a_record_written_whole_sends_no_entry_for_a_link_changed_filled_or_emptied() {
    let rates = json!([
        {"currency": "USD", "rate": "110", "_links": {"currency": {"id": 8, "name": "USD"}}},
        {"currency": "GBP", "rate": "85", "_links": {"currency": {"id": 9, "name": "GBP"}}}
    ]);
    let mut shell = at_currency_settings_form(settings_read());
    set(&mut shell, "default_currency", json!("USD")).unwrap();
    set(&mut shell, "fallback_currency", json!("GBP")).unwrap();
    // Neither link is as read: both go by name, and no `_links` is left to send.
    let whole = json!({
        "default_language": "en", "default_currency": "USD", "fallback_currency": "GBP",
        "rates": rates
    });
    let sent = invoke(&mut shell, Action::Save).unwrap();
    assert_eq!(sent, vec![effect(5, replace_settings(whole, "s1"))]);

    let mut shell = at_currency_settings_form(settings_read());
    set(&mut shell, "default_currency", json!("")).unwrap();
    let whole = json!({
        "default_language": "en", "default_currency": null, "fallback_currency": null,
        "rates": rates
    });
    let sent = invoke(&mut shell, Action::Save).unwrap();
    assert_eq!(sent, vec![effect(5, replace_settings(whole, "s1"))]);
}

#[test]
fn the_next_save_sends_the_entries_the_last_save_came_back_with() {
    let mut shell = at_currency_settings_form(settings_read());
    set(&mut shell, "default_language", json!("es")).unwrap();
    invoke(&mut shell, Action::Save).unwrap();
    // As stored: the link now holds record 12, which is called EUR, and one row is left.
    let stored = json!({
        "default_language": "es", "default_currency": "EUR", "fallback_currency": null,
        "_links": {"default_currency": {"id": 12, "name": "EUR"}, "fallback_currency": null},
        "rates": [
            {"currency": "GBP", "rate": "85", "_links": {"currency": {"id": 9, "name": "GBP"}}}
        ]
    });
    assert_eq!(answer(&mut shell, 5, versioned(body(stored), "s2")), vec![]);
    set(&mut shell, "default_language", json!("fr")).unwrap();
    let whole = json!({
        "default_language": "fr", "default_currency": "EUR", "fallback_currency": null,
        "_links": {"default_currency": {"id": 12, "name": "EUR"}},
        "rates": [
            {"currency": "GBP", "rate": "85", "_links": {"currency": {"id": 9, "name": "GBP"}}}
        ]
    });
    let sent = invoke(&mut shell, Action::Save).unwrap();
    assert_eq!(sent, vec![effect(6, replace_settings(whole, "s2"))]);
}

#[test]
fn a_record_read_without_link_ids_is_saved_as_before() {
    let read = json!({
        "default_language": "en", "default_currency": "EUR", "fallback_currency": null,
        "rates": [{"currency": "USD", "rate": "110"}, {"currency": "GBP", "rate": "85"}]
    });
    let mut shell = at_currency_settings_form(read);
    set(&mut shell, "default_language", json!("es")).unwrap();
    // The record read, with the change: no id is made up for any link.
    let whole = json!({
        "default_language": "es", "default_currency": "EUR", "fallback_currency": null,
        "rates": [{"currency": "USD", "rate": "110"}, {"currency": "GBP", "rate": "85"}]
    });
    let sent = invoke(&mut shell, Action::Save).unwrap();
    assert_eq!(sent, vec![effect(5, replace_settings(whole, "s1"))]);
}
