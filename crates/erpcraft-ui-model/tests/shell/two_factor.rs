// SPDX-License-Identifier: AGPL-3.0-only
//! Two-factor sign-in (#23): a right password answered `SECOND_FACTOR_REQUIRED` moves the form
//! to a code step, which sends the same sign-in again with the code, for the password and the
//! directory alike; a wrong code stays and empties the field, Cancel and other refusals go back
//! to the three fields, and neither a snapshot nor `Debug` output holds the password or `Debug`
//! output the code.

use erpcraft_api::{ApiError, ErrorCode};
use erpcraft_ui_model::{
    Action, Answer, Command, CommandError, Credentials, Failure, FieldState, NoticeLevel, Request,
    Route, Shell, SignInMethods, SignInProvider, SignInProviderKind,
};
use serde_json::{Value, json};

use crate::support::{
    act, answer, credentials, data, effect, enabled, fail, field, field_of, filled_sign_in,
    invoke, set, value_of,
};

/// The password the directory's tests type.
const DIRECTORY_PASSWORD: &str = "Correct horse 1";

/// A way of signing in: its action, the request it sends, what that request carries, a shell
/// with the three fields filled for it, and the number its first sign-in gets.
struct Way {
    action: Action,
    request: fn(Credentials) -> Request,
    sent: fn() -> Credentials,
    filled: fn() -> Shell,
    first: u64,
}

/// ERPCraft's own password and the tenant's directory.
fn ways() -> [Way; 2] {
    [
        Way {
            action: Action::SignIn,
            request: Request::SignIn,
            sent: credentials,
            filled: filled_sign_in,
            first: 1,
        },
        Way {
            action: Action::SignInWithDirectory,
            request: Request::DirectorySignIn,
            sent: ana,
            filled: filled_directory,
            first: 2,
        },
    ]
}

/// What a directory sign-in sends for Ana.
fn ana() -> Credentials {
    Credentials {
        tenant: "acme".to_owned(),
        email: "CONTOSO\\ana".to_owned(),
        password: DIRECTORY_PASSWORD.to_owned(),
        code: None,
    }
}

/// The sign-in form for `acme`, whose methods came back (request 1) as the Contoso directory,
/// with Ana's user name and password typed.
fn filled_directory() -> Shell {
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    shell.dispatch(Command::LeaveField { name: "tenant".to_owned() }).unwrap();
    let provider =
        SignInProvider { label: "Contoso".to_owned(), kind: SignInProviderKind::Directory };
    let methods = SignInMethods { password: true, provider: Some(provider) };
    assert_eq!(answer(&mut shell, 1, Answer::SignInMethods(methods)), vec![]);
    set(&mut shell, "email", json!("CONTOSO\\ana")).unwrap();
    set(&mut shell, "password", json!(DIRECTORY_PASSWORD)).unwrap();
    shell
}

fn refused(code: ErrorCode, message: &str) -> Failure {
    Failure::Refused(ApiError::new(code, message))
}

/// The number of the request after `id` (the workspace's lints refuse plain arithmetic).
fn next(id: u64) -> u64 {
    id.checked_add(1).unwrap()
}

/// Signed in `way` and asked for a code: at the code step.
fn asked(way: &Way) -> Shell {
    let mut shell = (way.filled)();
    let sent = invoke(&mut shell, way.action).unwrap();
    assert_eq!(sent, vec![effect(way.first, (way.request)((way.sent)()))]);
    let required = refused(ErrorCode::SecondFactorRequired, "Enter the code.");
    assert_eq!(fail(&mut shell, way.first, required), vec![]);
    shell
}

/// At the code step with `code` typed and sent: the request's number.
fn sent_code(way: &Way, code: &str) -> (Shell, u64) {
    let mut shell = asked(way);
    set(&mut shell, "code", json!(code)).unwrap();
    let id = next(way.first);
    let resent = Credentials { code: Some(code.trim().to_owned()), ..(way.sent)() };
    assert_eq!(invoke(&mut shell, way.action).unwrap(), vec![effect(id, (way.request)(resent))]);
    (shell, id)
}

/// The names of the fields the open screen shows.
fn field_names(shell: &Shell) -> Vec<String> {
    let snapshot = shell.snapshot();
    snapshot.sections.into_iter().flat_map(|section| section.fields).map(|f| f.name).collect()
}

fn notice_text(shell: &Shell) -> String {
    shell.snapshot().notice.expect("a notice").text
}

#[test]
fn a_right_password_asked_for_a_code_shows_only_the_code_field() {
    for way in ways() {
        let shell = asked(&way);
        let snapshot = shell.snapshot();
        assert_eq!(snapshot.route, Route::SignIn);
        assert!(!snapshot.busy);
        let code = FieldState {
            required: true,
            ..field("code", "Code from your authenticator app, or a recovery code", data(64))
        };
        assert_eq!(snapshot.sections.len(), 1);
        assert_eq!(snapshot.sections[0].fields, vec![code]);
        let notice = snapshot.notice.expect("a notice");
        assert_eq!(notice.level, NoticeLevel::Info);
        assert!(notice.text.contains("authenticator app"), "{}", notice.text);
        let continue_and_cancel =
            vec![act(way.action, "Continue", false), act(Action::Cancel, "Cancel", true)];
        assert_eq!(snapshot.actions, continue_and_cancel);
    }
}

#[test]
fn the_code_is_sent_with_everything_the_first_request_carried_and_signs_in() {
    for way in ways() {
        // Stray spaces at either end are not sent; the server judges the rest.
        let (mut shell, id) = sent_code(&way, " 123 456 ");
        assert!(shell.snapshot().busy);
        let home = answer(&mut shell, id, Answer::SignedIn);
        assert_eq!(home, vec![effect(next(id), Request::RecordTypes)]);
        assert_eq!(shell.snapshot().route, Route::Home);
    }
}

#[test]
fn a_code_not_filled_or_too_long_is_not_sent() {
    let ways = ways();
    let way = &ways[0];
    let mut shell = asked(way);
    for (code, error) in [
        (json!("   "), None),
        (json!(123_456), Some("Enter text.")),
        (json!("1".repeat(65)), Some("Enter at most 64 characters.")),
    ] {
        set(&mut shell, "code", code).unwrap();
        assert_eq!(field_of(&shell, "code").error.as_deref(), error);
        assert_eq!(enabled(&shell, way.action), Some(false));
        assert_eq!(invoke(&mut shell, way.action), Err(CommandError::NotAvailable(way.action)));
    }
    set(&mut shell, "code", json!("1".repeat(64))).unwrap();
    assert_eq!(enabled(&shell, way.action), Some(true));
}

#[test]
fn a_wrong_code_stays_empties_the_field_and_another_can_be_sent() {
    for way in ways() {
        for code in [ErrorCode::SecondFactorInvalid, ErrorCode::SecondFactorRequired] {
            let (mut shell, id) = sent_code(&way, "000000");
            assert_eq!(fail(&mut shell, id, refused(code, "Server text.")), vec![]);
            assert_eq!(field_names(&shell), ["code"]);
            assert_eq!(value_of(&shell, "code"), Value::Null);
            let notice = shell.snapshot().notice.expect("a notice");
            assert_eq!(notice.level, NoticeLevel::Error);
            assert!(notice.text.contains("wrong, already used or too old"), "{}", notice.text);
            assert!(notice.text.contains("recovery code"), "{}", notice.text);
            // The password is still held: a new code is all it takes.
            set(&mut shell, "code", json!("ABCD-EFGH-IJKL")).unwrap();
            let resent = Credentials { code: Some("ABCD-EFGH-IJKL".to_owned()), ..(way.sent)() };
            let expected = vec![effect(next(id), (way.request)(resent))];
            assert_eq!(invoke(&mut shell, way.action).unwrap(), expected);
        }
    }
}

#[test]
fn a_rate_limit_or_a_server_unavailable_or_unreachable_keeps_the_code_step() {
    for way in ways() {
        for (failure, says) in [
            (refused(ErrorCode::RateLimited, "Too many attempts."), "Too many attempts."),
            (refused(ErrorCode::Unavailable, "Use a recovery code."), "Use a recovery code."),
            (Failure::Unreachable, "The server could not be reached"),
        ] {
            let (mut shell, id) = sent_code(&way, "123456");
            assert_eq!(fail(&mut shell, id, failure), vec![]);
            assert_eq!(field_names(&shell), ["code"]);
            assert!(notice_text(&shell).starts_with(says), "{}", notice_text(&shell));
            // The code is kept, so trying again is one press.
            assert_eq!(enabled(&shell, way.action), Some(true));
            assert_eq!(invoke(&mut shell, way.action).unwrap().len(), 1);
        }
    }
}

#[test]
fn cancel_goes_back_to_the_form_and_the_password_must_be_typed_again() {
    for way in ways() {
        let mut shell = asked(&way);
        set(&mut shell, "code", json!("123456")).unwrap();
        assert_eq!(invoke(&mut shell, Action::Cancel), Ok(vec![]));
        let snapshot = shell.snapshot();
        assert_eq!(field_names(&shell), ["tenant", "email", "password"]);
        assert_eq!(value_of(&shell, "tenant"), json!("acme"));
        assert_eq!(snapshot.notice, None);
        assert_eq!(enabled(&shell, way.action), Some(false));
        assert_eq!(invoke(&mut shell, way.action), Err(CommandError::NotAvailable(way.action)));
        set(&mut shell, "password", json!((way.sent)().password)).unwrap();
        let again = invoke(&mut shell, way.action).unwrap();
        assert_eq!(again, vec![effect(next(way.first), (way.request)((way.sent)()))]);
    }
}

#[test]
fn another_refusal_at_the_code_step_goes_back_to_the_form_with_its_text() {
    let texts = ["Invalid credentials.", "The user name or password is wrong"];
    for (way, says) in ways().iter().zip(texts) {
        let (mut shell, id) = sent_code(way, "123456");
        let wrong = refused(ErrorCode::Unauthenticated, "Invalid credentials.");
        assert_eq!(fail(&mut shell, id, wrong), vec![]);
        assert_eq!(field_names(&shell), ["tenant", "email", "password"]);
        assert!(notice_text(&shell).starts_with(says), "{}", notice_text(&shell));
        assert_eq!(enabled(&shell, way.action), Some(false), "the password is gone");
        // Asked for a code again later, the field starts empty.
        set(&mut shell, "password", json!((way.sent)().password)).unwrap();
        invoke(&mut shell, way.action).unwrap();
        let required = refused(ErrorCode::SecondFactorRequired, "Enter the code.");
        fail(&mut shell, next(id), required);
        assert_eq!(value_of(&shell, "code"), Value::Null);
    }
}

#[test]
fn a_refusal_with_no_text_of_its_own_shows_the_servers_message() {
    let message = "The request could not be read.";
    for way in ways() {
        // At the three fields, a refusal the form has no text for, and a code refused before
        // any was asked for (not expected).
        for code in [ErrorCode::BadRequest, ErrorCode::SecondFactorInvalid] {
            let mut shell = (way.filled)();
            invoke(&mut shell, way.action).unwrap();
            fail(&mut shell, way.first, refused(code, message));
            assert_eq!(notice_text(&shell), message, "{code:?}");
            assert_eq!(field_names(&shell), ["tenant", "email", "password"]);
        }
        // At the code step.
        let (mut shell, id) = sent_code(&way, "123456");
        fail(&mut shell, id, refused(ErrorCode::BadRequest, message));
        assert_eq!(notice_text(&shell), message);
    }
}

#[test]
fn neither_a_snapshot_nor_debug_output_holds_the_password_nor_debug_output_the_code() {
    for way in ways() {
        let password = (way.sent)().password;
        let mut shell = asked(&way);
        set(&mut shell, "code", json!("ABCD-EFGH")).unwrap();
        let shown = serde_json::to_string(&shell.snapshot()).unwrap();
        assert!(!shown.contains(&password), "{shown}");
        let debug = format!("{shell:?}");
        assert!(!debug.contains(&password) && !debug.contains("ABCD-EFGH"), "{debug}");
        let sent = invoke(&mut shell, way.action).unwrap();
        let debug = format!("{sent:?}");
        assert!(!debug.contains(&password) && !debug.contains("ABCD-EFGH"), "{debug}");
        // A wrong code is gone from the snapshot too.
        fail(&mut shell, next(way.first), refused(ErrorCode::SecondFactorInvalid, "Wrong."));
        assert!(!serde_json::to_string(&shell.snapshot()).unwrap().contains("ABCD-EFGH"));
        assert!(!format!("{shell:?}").contains(&password));
    }
}

#[test]
fn nothing_is_typed_sent_or_cancelled_while_the_code_is_out() {
    let ways = ways();
    let way = &ways[0];
    let (mut shell, _) = sent_code(way, "123456");
    assert_eq!(
        shell.snapshot().actions,
        vec![act(way.action, "Continue", false), act(Action::Cancel, "Cancel", false)]
    );
    assert_eq!(set(&mut shell, "code", json!("654321")), Err(CommandError::Busy));
    assert_eq!(invoke(&mut shell, way.action), Err(CommandError::Busy));
    assert_eq!(invoke(&mut shell, Action::Cancel), Err(CommandError::NotAvailable(Action::Cancel)));
    let leave = Command::LeaveField { name: "code".to_owned() };
    assert_eq!(shell.dispatch(leave), Ok(vec![]));
}

#[test]
fn the_code_step_has_no_other_field() {
    let mut shell = asked(&ways()[0]);
    let refused_field = CommandError::NoSuchField("password".to_owned());
    assert_eq!(set(&mut shell, "password", json!("x")), Err(refused_field));
    let leave = Command::LeaveField { name: "tenant".to_owned() };
    assert_eq!(shell.dispatch(leave), Err(CommandError::NoSuchField("tenant".to_owned())));
    let leave = Command::LeaveField { name: "code".to_owned() };
    assert_eq!(shell.dispatch(leave), Ok(vec![]));
}
