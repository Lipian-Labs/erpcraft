// SPDX-License-Identifier: AGPL-3.0-only
//! The two-factor screen, opened from home: the set-up step's password sent with Enter and then
//! emptied; the secret and the `otpauth://` address shown read-only, their text selectable and
//! copyable, with Enter sending the app's first code; the recovery codes shown one per line and
//! copyable whole; Enter doing nothing where the screen offers both new recovery codes and turning
//! the factor off; the code input emptied when the model empties the field; and the screen's
//! actions drawn with their labels. The snapshots are written by hand, as the model would give
//! them.

use erpcraft_api::FieldKind;
use erpcraft_ui::{NOTICE_ID, TITLE_ID, action_id, field_id, field_qr_code_id};
use erpcraft_ui_model::{
    Action, ActionState, Command, Effect, FieldState, Notice, NoticeLevel, Request, RequestId,
    Route, SectionState, Snapshot,
};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{App, AppContext as _, Role, TestAppContext, px};
use serde_json::{Value, json};

use crate::snapshots::{action, company_form, field};
use crate::support::{Script, open};

/// The secret for the authenticator app, and the same as an `otpauth://` address.
const SECRET: &str = "JBSWY3DPEHPK3PXP";
const OTPAUTH_URI: &str = "otpauth://totp/acme:ana?secret=JBSWY3DPEHPK3PXP";
/// The recovery codes, as the model shows them: one per line.
const RECOVERY_CODES: &str = "AAAA-BBBB-CCCC-DDDD\nEEEE-FFFF-GGGG-HHHH\nJJJJ-KKKK-LLLL-MMMM";

/// The keys that select all of an input's text and copy it, as GPUI names them here.
#[cfg(target_os = "macos")]
const SELECT_ALL: &str = "cmd-a";
#[cfg(not(target_os = "macos"))]
const SELECT_ALL: &str = "ctrl-a";
#[cfg(target_os = "macos")]
const COPY: &str = "cmd-c";
#[cfg(not(target_os = "macos"))]
const COPY: &str = "ctrl-c";

/// The two-factor screen with `fields` and `actions`, plus Cancel.
fn screen(fields: Vec<FieldState>, mut actions: Vec<ActionState>) -> Snapshot {
    actions.push(action(Action::Cancel, "Back to home", true));
    Snapshot {
        route: Route::TwoFactor,
        title: "Two-factor sign-in".to_owned(),
        busy: false,
        notice: None,
        sections: vec![SectionState { label: None, fields }],
        table: None,
        actions,
    }
}

/// A field the user may not change, holding `value`.
fn shown(name: &str, label: &str, value: Value) -> FieldState {
    FieldState { value, read_only: true, ..field(name, label, FieldKind::Text) }
}

/// `field`, also drawn as a QR code.
fn scannable(field: FieldState) -> FieldState {
    FieldState { scannable: true, ..field }
}

/// The code field, empty.
fn code() -> FieldState {
    FieldState { required: true, ..field("code", "Code", FieldKind::Data { max_length: 64 }) }
}

/// The factor off: the current password, and Set up.
fn set_up_step() -> Snapshot {
    let password = FieldState {
        secret: true,
        required: true,
        ..field("password", "Current password", FieldKind::Data { max_length: 140 })
    };
    screen(vec![password], vec![action(Action::SetUpTwoFactor, "Set up", true)])
}

/// The set-up begun: the secret and its address shown, the app's first code to type, and Turn
/// on (`enabled` or not).
fn confirm_step(enabled: bool) -> Snapshot {
    let fields = vec![
        shown("secret", "Secret", json!(SECRET)),
        scannable(shown("otpauth_uri", "Address for the app", json!(OTPAUTH_URI))),
        code(),
    ];
    screen(fields, vec![action(Action::ConfirmTwoFactor, "Turn on", enabled)])
}

/// The factor just turned on: the recovery codes shown once.
fn recovery_codes_step() -> Snapshot {
    let codes = shown("recovery_codes", "Recovery codes", json!(RECOVERY_CODES));
    screen(vec![codes], vec![action(Action::Reload, "I have saved them", true)])
}

/// The factor on: a code, then new recovery codes or turning it off.
fn on_step() -> Snapshot {
    let actions = vec![
        action(Action::NewRecoveryCodes, "New recovery codes", true),
        action(Action::TurnOffTwoFactor, "Turn off", true),
    ];
    screen(vec![code()], actions)
}

/// The request a step sends, as the scripted model gives it; its answer brings the next
/// snapshot.
fn sent() -> Effect {
    Effect { id: RequestId(1), request: Request::TwoFactorStatus, retry_of: None }
}

/// Clicks the field `name`, selects all its text and copies it; the text copied.
fn copy_field(window: &mut gpui_kit::Window, name: &str, cx: &mut App) -> Option<String> {
    window.click(field_id(name), cx);
    window.press(SELECT_ALL, cx);
    window.press(COPY, cx);
    cx.read_from_clipboard().and_then(|item| item.text())
}

#[gpui_kit::test]
fn the_set_up_step_sends_the_password_with_enter_and_then_empties_it(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(set_up_step()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(TITLE_ID).label(), Some("Two-factor sign-in"));
        assert_eq!(window.find(action_id(Action::SetUpTwoFactor)).label(), Some("Set up"));
        window.click(field_id("password"), cx);
        window.input("pw", cx);
        window.press("enter", cx);
    })
    .unwrap();
    // Enter reaches the screen as an event of the input, handled once the update above is over:
    // only then is the form sent, and the next frame empties the input.
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        // A masked input reports no value: what typing sends shows the sent password is gone.
        window.click(field_id("password"), cx);
        window.input("x", cx);
    })
    .unwrap();
    let commands = log.borrow().commands.clone();
    let enter = Command::Invoke { action: Action::SetUpTwoFactor };
    assert!(commands.contains(&enter), "{commands:?}");
    let typed = Command::SetField { name: "password".to_owned(), value: json!("x") };
    assert_eq!(commands.last(), Some(&typed));
}

#[gpui_kit::test]
fn the_secret_is_shown_read_only_and_can_be_copied(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(confirm_step(false)));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(field_id("secret")).value(), Some(SECRET));
        assert_eq!(window.find(field_id("otpauth_uri")).value(), Some(OTPAUTH_URI));
        assert_eq!(copy_field(window, "secret", cx).as_deref(), Some(SECRET));
        assert_eq!(copy_field(window, "otpauth_uri", cx).as_deref(), Some(OTPAUTH_URI));
        // Typing into it changes nothing and sends nothing.
        window.click(field_id("secret"), cx);
        window.input("ZZ", cx);
        assert_eq!(window.find(field_id("secret")).value(), Some(SECRET));
    })
    .unwrap();
    assert_eq!(log.borrow().commands, Vec::new());
}

#[gpui_kit::test]
fn the_set_up_step_draws_the_address_as_a_qr_code_under_its_input(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(confirm_step(false)));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let code = window.find(field_qr_code_id("otpauth_uri"));
        assert_eq!(code.role(), Some(Role::Image));
        assert_eq!(code.label(), Some("QR code to scan with your authenticator app"));
        let size = code.bounds().size;
        assert_eq!(size.width, size.height, "a square");
        assert!(size.width >= px(220.) && size.width <= px(280.), "{size:?}");
        // Under the address, which is still shown to copy.
        let address = window.find(field_id("otpauth_uri"));
        assert_eq!(address.value(), Some(OTPAUTH_URI));
        assert!(code.bounds().origin.y > address.bounds().origin.y);
        // Only the scannable field gets one.
        assert!(window.try_find(field_qr_code_id("secret")).is_none());
        assert!(window.try_find(field_qr_code_id("code")).is_none());
    })
    .unwrap();
    assert_eq!(log.borrow().commands, Vec::new());
}

/// Opens `snapshot` and checks that none of its fields has a QR code drawn.
fn draws_no_qr_code(cx: &mut TestAppContext, snapshot: Snapshot) {
    let names: Vec<String> = snapshot
        .sections
        .iter()
        .flat_map(|section| section.fields.iter().map(|field| field.name.clone()))
        .collect();
    let (window, _log) = open(cx, Script::showing(snapshot));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        for name in &names {
            assert!(window.try_find(field_qr_code_id(name)).is_none(), "{name}");
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn no_qr_code_is_drawn_for_the_recovery_codes(cx: &mut TestAppContext) {
    draws_no_qr_code(cx, recovery_codes_step());
}

#[gpui_kit::test]
fn no_qr_code_is_drawn_on_a_plain_form(cx: &mut TestAppContext) {
    draws_no_qr_code(cx, company_form());
}

#[gpui_kit::test]
fn a_scannable_value_that_cannot_be_encoded_is_drawn_without_a_code(cx: &mut TestAppContext) {
    let too_long = "a".repeat(3_000);
    let fields = vec![
        scannable(shown("otpauth_uri", "Address for the app", json!(too_long))),
        scannable(shown("secret", "Secret", json!(12))),
    ];
    let snapshot = screen(fields, vec![action(Action::ConfirmTwoFactor, "Turn on", false)]);
    let (window, _log) = open(cx, Script::showing(snapshot));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find(field_id("otpauth_uri")).value(), Some(too_long.as_str()));
        for name in ["otpauth_uri", "secret"] {
            assert!(window.try_find(field_qr_code_id(name)).is_none(), "{name}");
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn enter_in_the_code_sends_the_confirm_even_before_it_is_enabled(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(confirm_step(false)));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let send = window.find(action_id(Action::ConfirmTwoFactor));
        assert_eq!(send.label(), Some("Turn on"));
        window.click(field_id("code"), cx);
        window.input("1", cx);
        window.press("enter", cx);
    })
    .unwrap();
    let expected = Command::Invoke { action: Action::ConfirmTwoFactor };
    assert_eq!(log.borrow().commands.last(), Some(&expected));
}

#[gpui_kit::test]
fn the_recovery_codes_are_shown_one_per_line_and_copied_whole(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(recovery_codes_step()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let codes = window.find(field_id("recovery_codes"));
        assert_eq!(codes.label(), Some("Recovery codes"));
        assert_eq!(copy_field(window, "recovery_codes", cx).as_deref(), Some(RECOVERY_CODES));
        let leave = window.find(action_id(Action::Reload));
        assert_eq!(leave.label(), Some("I have saved them"));
    })
    .unwrap();
    assert_eq!(log.borrow().commands, Vec::new());
}

#[gpui_kit::test]
fn enter_does_nothing_where_both_new_codes_and_turning_off_are_offered(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(on_step()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let new_codes = window.find(action_id(Action::NewRecoveryCodes));
        assert_eq!(new_codes.label(), Some("New recovery codes"));
        assert_eq!(window.find(action_id(Action::TurnOffTwoFactor)).label(), Some("Turn off"));
        window.click(field_id("code"), cx);
        window.input("1", cx);
        window.press("enter", cx);
    })
    .unwrap();
    let typed = Command::SetField { name: "code".to_owned(), value: json!("1") };
    assert_eq!(log.borrow().commands, vec![typed]);
}

#[gpui_kit::test]
fn the_turn_off_button_sends_its_action(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(on_step()));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(action_id(Action::TurnOffTwoFactor), cx);
    })
    .unwrap();
    let expected = vec![Command::Invoke { action: Action::TurnOffTwoFactor }];
    assert_eq!(log.borrow().commands, expected);
}

/// The factor on after a wrong code: the code field emptied and the notice saying so.
fn wrong_code() -> Snapshot {
    let mut snapshot = on_step();
    snapshot.notice = Some(Notice {
        level: NoticeLevel::Error,
        text: "That code is wrong, already used or too old.".to_owned(),
    });
    snapshot
}

#[gpui_kit::test]
fn a_wrong_code_empties_the_code_input(cx: &mut TestAppContext) {
    let script = Script {
        replies: vec![(Action::TurnOffTwoFactor, vec![sent()])],
        after_event: Some(wrong_code()),
        ..Script::showing(on_step())
    };
    let (window, _log) = open(cx, script);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("code"), cx);
        window.input("000000", cx);
    })
    .unwrap();
    // The edits reach the model when the update ends, so Turn off is clicked in its own.
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(action_id(Action::TurnOffTwoFactor), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let value = window.find(field_id("code")).value().map(str::to_owned);
        assert!(matches!(value.as_deref(), None | Some("")), "{value:?}");
        assert!(window.find(NOTICE_ID).label().is_some_and(|text| text.contains("wrong")));
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_code_input_takes_the_focus_when_the_confirm_step_opens(cx: &mut TestAppContext) {
    let script = Script {
        replies: vec![(Action::SetUpTwoFactor, vec![sent()])],
        after_event: Some(confirm_step(false)),
        ..Script::showing(set_up_step())
    };
    let (window, log) = open(cx, script);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(action_id(Action::SetUpTwoFactor), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        // No click: the typing goes where the focus is, past the read-only secret.
        window.input("7", cx);
    })
    .unwrap();
    let typed = Command::SetField { name: "code".to_owned(), value: json!("7") };
    assert_eq!(log.borrow().commands.last(), Some(&typed));
}
