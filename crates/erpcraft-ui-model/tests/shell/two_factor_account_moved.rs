// SPDX-License-Identifier: AGPL-3.0-only
//! The two-factor screen (#23) when the account is not as the screen took it to be: a session
//! that ended after the screen was left, the factor turned on or off somewhere else while an
//! answer was lost, a server that wants another password than the way signed in suggests, and
//! the snapshot's `Debug` output, which leaves out what the screen has to draw.

use erpcraft_api::ErrorCode;
use erpcraft_ui_model::{
    Action, Answer, Effect, Failure, NoticeLevel, Request, Route, SetUpProof, Shell,
    TwoFactorStatus,
};
use serde_json::json;

use crate::support::{
    DIRECTORY_PASSWORD, Way, answer, app_secret, at_two_factor, enabled, fail, field_names, invoke,
    notice_of, off, on, only, proof, recovery_codes, refused, send_code, set, setting_up,
    signed_in,
};

/// A code typed in these tests.
const CODE: &str = "654321";

/// Signed in `way`, off, with the set-up sent and answered `failure`: the shell and what
/// followed.
fn set_up_failed(way: Way, failure: Failure) -> (Shell, Vec<Effect>) {
    let mut shell = at_two_factor(way, off());
    if way != Way::Browser {
        set(&mut shell, "password", json!(proof(way).current_password)).unwrap();
    }
    let sent = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
    let followed = fail(&mut shell, sent.id.0, failure);
    (shell, followed)
}

#[test]
fn a_session_that_ended_after_back_still_goes_to_sign_in() {
    let mut shell = signed_in(Way::Password);
    let read = only(invoke(&mut shell, Action::TwoFactor).unwrap());
    assert_eq!(invoke(&mut shell, Action::Back), Ok(vec![]));
    assert_eq!(shell.snapshot().route, Route::Home);
    assert_eq!(fail(&mut shell, read.id.0, Failure::SignedOut), vec![]);
    assert_eq!(shell.snapshot().route, Route::SignIn);
    assert!(notice_of(&shell).text.contains("session has ended"));
}

#[test]
fn a_late_sign_out_of_a_session_already_over_changes_nothing() {
    let mut shell = signed_in(Way::Password);
    let read = only(invoke(&mut shell, Action::TwoFactor).unwrap());
    assert_eq!(invoke(&mut shell, Action::Back), Ok(vec![]));
    only(invoke(&mut shell, Action::SignOut).unwrap());
    let form = shell.snapshot();
    assert_eq!(fail(&mut shell, read.id.0, Failure::SignedOut), vec![]);
    assert_eq!(shell.snapshot(), form, "the form does not say a session ended");
}

#[test]
fn a_lost_set_up_with_the_factor_now_on_does_not_say_to_start_again() {
    let (mut shell, followed) = set_up_failed(Way::Password, Failure::OutcomeUnknown);
    let read = only(followed);
    assert_eq!(read.request, Request::TwoFactorStatus);
    answer(&mut shell, read.id.0, Answer::TwoFactorStatus(on(10)));
    let notice = notice_of(&shell);
    assert_eq!(notice.level, NoticeLevel::Error);
    assert!(notice.text.contains("now on for your account"), "{}", notice.text);
    assert!(!notice.text.contains("Start the set-up again"), "{}", notice.text);
    assert_eq!(enabled(&shell, Action::SetUpTwoFactor), None);
}

#[test]
fn lost_new_codes_with_the_factor_now_off_do_not_ask_for_new_codes() {
    let mut shell = at_two_factor(Way::Password, on(4));
    let sent = send_code(&mut shell, Action::NewRecoveryCodes, CODE);
    let read = only(fail(&mut shell, sent.id.0, Failure::OutcomeUnknown));
    answer(&mut shell, read.id.0, Answer::TwoFactorStatus(off()));
    let notice = notice_of(&shell);
    assert_eq!(notice.level, NoticeLevel::Error);
    assert!(notice.text.contains("no recovery codes to get"), "{}", notice.text);
    assert_eq!(enabled(&shell, Action::NewRecoveryCodes), None);
}

#[test]
fn turning_off_reads_what_the_server_can_do_now() {
    // On with a key the server no longer has: codes from the app cannot be checked, a recovery
    // code still turns it off, and the server's new key can set it up again.
    let stuck = TwoFactorStatus { is_available: false, ..on(3) };
    let mut shell = at_two_factor(Way::Password, stuck);
    let sent = send_code(&mut shell, Action::TurnOffTwoFactor, "RCVR-CODE-0000-0001");
    let read = only(answer(&mut shell, sent.id.0, Answer::Done));
    assert_eq!(read.request, Request::TwoFactorStatus);
    answer(&mut shell, read.id.0, Answer::TwoFactorStatus(off()));
    assert_eq!(notice_of(&shell).level, NoticeLevel::Info);
    assert_eq!(field_names(&shell), ["password"], "the set-up is offered again");
}

#[test]
fn turned_off_and_set_up_again_elsewhere_meanwhile_says_so() {
    let mut shell = at_two_factor(Way::Password, on(3));
    let sent = send_code(&mut shell, Action::TurnOffTwoFactor, CODE);
    let read = only(answer(&mut shell, sent.id.0, Answer::Done));
    answer(&mut shell, read.id.0, Answer::TwoFactorStatus(on(10)));
    let notice = notice_of(&shell);
    assert_eq!(notice.level, NoticeLevel::Error);
    assert!(notice.text.contains("is on again"), "{}", notice.text);
}

#[test]
fn a_browser_sign_in_whose_account_has_a_password_is_asked_for_it() {
    let missing = refused(ErrorCode::ValidationFailed, "The current password is required.");
    let (mut shell, followed) = set_up_failed(Way::Browser, missing);
    assert_eq!(followed, vec![]);
    assert!(notice_of(&shell).text.contains("needs the password you sign in with"));
    assert_eq!(field_names(&shell), ["password"]);
    assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(false));
    set(&mut shell, "password", json!("hunter2-hunter2")).unwrap();
    let sent = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
    let expected =
        SetUpProof { user_name: None, current_password: Some("hunter2-hunter2".to_owned()) };
    assert_eq!(sent.request, Request::SetUpTwoFactor(expected));
}

#[test]
fn a_directory_sign_in_refused_is_told_of_the_other_password() {
    let wrong = refused(ErrorCode::Unauthenticated, "Wrong password.");
    let (shell, followed) = set_up_failed(Way::Directory, wrong);
    assert_eq!(followed, vec![]);
    let notice = notice_of(&shell);
    assert!(notice.text.contains("or your ERPCraft password if you have one"), "{}", notice.text);
    assert_eq!(field_names(&shell), ["password"]);
}

#[test]
fn the_snapshots_debug_output_leaves_out_what_the_screen_draws() {
    let mut shell = setting_up(Way::Directory);
    let shown = format!("{:?}", shell.snapshot());
    assert!(shown.contains("otpauth_uri"), "the field is named: {shown}");
    for secret in ["JBSW", "otpauth://", DIRECTORY_PASSWORD] {
        assert!(!shown.contains(secret), "{secret} in {shown}");
    }
    assert!(serde_json::to_string(&shell.snapshot()).unwrap().contains(&app_secret().otpauth_uri));
    let sent = send_code(&mut shell, Action::ConfirmTwoFactor, CODE);
    answer(&mut shell, sent.id.0, Answer::RecoveryCodes(recovery_codes()));
    let shown = format!("{:?}", shell.snapshot());
    assert!(!shown.contains("RCVR"), "{shown}");
    assert!(serde_json::to_string(&shell.snapshot()).unwrap().contains("RCVR-CODE-0000-0003"));
}
