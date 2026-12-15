// SPDX-License-Identifier: AGPL-3.0-only
//! Forms and the sign-in form: fields drawn and named for assistive technology, typing,
//! checkboxes, actions and their effects, refusals, a busy screen, the notice and a field's
//! error, Discard, the password emptied once sent, and Retry after an outcome not known.

use erpcraft_api::FieldKind;
use erpcraft_ui::{BUSY_ID, NOTICE_ID, REFUSAL_ID, TITLE_ID, action_id, field_error_id, field_id};
use erpcraft_ui_model::{
    Action, Answer, Command, CommandError, Effect, Event, Failure, FieldState, Notice, NoticeLevel,
    RecordTarget, RecordVersion, Request, RequestId, SectionState, Snapshot,
};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext as _, Role, TestAppContext};
use serde_json::json;

use crate::snapshots::{action, company_form, field, sign_in_form};
use crate::support::{Script, open};

#[gpui_kit::test]
fn a_form_draws_its_title_fields_and_actions(cx: &mut TestAppContext) {
    let (window, _log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(TITLE_ID).label(), Some("Acme Ltd"));
        let name = window.find(field_id("company_name"));
        assert_eq!(name.label(), Some("Company name"));
        assert_eq!(name.value(), Some("Acme Ltd"));
        assert_eq!(window.find(field_id("is_group")).checked(), Some(true));
        assert_eq!(window.find(action_id(Action::Delete)).disabled(), Some(true));
        assert_ne!(window.find(action_id(Action::Save)).disabled(), Some(true));
    })
    .unwrap();
}

/// A form with a field of every kind, then a secret one as the sign-in form's password is.
fn every_kind_form() -> Snapshot {
    let kinds = [
        ("data", "Data", FieldKind::Data { max_length: 140 }),
        ("text", "Text", FieldKind::Text),
        ("link", "Link", FieldKind::Link { target: "country".to_owned() }),
        ("int", "Int", FieldKind::Int),
        ("currency", "Currency", FieldKind::Currency { currency_field: "currency".to_owned() }),
        ("date", "Date", FieldKind::Date),
        ("check", "Check", FieldKind::Check { default: false }),
        ("select", "Select", FieldKind::Select { options: vec!["A".to_owned(), "B".to_owned()] }),
        ("table", "Table", FieldKind::Table { child: "has_role".to_owned() }),
        ("unknown", "Unknown", FieldKind::Unknown),
    ];
    let mut fields: Vec<FieldState> =
        kinds.into_iter().map(|(name, label, kind)| field(name, label, kind)).collect();
    fields.push(FieldState {
        secret: true,
        ..field("password", "Password", FieldKind::Data { max_length: 128 })
    });
    Snapshot { sections: vec![SectionState { label: None, fields }], ..company_form() }
}

#[gpui_kit::test]
fn every_field_kind_is_named_by_its_label(cx: &mut TestAppContext) {
    let snapshot = every_kind_form();
    let fields: Vec<FieldState> =
        snapshot.sections.iter().flat_map(|section| section.fields.clone()).collect();
    let (window, _log) = open(cx, Script::showing(snapshot));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        for field in &fields {
            let drawn = window.find(field_id(&field.name));
            assert_eq!(drawn.label(), Some(field.label.as_str()), "{}", field.name);
        }
        // The secret is the masked input a screen reader announces as a password field.
        assert_eq!(window.find(field_id("password")).role(), Some(Role::PasswordInput));
    })
    .unwrap();
}

#[gpui_kit::test]
fn typing_into_a_text_field_sends_its_text(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("abbr"), cx);
        window.input("AC", cx);
    })
    .unwrap();
    // One command per edit, each with the text right after it.
    let expected = [
        Command::SetField { name: "abbr".to_owned(), value: json!("A") },
        Command::SetField { name: "abbr".to_owned(), value: json!("AC") },
    ];
    assert_eq!(log.borrow().commands, expected);
}

#[gpui_kit::test]
fn typing_into_a_number_field_sends_a_number(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("employees"), cx);
        window.input("12", cx);
    })
    .unwrap();
    let expected = Command::SetField { name: "employees".to_owned(), value: json!(12) };
    assert_eq!(log.borrow().commands.last(), Some(&expected));
}

#[gpui_kit::test]
fn clicking_a_checkbox_asks_for_the_other_value(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("is_group"), cx);
    })
    .unwrap();
    let expected = Command::SetField { name: "is_group".to_owned(), value: json!(false) };
    assert_eq!(log.borrow().commands, vec![expected]);
}

#[gpui_kit::test]
fn an_action_runs_its_request_and_hands_the_answer_back(cx: &mut TestAppContext) {
    let request = Request::Delete {
        path: "companies".to_owned(),
        record: RecordTarget::Id(7),
        expect: RecordVersion::new("1765612345678901"),
    };
    let effect = Effect { id: RequestId(7), request, retry_of: None };
    let script = Script { reply: Ok(vec![effect.clone()]), ..Script::showing(company_form()) };
    let (window, log) = open(cx, script);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(action_id(Action::Save), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let log = log.borrow();
    assert_eq!(log.commands, vec![Command::Invoke { action: Action::Save }]);
    assert_eq!(log.effects, vec![effect]);
    assert_eq!(log.events, vec![Event::Answered { id: RequestId(7), outcome: Ok(Answer::Done) }]);
}

#[gpui_kit::test]
fn a_disabled_action_sends_nothing(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(action_id(Action::Delete), cx);
    })
    .unwrap();
    assert_eq!(log.borrow().commands, Vec::new());
}

#[gpui_kit::test]
fn a_refused_command_is_shown(cx: &mut TestAppContext) {
    let script = Script {
        reply: Err(CommandError::NotAvailable(Action::Save)),
        ..Script::showing(company_form())
    };
    let (window, _log) = open(cx, script);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(REFUSAL_ID).is_none());
        window.click(action_id(Action::Save), cx);
        let refusal = window.find(REFUSAL_ID);
        assert_eq!(refusal.role(), Some(Role::Alert));
        assert_eq!(refusal.label(), Some("that action is not available now"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn enter_on_the_sign_in_form_signs_in(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(sign_in_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("password"), cx);
        window.input("pw", cx);
        window.press("enter", cx);
    })
    .unwrap();
    let log = log.borrow();
    // The harness types both characters within one update, so the edits' events are handled
    // after both are applied; each must still carry the text of its own edit.
    let expected = [
        Command::SetField { name: "password".to_owned(), value: json!("p") },
        Command::SetField { name: "password".to_owned(), value: json!("pw") },
        Command::Invoke { action: Action::SignIn },
    ];
    assert_eq!(log.commands, expected);
}

#[gpui_kit::test]
fn a_busy_screen_shows_it_and_takes_no_typing(cx: &mut TestAppContext) {
    let snapshot = Snapshot { busy: true, ..company_form() };
    let (window, log) = open(cx, Script::showing(snapshot));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(BUSY_ID).visible());
        // A styled input reports no disabled flag to a snapshot (its native editor writes none;
        // gpui-kit's own `readonly_and_disabled_inputs_reject_native_typing` asserts
        // `disabled() == None`), so what a user sees is checked: typing changes nothing.
        window.click(field_id("company_name"), cx);
        window.input("ZZ", cx);
        assert_eq!(window.find(field_id("company_name")).value(), Some("Acme Ltd"));
    })
    .unwrap();
    // An enabled input would have sent each edit, busy or not: the scripted model takes all.
    assert_eq!(log.borrow().commands, Vec::new());
}

#[gpui_kit::test]
fn the_notice_and_a_fields_error_are_shown(cx: &mut TestAppContext) {
    let mut snapshot = company_form();
    snapshot.notice =
        Some(Notice { level: NoticeLevel::Error, text: "The company was not saved.".to_owned() });
    if let Some(abbr) = snapshot.sections[0].fields.get_mut(1) {
        abbr.error = Some("Must be filled.".to_owned());
    }
    let (window, _log) = open(cx, Script::showing(snapshot));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let notice = window.find(NOTICE_ID);
        assert_eq!(notice.role(), Some(Role::Alert));
        assert_eq!(notice.label(), Some("The company was not saved."));
        assert_eq!(window.find(field_error_id("abbr")).label(), Some("Must be filled."));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_number_typed_with_a_leading_zero_is_not_overwritten(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("employees"), cx);
        window.input("012", cx);
        window.render_frame(cx);
        // The model holds 12 and the text means 12: the user's `012` stays as typed.
        assert_eq!(window.find(field_id("employees")).value(), Some("012"));
    })
    .unwrap();
    let expected = [0, 1, 12]
        .map(|number| Command::SetField { name: "employees".to_owned(), value: json!(number) });
    assert_eq!(log.borrow().commands, expected);
}

#[gpui_kit::test]
fn discard_puts_back_what_the_model_holds(cx: &mut TestAppContext) {
    let (window, _log) = open(cx, Script::showing(company_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("company_name"), cx);
        window.input("ZZ", cx);
        assert_ne!(window.find(field_id("company_name")).value(), Some("Acme Ltd"));
    })
    .unwrap();
    // The edits reach the model when the update ends, so Discard is clicked in its own.
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(action_id(Action::Discard), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(field_id("company_name")).value(), Some("Acme Ltd"));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_sent_sign_in_form_empties_the_password(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(sign_in_form()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("password"), cx);
        window.input("pw", cx);
        window.click(action_id(Action::SignIn), cx);
        window.render_frame(cx);
        // A masked input reports no value, so the password's text is read through what typing
        // into it sends: only the new character, the sent password is gone.
        window.click(field_id("password"), cx);
        window.input("x", cx);
    })
    .unwrap();
    let expected = Command::SetField { name: "password".to_owned(), value: json!("x") };
    assert_eq!(log.borrow().commands.last(), Some(&expected));
}

/// A company's form after a save whose outcome is not known: every field read-only, and Retry,
/// Reload and Discard.
fn company_form_outcome_unknown() -> Snapshot {
    let mut snapshot = company_form();
    for field in snapshot.sections.iter_mut().flat_map(|section| section.fields.iter_mut()) {
        field.read_only = true;
    }
    snapshot.notice = Some(Notice {
        level: NoticeLevel::Error,
        text: "The save may or may not have been applied.".to_owned(),
    });
    snapshot.actions = vec![
        action(Action::Retry, "Retry", true),
        action(Action::Reload, "Reload", true),
        action(Action::Discard, "Discard", true),
    ];
    snapshot
}

#[gpui_kit::test]
fn retry_after_an_outcome_not_known_runs_the_same_write_as_a_retry(cx: &mut TestAppContext) {
    let save = Effect {
        id: RequestId(7),
        request: Request::Update {
            path: "companies".to_owned(),
            record: RecordTarget::Id(1),
            changes: serde_json::Map::from_iter([("abbr".to_owned(), json!("AC"))]),
            expect: RecordVersion::new("1765612345678901"),
        },
        retry_of: None,
    };
    let retry = Effect { id: RequestId(8), retry_of: Some(RequestId(7)), ..save.clone() };
    let script = Script {
        replies: vec![(Action::Save, vec![save.clone()]), (Action::Retry, vec![retry.clone()])],
        after_event: Some(company_form_outcome_unknown()),
        answer: Err(Failure::OutcomeUnknown),
        ..Script::showing(company_form())
    };
    let (window, log) = open(cx, script);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(action_id(Action::Retry)).is_none());
        window.click(action_id(Action::Save), cx);
    })
    .unwrap();
    // The backend's answer reaches the model, which now offers Retry.
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(action_id(Action::Save)).is_none());
        assert_ne!(window.find(action_id(Action::Retry)).disabled(), Some(true));
        window.click(action_id(Action::Retry), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let log = log.borrow();
    assert_eq!(
        log.commands,
        vec![Command::Invoke { action: Action::Save }, Command::Invoke { action: Action::Retry }]
    );
    assert_eq!(log.effects, vec![save, retry]);
    let unknown = |id| Event::Answered { id: RequestId(id), outcome: Err(Failure::OutcomeUnknown) };
    assert_eq!(log.events, vec![unknown(7), unknown(8)]);
}
