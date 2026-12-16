// SPDX-License-Identifier: AGPL-3.0-only
//! A field's input beyond its kind: a required field named as required for assistive
//! technology, a field that turns secret masked, and a secret whose greatest length changes kept.

use erpcraft_api::FieldKind;
use erpcraft_ui::{action_id, field_id};
use erpcraft_ui_model::{
    Action, Command, Effect, FieldState, Request, RequestId, SectionState, Snapshot,
};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext as _, Role, TestAppContext};

use serde_json::json;

use crate::snapshots::{company_form, field};
use crate::support::{Script, open};

/// A company's form whose name, currency (a select) and checkbox must be filled.
fn required_form() -> Snapshot {
    let currencies = vec!["EUR".to_owned(), "USD".to_owned()];
    let fields = vec![
        field("company_name", "Company name", FieldKind::Data { max_length: 140 }),
        field("currency", "Currency", FieldKind::Select { options: currencies }),
        field("is_group", "Is group", FieldKind::Check { default: false }),
    ];
    let fields = fields.into_iter().map(|plain| FieldState { required: true, ..plain }).collect();
    Snapshot { sections: vec![SectionState { label: None, fields }], ..company_form() }
}

#[gpui_kit::test]
fn a_required_text_input_and_select_are_named_as_required(cx: &mut TestAppContext) {
    let (window, _log) = open(cx, Script::showing(required_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(field_id("company_name")).label(), Some("Company name, required"));
        assert_eq!(window.find(field_id("currency")).label(), Some("Currency, required"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_required_checkbox_is_named_as_required(cx: &mut TestAppContext) {
    let (window, _log) = open(cx, Script::showing(required_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(field_id("is_group")).label(), Some("Is group, required"));
    })
    .unwrap();
}

/// The company's form with its abbreviation turned secret, on the same screen.
fn abbreviation_secret() -> Snapshot {
    let mut snapshot = company_form();
    let fields = snapshot.sections.iter_mut().flat_map(|section| section.fields.iter_mut());
    for abbr in fields.filter(|field| field.name == "abbr") {
        abbr.secret = true;
    }
    snapshot
}

#[gpui_kit::test]
fn a_field_that_turns_secret_is_masked(cx: &mut TestAppContext) {
    // Save's answer brings the snapshot in which the abbreviation is a secret.
    let save = Effect { id: RequestId(1), request: Request::RecordTypes, retry_of: None };
    let script = Script {
        replies: vec![(Action::Save, vec![save])],
        after_event: Some(abbreviation_secret()),
        ..Script::showing(company_form())
    };
    let (window, _log) = open(cx, script);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_ne!(window.find(field_id("abbr")).role(), Some(Role::PasswordInput));
        window.click(action_id(Action::Save), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(field_id("abbr")).role(), Some(Role::PasswordInput));
    })
    .unwrap();
}

/// The company's form with a secret of at most `max_length` characters: the sign-in form's
/// password, whose length grows once the tenant is known to have a directory.
fn with_password(max_length: u16) -> Snapshot {
    let mut snapshot = company_form();
    let password = FieldState {
        secret: true,
        ..field("password", "Password", FieldKind::Data { max_length })
    };
    snapshot.sections.push(SectionState { label: None, fields: vec![password] });
    snapshot
}

#[gpui_kit::test]
fn a_secret_half_typed_is_kept_when_its_greatest_length_changes(cx: &mut TestAppContext) {
    // The first character sends a request, whose answer brings the longer field: on the sign-in
    // form the question is how the tenant signs in.
    let ask = Effect { id: RequestId(1), request: Request::RecordTypes, retry_of: None };
    let script = Script {
        reply: Ok(vec![ask]),
        after_event: Some(with_password(1_024)),
        ..Script::showing(with_password(128))
    };
    let (window, log) = open(cx, script);
    let type_in = |text: &'static str, cx: &mut TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(field_id("password"), cx);
            window.press("end", cx);
            window.input(text, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    type_in("p", cx);
    type_in("w", cx);
    let typed = Command::SetField { name: "password".to_owned(), value: json!("pw") };
    assert_eq!(log.borrow().commands.last(), Some(&typed));
}
