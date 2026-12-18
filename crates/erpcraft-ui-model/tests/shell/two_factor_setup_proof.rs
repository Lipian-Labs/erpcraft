// SPDX-License-Identifier: AGPL-3.0-only
//! What the two-factor screen asks for and which set-up it confirms, from what the server says
//! (#119): the password field, its label, its limit and the off text follow the proof the status
//! names, whatever way the person signed in; a server that names none leaves the screen to guess
//! as before; the confirm sends the set-up's id; and a confirm refused because another set-up
//! replaced the one shown reads the status and says whether the factor is on or still off.

use erpcraft_api::{ApiError, ErrorCode, ErrorDetail, SETUP_ID_FIELD};
use erpcraft_ui_model::{
    Action, Answer, Failure, FieldState, NoticeLevel, OneTimeCode, Request, SetUpProof, Shell,
    TwoFactorConfirm, TwoFactorSecret, TwoFactorSetupProof, TwoFactorStatus,
};
use serde_json::json;

use crate::support::{
    Way, act, answer, app_secret, at_two_factor, data, enabled, fail, field, field_names, invoke,
    notice_of, off, on, only, proof, refused, send_code, set,
};

/// The set-up's id the server gives.
const SETUP_ID: &str = "5f0c8a2e-3b1d-4c6e-9a7f-2d4b6c8e0a1f";

/// The password a set-up that asks for ERPCraft's own is typed with here.
const OWN_PASSWORD: &str = "hunter2-hunter2";

/// The longest ERPCraft password and the longest directory password the field takes.
const PASSWORD_MAX_LENGTH: u16 = 128;
const DIRECTORY_PASSWORD_MAX_LENGTH: u16 = 1_024;

/// Off, and the status names `proof` as what a set-up needs.
fn off_asking(proof: TwoFactorSetupProof) -> TwoFactorStatus {
    TwoFactorStatus { setup_proof: Some(proof), ..off() }
}

/// The password field the screen shows, labelled `label` and taking `max_length` characters.
fn password_field(label: &str, max_length: u16) -> FieldState {
    FieldState { required: true, secret: true, ..field("password", label, data(max_length)) }
}

/// The fields the open screen shows.
fn fields(shell: &Shell) -> Vec<FieldState> {
    shell.snapshot().sections.into_iter().flat_map(|section| section.fields).collect()
}

/// The secret a set-up answers with, with its id.
fn secret_with_id() -> TwoFactorSecret {
    TwoFactorSecret { setup_id: Some(SETUP_ID.to_owned()), ..app_secret() }
}

/// Signed in with a password, a set-up begun and answered with [`secret_with_id`].
fn setting_up_with_id() -> Shell {
    let mut shell = at_two_factor(Way::Password, off());
    set(&mut shell, "password", json!(proof(Way::Password).current_password)).unwrap();
    let set_up = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
    assert_eq!(answer(&mut shell, set_up.id.0, Answer::TwoFactorSecret(secret_with_id())), vec![]);
    shell
}

/// A confirm refused because another set-up replaced the one it named.
fn replaced() -> Failure {
    let detail = ErrorDetail {
        field: SETUP_ID_FIELD.to_owned(),
        issue: "is not the set-up waiting to be confirmed".to_owned(),
    };
    let error = ApiError::new(ErrorCode::Conflict, "This set-up was replaced by another one.");
    Failure::Refused(error.with_details(vec![detail]))
}

#[test]
fn the_password_field_and_its_label_follow_the_proof_the_status_names() {
    use TwoFactorSetupProof::{Directory, Nothing, Password};
    let own = Some(("Password", PASSWORD_MAX_LENGTH));
    let directory = Some(("Directory password", DIRECTORY_PASSWORD_MAX_LENGTH));
    let cases = [
        (Way::Directory, Password, own, "Enter your password and choose Set up."),
        (Way::Browser, Password, own, "Enter your password and choose Set up."),
        (Way::Password, Password, own, "Enter your password and choose Set up."),
        (Way::Directory, Directory, directory, "Enter your directory password"),
        (Way::Password, Nothing, None, "Choose Set up."),
        (Way::Directory, Nothing, None, "Choose Set up."),
    ];
    for (way, named, password, says) in cases {
        let shell = at_two_factor(way, off_asking(named));
        let wanted: Vec<FieldState> =
            password.into_iter().map(|(label, max)| password_field(label, max)).collect();
        assert_eq!(fields(&shell), wanted, "{way:?} {named:?}");
        let notice = notice_of(&shell);
        assert_eq!(notice.level, NoticeLevel::Info);
        assert!(notice.text.contains(says), "{way:?} {named:?}: {}", notice.text);
        // Nothing to type: the set-up is ready at once.
        assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(password.is_none()));
    }
}

#[test]
fn the_set_up_sends_what_the_status_asks_for() {
    use TwoFactorSetupProof::{Nothing, Password};
    let own = SetUpProof { user_name: None, current_password: Some(OWN_PASSWORD.to_owned()) };
    let none = SetUpProof { user_name: None, current_password: None };
    let cases = [
        (Way::Directory, Password, own.clone()),
        (Way::Browser, Password, own),
        (Way::Password, Nothing, none),
    ];
    for (way, named, expected) in cases {
        let mut shell = at_two_factor(way, off_asking(named));
        if expected.current_password.is_some() {
            set(&mut shell, "password", json!(OWN_PASSWORD)).unwrap();
        }
        let sent = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
        assert_eq!(sent.request, Request::SetUpTwoFactor(expected), "{way:?} {named:?}");
    }
}

#[test]
fn an_own_password_keeps_its_own_limit_after_a_directory_sign_in() {
    let mut shell = at_two_factor(Way::Directory, off_asking(TwoFactorSetupProof::Password));
    let too_long = "x".repeat(usize::from(PASSWORD_MAX_LENGTH) + 1);
    set(&mut shell, "password", json!(too_long)).unwrap();
    assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(false));
    set(&mut shell, "password", json!("x".repeat(usize::from(PASSWORD_MAX_LENGTH)))).unwrap();
    assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(true));
}

#[test]
fn a_directory_password_without_a_directory_sign_in_cannot_be_sent() {
    let named = off_asking(TwoFactorSetupProof::Directory);
    let required = TwoFactorStatus { is_required: true, ..named };
    for (status, opening) in [
        (named, "Two-factor sign-in is off."),
        (required, "Your organisation requires two-factor sign-in"),
    ] {
        let shell = at_two_factor(Way::Password, status);
        assert!(field_names(&shell).is_empty(), "no field it could send");
        let notice = notice_of(&shell);
        assert!(notice.text.starts_with(opening), "{}", notice.text);
        assert!(notice.text.contains("sign in through your directory"), "{}", notice.text);
        assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(false));
    }
}

#[test]
fn a_refused_password_is_named_by_the_status() {
    let cases = [
        (TwoFactorSetupProof::Directory, "That directory password was refused."),
        (TwoFactorSetupProof::Password, "That password is wrong."),
    ];
    for (named, said) in cases {
        let mut shell = at_two_factor(Way::Directory, off_asking(named));
        set(&mut shell, "password", json!(OWN_PASSWORD)).unwrap();
        let sent = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
        fail(&mut shell, sent.id.0, refused(ErrorCode::Unauthenticated, "Wrong password."));
        assert!(notice_of(&shell).text.starts_with(said), "{}", notice_of(&shell).text);
    }
}

#[test]
fn a_missing_password_after_a_named_proof_reads_the_status_again() {
    let mut shell = at_two_factor(Way::Browser, off_asking(TwoFactorSetupProof::Nothing));
    let sent = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
    let missing = refused(ErrorCode::ValidationFailed, "The current password is required.");
    let read = only(fail(&mut shell, sent.id.0, missing));
    assert_eq!(read.request, Request::TwoFactorStatus);
    let now = off_asking(TwoFactorSetupProof::Password);
    answer(&mut shell, read.id.0, Answer::TwoFactorStatus(now));
    assert_eq!(fields(&shell), [password_field("Password", PASSWORD_MAX_LENGTH)]);
    let notice = notice_of(&shell);
    assert_eq!(notice.level, NoticeLevel::Error);
    assert!(notice.text.contains("needs the password you sign in with"), "{}", notice.text);
}

#[test]
fn a_missing_password_is_not_asked_for_when_the_status_now_names_one_the_screen_cannot_send() {
    let mut shell = at_two_factor(Way::Browser, off_asking(TwoFactorSetupProof::Nothing));
    let sent = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
    let missing = refused(ErrorCode::ValidationFailed, "The directory password is required.");
    let read = only(fail(&mut shell, sent.id.0, missing));
    let now = off_asking(TwoFactorSetupProof::Directory);
    answer(&mut shell, read.id.0, Answer::TwoFactorStatus(now));
    assert!(field_names(&shell).is_empty(), "no field it could send");
    let notice = notice_of(&shell);
    assert_eq!(notice.level, NoticeLevel::Info);
    assert!(notice.text.contains("sign in through your directory"), "{}", notice.text);
    assert!(!notice.text.contains("needs the password you sign in with"), "{}", notice.text);
    assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(false));
}

#[test]
fn without_a_named_proof_a_browser_sign_in_still_learns_from_the_refusal() {
    let mut shell = at_two_factor(Way::Browser, off());
    assert!(field_names(&shell).is_empty());
    let sent = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
    let missing = refused(ErrorCode::ValidationFailed, "The current password is required.");
    assert_eq!(fail(&mut shell, sent.id.0, missing), vec![], "nothing read again");
    assert_eq!(fields(&shell), [password_field("Password", PASSWORD_MAX_LENGTH)]);
}

#[test]
fn the_confirm_sends_the_set_up_id_it_was_given() {
    let mut shell = setting_up_with_id();
    let sent = send_code(&mut shell, Action::ConfirmTwoFactor, "123456");
    let code = OneTimeCode("123456".to_owned());
    let confirm = TwoFactorConfirm { code, setup_id: Some(SETUP_ID.to_owned()) };
    assert_eq!(sent.request, Request::ConfirmTwoFactor(confirm));
    assert!(!format!("{:?}", sent.request).contains(SETUP_ID), "{:?}", sent.request);
}

#[test]
fn a_replaced_set_up_reads_the_status_and_says_whether_the_factor_is_on() {
    let cases =
        [(off(), "still off", vec!["password"]), (on(10), "now on with that one", vec!["code"])];
    for (status, said, shown) in cases {
        let mut shell = setting_up_with_id();
        let sent = send_code(&mut shell, Action::ConfirmTwoFactor, "123456");
        let read = only(fail(&mut shell, sent.id.0, replaced()));
        assert_eq!(read.request, Request::TwoFactorStatus);
        answer(&mut shell, read.id.0, Answer::TwoFactorStatus(status));
        let notice = notice_of(&shell);
        assert_eq!(notice.level, NoticeLevel::Error);
        assert!(notice.text.contains("replaced by another one"), "{}", notice.text);
        assert!(notice.text.contains(said), "{}", notice.text);
        // The secret of the replaced set-up is gone.
        assert_eq!(field_names(&shell), shown, "{status:?}");
    }
}

#[test]
fn another_conflict_of_a_confirm_says_what_it_said_before() {
    let mut shell = setting_up_with_id();
    let sent = send_code(&mut shell, Action::ConfirmTwoFactor, "123456");
    let conflict = refused(ErrorCode::Conflict, "Two-factor sign-in is not being set up.");
    let read = only(fail(&mut shell, sent.id.0, conflict));
    answer(&mut shell, read.id.0, Answer::TwoFactorStatus(off()));
    let notice = notice_of(&shell);
    assert!(notice.text.contains("begun more than 15 minutes ago"), "{}", notice.text);
    assert!(!notice.text.contains("replaced"), "{}", notice.text);
    let actions = vec![
        act(Action::Back, "Back", true),
        act(Action::SetUpTwoFactor, "Set up", false),
        act(Action::SignOut, "Sign out", true),
    ];
    assert_eq!(shell.snapshot().actions, actions);
}
