// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in with the tenant's directory: the directory's button drawn and sending its action,
//! and Enter doing it once it is enabled, the password's button otherwise and for a browser
//! provider.

use erpcraft_ui::{action_id, field_id};
use erpcraft_ui_model::{Action, Command, Snapshot};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext as _, TestAppContext};

use crate::snapshots::{action, sign_in_with_provider};
use crate::support::{Script, open};

/// The sign-in form for a tenant with the Contoso directory, its button `enabled` (both fields
/// filled) or not.
fn sign_in_with_directory(enabled: bool) -> Snapshot {
    let mut snapshot = sign_in_with_provider();
    for field in snapshot.sections.iter_mut().flat_map(|section| section.fields.iter_mut()) {
        if field.name == "email" {
            field.label = "Email or user name".to_owned();
        }
    }
    snapshot.actions = vec![
        action(Action::SignInWithDirectory, "Sign in with Contoso", enabled),
        action(Action::SignIn, "Sign in with password", enabled),
    ];
    snapshot
}

/// Opens `snapshot`, types in the password field and presses Enter; the commands sent.
fn enter_on(snapshot: Snapshot, cx: &mut TestAppContext) -> Vec<Command> {
    let (window, log) = open(cx, Script::showing(snapshot));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(field_id("password"), cx);
        window.input("p", cx);
        window.press("enter", cx);
    })
    .unwrap();
    let commands = log.borrow().commands.clone();
    commands
}

#[gpui_kit::test]
fn the_directorys_button_is_drawn_with_its_label(cx: &mut TestAppContext) {
    let (window, log) = open(cx, Script::showing(sign_in_with_directory(true)));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let directory = window.find(action_id(Action::SignInWithDirectory));
        assert_eq!(directory.label(), Some("Sign in with Contoso"));
        assert_ne!(directory.disabled(), Some(true));
        assert!(window.try_find(action_id(Action::SignInWithProvider)).is_none());
        window.click(action_id(Action::SignInWithDirectory), cx);
    })
    .unwrap();
    let expected = Command::Invoke { action: Action::SignInWithDirectory };
    assert_eq!(log.borrow().commands, vec![expected]);
}

#[gpui_kit::test]
fn enter_signs_in_with_the_directory_once_its_button_is_enabled(cx: &mut TestAppContext) {
    let commands = enter_on(sign_in_with_directory(true), cx);
    let expected = Command::Invoke { action: Action::SignInWithDirectory };
    assert_eq!(commands.last(), Some(&expected), "{commands:?}");
}

#[gpui_kit::test]
fn enter_before_both_fields_are_filled_is_the_password_s(cx: &mut TestAppContext) {
    let commands = enter_on(sign_in_with_directory(false), cx);
    let expected = Command::Invoke { action: Action::SignIn };
    assert_eq!(commands.last(), Some(&expected), "{commands:?}");
}

#[gpui_kit::test]
fn enter_with_a_browser_provider_is_the_password_s_as_before(cx: &mut TestAppContext) {
    let commands = enter_on(sign_in_with_provider(), cx);
    let expected = Command::Invoke { action: Action::SignIn };
    assert_eq!(commands.last(), Some(&expected), "{commands:?}");
}
