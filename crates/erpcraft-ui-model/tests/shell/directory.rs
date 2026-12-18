// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in with the tenant's LDAP directory (#103): the second field takes a user name, the
//! directory's button sends both fields with no browser and is enabled only once they are
//! filled, the password still works, the password is emptied whatever the answer, and each
//! refusal tells the user what to do.

use erpcraft_api::{ApiError, ErrorCode};
use erpcraft_ui_model::{
    Action, Answer, Command, Credentials, Effect, Failure, NoticeLevel, Request, Route, Shell,
    SignInMethods, SignInProvider, SignInProviderKind,
};
use serde_json::json;

use crate::support::{act, answer, effect, enabled, fail, invoke, set};

/// The sign-in form for `acme`, whose methods came back (request 1) as `password` and the
/// Contoso directory.
fn with_directory(password: bool) -> Shell {
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    shell.dispatch(Command::LeaveField { name: "tenant".to_owned() }).unwrap();
    let provider =
        SignInProvider { label: "Contoso".to_owned(), kind: SignInProviderKind::Directory };
    let methods = SignInMethods { password, provider: Some(provider) };
    assert_eq!(answer(&mut shell, 1, Answer::SignInMethods(methods)), vec![]);
    shell
}

/// As [`with_directory`], with Ana's user name and password typed.
fn filled() -> Shell {
    let mut shell = with_directory(true);
    set(&mut shell, "email", json!("CONTOSO\\ana")).unwrap();
    set(&mut shell, "password", json!("Correct horse 1")).unwrap();
    shell
}

fn ana() -> Credentials {
    Credentials {
        tenant: "acme".to_owned(),
        email: "CONTOSO\\ana".to_owned(),
        password: "Correct horse 1".to_owned(),
        code: None,
    }
}

/// The label the snapshot gives the field `name`.
fn label(shell: &Shell, name: &str) -> String {
    let snapshot = shell.snapshot();
    let field = snapshot.sections[0].fields.iter().find(|field| field.name == name).unwrap();
    field.label.clone()
}

#[test]
fn the_second_field_takes_an_email_or_a_user_name() {
    let shell = with_directory(true);
    assert_eq!(label(&shell, "email"), "Email or user name");
    assert_eq!(label(&Shell::new(), "email"), "Email", "without a directory it is as it was");
}

#[test]
fn the_directory_is_offered_after_the_password_and_waits_for_both_fields() {
    let mut shell = with_directory(true);
    let expected = vec![
        act(Action::SignIn, "Sign in with password", false),
        act(Action::SignInWithDirectory, "Sign in with Contoso", false),
    ];
    assert_eq!(shell.snapshot().actions, expected);
    set(&mut shell, "email", json!("ana")).unwrap();
    assert_eq!(enabled(&shell, Action::SignInWithDirectory), Some(false));
    set(&mut shell, "password", json!("Correct horse 1")).unwrap();
    assert_eq!(enabled(&shell, Action::SignInWithDirectory), Some(true));
    assert_eq!(enabled(&shell, Action::SignInWithProvider), None, "no browser is offered");
}

fn password_error(shell: &Shell) -> Option<String> {
    let snapshot = shell.snapshot();
    let mut fields = snapshot.sections.iter().flat_map(|section| section.fields.iter());
    fields.find(|field| field.name == "password").and_then(|field| field.error.clone())
}

#[test]
fn a_directory_password_may_be_longer_than_ours() {
    let mut shell = filled();
    let offered = |shell: &Shell| {
        (enabled(shell, Action::SignIn), enabled(shell, Action::SignInWithDirectory))
    };
    for (password, expected) in [
        ("x".repeat(128), (Some(true), Some(true))),
        ("x".repeat(129), (Some(false), Some(true))),
        ("x".repeat(1_024), (Some(false), Some(true))),
        ("x".repeat(1_025), (Some(false), Some(false))),
        ("é".repeat(512), (Some(false), Some(true))),
        // 513 characters of two bytes each: more bytes than a directory is asked about.
        ("é".repeat(513), (Some(false), Some(false))),
    ] {
        set(&mut shell, "password", json!(password)).unwrap();
        assert_eq!(offered(&shell), expected, "{} bytes", password.len());
        // A password no button takes says why on its field.
        let error = password_error(&shell);
        assert_eq!(error.is_some(), expected.1 == Some(false), "{error:?}");
    }
    let long = "x".repeat(129);
    set(&mut shell, "password", json!(long)).unwrap();
    let sent = invoke(&mut shell, Action::SignInWithDirectory).unwrap();
    let credentials = Credentials { password: long, ..ana() };
    assert_eq!(sent, vec![effect(2, Request::DirectorySignIn(credentials))]);
}

#[test]
fn with_passwords_off_the_directory_comes_first() {
    let shell = with_directory(false);
    let actions: Vec<Action> = shell.snapshot().actions.iter().map(|state| state.action).collect();
    assert_eq!(actions, [Action::SignInWithDirectory, Action::SignIn]);
}

#[test]
fn the_directory_sends_both_fields_with_no_browser_and_signs_in() {
    let mut shell = filled();
    let sent = invoke(&mut shell, Action::SignInWithDirectory).unwrap();
    assert_eq!(sent, vec![effect(2, Request::DirectorySignIn(ana()))]);
    assert!(shell.snapshot().busy);
    assert_eq!(enabled(&shell, Action::Cancel), None, "nothing waits for a browser");
    assert_eq!(answer(&mut shell, 2, Answer::SignedIn).len(), 1);
    assert_eq!(shell.snapshot().route, Route::Home);
}

#[test]
fn the_password_still_signs_in_with_the_same_two_fields() {
    let mut shell = filled();
    let sent = invoke(&mut shell, Action::SignIn).unwrap();
    assert_eq!(sent, vec![effect(2, Request::SignIn(ana()))]);
}

#[test]
fn each_refusal_has_its_own_text_and_the_password_must_be_typed_again() {
    let refusals = [
        (ErrorCode::Unauthenticated, "The user name or password is wrong"),
        (ErrorCode::Forbidden, "not linked to a user here"),
        (ErrorCode::RateLimited, "Too many sign-in attempts"),
        (ErrorCode::Unavailable, "directory could not be reached"),
        (ErrorCode::NotFound, "no longer signs in with a directory"),
    ];
    for (code, says) in refusals {
        let mut shell = filled();
        invoke(&mut shell, Action::SignInWithDirectory).unwrap();
        let refusal = ApiError::new(code, "Server text.");
        assert_eq!(fail(&mut shell, 2, Failure::Refused(refusal)), vec![]);
        let snapshot = shell.snapshot();
        let notice = snapshot.notice.expect("a notice");
        assert_eq!(notice.level, NoticeLevel::Error, "{code:?}");
        assert!(notice.text.contains(says), "{code:?}: {}", notice.text);
        assert_eq!(snapshot.route, Route::SignIn);
        assert!(!snapshot.busy);
        // The password was emptied when it was sent: the form needs it typed again.
        assert_eq!(enabled(&shell, Action::SignInWithDirectory), Some(false), "{code:?}");
        assert_eq!(enabled(&shell, Action::SignIn), Some(false), "{code:?}");
    }
}

#[test]
fn a_refusal_without_a_text_of_its_own_shows_the_servers_and_a_lost_answer_says_so() {
    let mut shell = filled();
    invoke(&mut shell, Action::SignInWithDirectory).unwrap();
    let refusal = ApiError::new(ErrorCode::BadRequest, "The user name is too long.");
    fail(&mut shell, 2, Failure::Refused(refusal));
    assert_eq!(shell.snapshot().notice.unwrap().text, "The user name is too long.");
    let mut lost = filled();
    invoke(&mut lost, Action::SignInWithDirectory).unwrap();
    fail(&mut lost, 2, Failure::Unreachable);
    assert!(lost.snapshot().notice.unwrap().text.starts_with("The server could not be reached"));
}

#[test]
fn the_directory_button_is_refused_when_not_offered() {
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    set(&mut shell, "email", json!("ana")).unwrap();
    set(&mut shell, "password", json!("Correct horse 1")).unwrap();
    let refused = invoke(&mut shell, Action::SignInWithDirectory);
    assert!(refused.is_err(), "{refused:?}");
    let mut other_tenant = with_directory(true);
    set(&mut other_tenant, "tenant", json!("globex")).unwrap();
    assert_eq!(enabled(&other_tenant, Action::SignInWithDirectory), None);
    assert!(invoke(&mut filled(), Action::SignInWithProvider).is_err(), "no browser for it");
}

#[test]
fn the_debug_of_a_directory_request_shows_no_password() {
    let shown = format!("{:?}", Request::DirectorySignIn(ana()));
    assert!(!shown.contains("Correct horse"), "{shown}");
    let sent: Vec<Effect> = invoke(&mut filled(), Action::SignInWithDirectory).unwrap();
    assert!(!format!("{sent:?}").contains("Correct horse"));
}
