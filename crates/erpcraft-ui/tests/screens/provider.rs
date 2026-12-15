// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through the tenant's provider: leaving the tenant field is sent as `LeaveField`
//! and keeps a typed password, the provider's button, and the wait for the browser with its
//! Cancel button.

use erpcraft_ui::{BUSY_ID, NOTICE_ID, action_id, field_id};
use erpcraft_ui_model::{Action, Command, Effect, Event, Request, RequestId};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext};
use serde_json::json;

use crate::snapshots::{sign_in_form, sign_in_with_provider, waiting_for_browser};
use crate::support::{Script, open};

/// Makes `window` the active one: only an active window says that a field lost the focus.
fn activate(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, _| window.activate_window()).unwrap();
    cx.run_until_parked();
}

fn leave(name: &str) -> Command {
    Command::LeaveField { name: name.to_owned() }
}

#[gpui_kit::test]
fn leaving_a_field_sends_leave_field_and_keeps_the_typed_password(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(sign_in_form()));
    activate(window.into(), cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("password"), cx);
        window.input("pw", cx);
        window.click(field_id("tenant"), cx);
        window.input("acme", cx);
        window.click(field_id("email"), cx);
        window.render_frame(cx);
        // Back in the password, typing goes on after what was typed before: leaving the fields
        // dropped nothing. (A masked input reports no value, so its text is read through what
        // typing into it sends; the click lands past the end of the short text.)
        window.click(field_id("password"), cx);
        window.input("x", cx);
    })
    .unwrap();
    let log = log.borrow();
    assert!(log.commands.contains(&leave("password")), "{:?}", log.commands);
    assert!(log.commands.contains(&leave("tenant")), "{:?}", log.commands);
    let typed = Command::SetField { name: "password".to_owned(), value: json!("pwx") };
    assert_eq!(log.commands.last(), Some(&typed));
}

#[gpui_kit::test]
fn leaving_the_tenant_field_runs_the_question_it_asks(cx: &mut TestAppContext) {
    let effect = Effect {
        id: RequestId(1),
        request: Request::SignInMethods { tenant: "acme".to_owned() },
        retry_of: None,
    };
    let script = Script { reply: Ok(vec![effect.clone()]), ..Script::showing(sign_in_form()) };
    let (window, log) = open(cx, script);
    activate(window.into(), cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("tenant"), cx);
        window.click(field_id("email"), cx);
    })
    .unwrap();
    cx.run_until_parked();
    let log = log.borrow();
    assert_eq!(log.commands, vec![leave("tenant")]);
    assert_eq!(log.effects, vec![effect]);
    assert!(matches!(&log.events[..], [Event::Answered { id: RequestId(1), .. }]));
}

#[gpui_kit::test]
fn the_providers_button_is_drawn_first_and_signs_in_through_it(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(sign_in_with_provider()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let provider = window.find(action_id(Action::SignInWithProvider));
        assert_eq!(provider.label(), Some("Sign in with Contoso"));
        assert_ne!(provider.disabled(), Some(true));
        assert_eq!(window.find(action_id(Action::SignIn)).disabled(), Some(true));
        assert!(window.try_find(action_id(Action::Cancel)).is_none());
        window.click(action_id(Action::SignInWithProvider), cx);
    })
    .unwrap();
    let expected = Command::Invoke { action: Action::SignInWithProvider };
    assert_eq!(log.borrow().commands, vec![expected]);
}

#[gpui_kit::test]
fn waiting_for_the_browser_says_so_and_offers_cancel(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(waiting_for_browser()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(BUSY_ID).visible());
        let notice = window.find(NOTICE_ID);
        assert_eq!(notice.role(), Some(Role::Status));
        assert!(notice.label().is_some_and(|text| text.contains("Cancel stops waiting")));
        let provider = window.find(action_id(Action::SignInWithProvider));
        assert_eq!(provider.disabled(), Some(true));
        let cancel = window.find(action_id(Action::Cancel));
        assert_eq!(cancel.label(), Some("Cancel"));
        assert_ne!(cancel.disabled(), Some(true));
        window.click(action_id(Action::Cancel), cx);
    })
    .unwrap();
    assert_eq!(log.borrow().commands, vec![Command::Invoke { action: Action::Cancel }]);
}
