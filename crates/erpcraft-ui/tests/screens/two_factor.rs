// SPDX-License-Identifier: AGPL-3.0-only
//! A two-factor sign-in's code step: its one field and Continue and Cancel drawn, Enter sending
//! whichever way the step offers, the code input emptied when the model empties the field after
//! a wrong code, and the focus put in the code input when the step opens.

use erpcraft_api::FieldKind;
use erpcraft_ui::{NOTICE_ID, action_id, field_id};
use erpcraft_ui_model::{
    Action, Command, Effect, FieldState, Notice, NoticeLevel, Request, RequestId, SectionState,
    Snapshot,
};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext as _, TestAppContext};
use serde_json::json;

use crate::snapshots::{action, field, sign_in_form};
use crate::support::{Script, open};

/// The code field's label, as the model gives it.
const CODE_LABEL: &str = "Code from your authenticator app, or a recovery code";

/// The sign-in form at its code step: the code field, a notice, and Continue (sending `way`,
/// `enabled` or not) and Cancel.
fn code_step(way: Action, enabled: bool) -> Snapshot {
    let kind = FieldKind::Data { max_length: 64 };
    let code = FieldState { required: true, ..field("code", CODE_LABEL, kind) };
    Snapshot {
        notice: Some(Notice {
            level: NoticeLevel::Info,
            text: "Enter the code your authenticator app shows now.".to_owned(),
        }),
        sections: vec![SectionState { label: None, fields: vec![code] }],
        actions: vec![action(way, "Continue", enabled), action(Action::Cancel, "Cancel", true)],
        ..sign_in_form()
    }
}

/// The code step after a wrong code: the field emptied and the notice saying so.
fn wrong_code() -> Snapshot {
    let mut snapshot = code_step(Action::SignIn, false);
    snapshot.notice = Some(Notice {
        level: NoticeLevel::Error,
        text: "That code is wrong, already used or too old.".to_owned(),
    });
    snapshot
}

/// The request a sign-in sends, as the scripted model gives it; its answer brings the next
/// snapshot.
fn sent() -> Effect {
    Effect { id: RequestId(1), request: Request::RecordTypes, retry_of: None }
}

#[gpui_kit::test]
fn the_code_step_draws_only_the_code_field_and_continue_and_cancel(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(code_step(Action::SignIn, true)));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let name = format!("{CODE_LABEL}, required");
        assert_eq!(window.find(field_id("code")).label(), Some(name.as_str()));
        assert!(window.try_find(field_id("tenant")).is_none());
        assert!(window.try_find(field_id("password")).is_none());
        assert!(window.find(NOTICE_ID).label().is_some_and(|text| text.contains("code")));
        let send = window.find(action_id(Action::SignIn));
        assert_eq!(send.label(), Some("Continue"));
        assert_ne!(send.disabled(), Some(true));
        assert_eq!(window.find(action_id(Action::Cancel)).label(), Some("Cancel"));
        window.click(action_id(Action::Cancel), cx);
    })
    .unwrap();
    assert_eq!(log.borrow().commands, vec![Command::Invoke { action: Action::Cancel }]);
}

/// Opens `snapshot`, types a code and presses Enter; the commands sent.
fn enter_on(snapshot: Snapshot, cx: &mut TestAppContext) -> Vec<Command> {
    let (window, log) = open(cx, Script::showing(snapshot));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("code"), cx);
        window.input("1", cx);
        window.press("enter", cx);
    })
    .unwrap();
    log.borrow().commands.clone()
}

#[gpui_kit::test]
fn enter_at_the_code_step_of_a_password_sign_in_sends_the_code(cx: &mut TestAppContext) {
    let commands = enter_on(code_step(Action::SignIn, true), cx);
    let expected = Command::Invoke { action: Action::SignIn };
    assert_eq!(commands.last(), Some(&expected), "{commands:?}");
}

#[gpui_kit::test]
fn enter_at_the_code_step_of_a_directory_sign_in_sends_the_code(cx: &mut TestAppContext) {
    let commands = enter_on(code_step(Action::SignInWithDirectory, true), cx);
    let expected = Command::Invoke { action: Action::SignInWithDirectory };
    assert_eq!(commands.last(), Some(&expected), "{commands:?}");
}

#[gpui_kit::test]
fn enter_before_the_code_is_filled_is_still_the_steps_own_action(cx: &mut TestAppContext) {
    // The model refuses it as not enabled, rather than as an action the step does not offer.
    let commands = enter_on(code_step(Action::SignInWithDirectory, false), cx);
    let expected = Command::Invoke { action: Action::SignInWithDirectory };
    assert_eq!(commands.last(), Some(&expected), "{commands:?}");
}

#[gpui_kit::test]
fn a_wrong_code_empties_the_code_input(cx: &mut TestAppContext) {
    let script = Script {
        replies: vec![(Action::SignIn, vec![sent()])],
        after_event: Some(wrong_code()),
        ..Script::showing(code_step(Action::SignIn, true))
    };
    let (window, log) = open(cx, script);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("code"), cx);
        window.input("000000", cx);
        assert_eq!(window.find(field_id("code")).value(), Some("000000"));
    })
    .unwrap();
    // The edits reach the model when the update ends, so Continue is clicked in its own.
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(action_id(Action::SignIn), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let value = window.find(field_id("code")).value().map(str::to_owned);
        assert!(matches!(value.as_deref(), None | Some("")), "{value:?}");
        let notice = window.find(NOTICE_ID);
        assert!(notice.label().is_some_and(|text| text.contains("wrong")));
    })
    .unwrap();
    let typed = Command::SetField { name: "code".to_owned(), value: json!("000000") };
    assert!(log.borrow().commands.contains(&typed));
}

#[gpui_kit::test]
fn the_code_input_takes_the_focus_when_the_step_opens(cx: &mut TestAppContext) {
    let script = Script {
        replies: vec![(Action::SignIn, vec![sent()])],
        after_event: Some(code_step(Action::SignIn, false)),
        ..Script::showing(sign_in_form())
    };
    let (window, log) = open(cx, script);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(action_id(Action::SignIn), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        // No click: the typing goes where the focus is.
        window.input("7", cx);
    })
    .unwrap();
    let typed = Command::SetField { name: "code".to_owned(), value: json!("7") };
    assert_eq!(log.borrow().commands.last(), Some(&typed));
}
