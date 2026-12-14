// SPDX-License-Identifier: AGPL-3.0-only
//! A field's input beyond its kind: a required field named as required for assistive
//! technology.

use erpcraft_api::FieldKind;
use erpcraft_ui::field_id;
use erpcraft_ui_model::{FieldState, SectionState, Snapshot};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext as _, TestAppContext};

use crate::support::{Script, company_form, field, open};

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
