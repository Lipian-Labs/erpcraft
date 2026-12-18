// SPDX-License-Identifier: AGPL-3.0-only
//! The two-factor screen (#23) when things go wrong, and what it never keeps: every refusal the
//! server gives the four changes, an outcome not known after each (the status read again, the
//! same code never sent again), a refusal this build cannot read, here and elsewhere, and the
//! secret, the codes and the password dropped on Back, Sign out and a session that ended and
//! never in `Debug` output.

use erpcraft_api::ErrorCode;
use erpcraft_ui_model::{
    Action, Answer, ChangeKind, Effect, Event, Failure, NoticeLevel, Request, Route, Shell,
    TwoFactorStatus,
};
use serde_json::{Value, json};

use crate::support::{
    DIRECTORY_PASSWORD, WAYS, Way, all_rights, answer, app_secret, at_home, at_two_factor, enabled,
    fail, field_names, invoke, notice_of, off, on, only, proof, recovery_codes, refused, send_code,
    set, setting_up, signed_in, value_of,
};

/// A code typed in these tests.
const CODE: &str = "654321";

/// The open screen's notice: an error that says `said`.
fn says_error(shell: &Shell, said: &str) {
    let notice = notice_of(shell);
    assert_eq!(notice.level, NoticeLevel::Error, "{}", notice.text);
    assert!(notice.text.contains(said), "{}", notice.text);
}

/// `effects` is the status read again, and nothing else (no code sent again).
fn reads_the_status(effects: Vec<Effect>) -> Effect {
    let read = only(effects);
    assert_eq!(read.request, Request::TwoFactorStatus);
    read
}

/// Signed in `way`, off, with the set-up sent: its request.
fn set_up_sent(way: Way) -> (Shell, Effect) {
    let mut shell = at_two_factor(way, off());
    if way != Way::Browser {
        set(&mut shell, "password", json!(proof(way).current_password)).unwrap();
    }
    let sent = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
    (shell, sent)
}

/// Whether anything secret shows in the shell's `Debug` output.
fn debug_holds_a_secret(shell: &Shell) -> bool {
    let debug = format!("{shell:?}");
    ["JBSW", "otpauth", "RCVR", CODE, "hunter2", DIRECTORY_PASSWORD]
        .iter()
        .any(|secret| debug.contains(secret))
}

/// Whether the secret or a recovery code shows in the open screen's snapshot.
fn snapshot_holds_a_secret(shell: &Shell) -> bool {
    let shown = serde_json::to_string(&shell.snapshot()).unwrap();
    ["JBSW", "otpauth", "RCVR"].iter().any(|secret| shown.contains(secret))
}

#[test]
fn a_set_up_refused_says_why_for_each_code() {
    for (code, said) in [
        (ErrorCode::Unauthenticated, "That password is wrong."),
        (ErrorCode::ValidationFailed, "needs the password you sign in with"),
        (ErrorCode::RateLimited, "Too many attempts; wait a minute."),
    ] {
        let (mut shell, sent) = set_up_sent(Way::Password);
        let refusal = refused(code, "Too many attempts; wait a minute.");
        assert_eq!(fail(&mut shell, sent.id.0, refusal), vec![]);
        assert_eq!(shell.snapshot().route, Route::TwoFactor, "the session is fine");
        says_error(&shell, said);
        assert_eq!(field_names(&shell), ["password"]);
    }
}

#[test]
fn a_set_up_refused_because_the_state_moved_reads_the_status_again() {
    let cases = [
        (ErrorCode::Conflict, on(10), "already on"),
        (ErrorCode::Unavailable, TwoFactorStatus { is_available: false, ..off() }, "cannot set up"),
    ];
    for (code, status, said) in cases {
        let (mut shell, sent) = set_up_sent(Way::Directory);
        let read = reads_the_status(fail(&mut shell, sent.id.0, refused(code, "Refused.")));
        // Until the status comes the screen is busy and says nothing of the refusal yet.
        let waiting = shell.snapshot();
        assert!(waiting.busy);
        assert!(waiting.notice.is_none_or(|notice| notice.level == NoticeLevel::Info));
        answer(&mut shell, read.id.0, Answer::TwoFactorStatus(status));
        says_error(&shell, said);
        let expected: &[&str] = if status.is_on { &["code"] } else { &[] };
        assert_eq!(field_names(&shell), expected);
    }
}

#[test]
fn a_wrong_first_code_stays_in_the_set_up_and_empties_the_field() {
    for way in WAYS {
        let mut shell = setting_up(way);
        let sent = send_code(&mut shell, Action::ConfirmTwoFactor, CODE);
        let wrong = refused(ErrorCode::SecondFactorInvalid, "Wrong code.");
        assert_eq!(fail(&mut shell, sent.id.0, wrong), vec![]);
        says_error(&shell, "That code is wrong or too old.");
        assert_eq!(field_names(&shell), ["secret", "otpauth_uri", "code"]);
        assert_eq!(value_of(&shell, "code"), Value::Null);
        assert_eq!(enabled(&shell, Action::ConfirmTwoFactor), Some(false));
    }
}

#[test]
fn a_set_up_too_old_or_already_on_reads_the_status_and_drops_the_secret() {
    for (status, fields) in [(off(), ["password"]), (on(10), ["code"])] {
        let mut shell = setting_up(Way::Password);
        let sent = send_code(&mut shell, Action::ConfirmTwoFactor, CODE);
        let conflict = refused(ErrorCode::Conflict, "Conflict.");
        let read = reads_the_status(fail(&mut shell, sent.id.0, conflict));
        answer(&mut shell, read.id.0, Answer::TwoFactorStatus(status));
        says_error(&shell, "more than 15 minutes ago");
        assert_eq!(field_names(&shell), fields);
        assert!(!snapshot_holds_a_secret(&shell));
    }
}

#[test]
fn the_other_refusals_of_a_code_say_why() {
    let changes = [Action::ConfirmTwoFactor, Action::NewRecoveryCodes, Action::TurnOffTwoFactor];
    for action in changes {
        let start = |shell_for: Action| match shell_for {
            Action::ConfirmTwoFactor => setting_up(Way::Password),
            _ => at_two_factor(Way::Password, on(5)),
        };
        // A rate limit keeps the code: trying again later is one press.
        let mut shell = start(action);
        let sent = send_code(&mut shell, action, CODE);
        fail(&mut shell, sent.id.0, refused(ErrorCode::RateLimited, "Slow down."));
        says_error(&shell, "Slow down.");
        assert_eq!(value_of(&shell, "code"), json!(CODE));
        assert_eq!(enabled(&shell, action), Some(true));
        // A server that cannot check a code from the app reads the status again.
        let mut shell = start(action);
        let sent = send_code(&mut shell, action, CODE);
        let unavailable = refused(ErrorCode::Unavailable, "Unavailable.");
        let read = reads_the_status(fail(&mut shell, sent.id.0, unavailable));
        let status = TwoFactorStatus { is_available: false, ..on(5) };
        answer(&mut shell, read.id.0, Answer::TwoFactorStatus(status));
        says_error(&shell, "cannot check codes from your authenticator app");
    }
}

#[test]
fn a_wrong_or_late_code_for_new_codes_or_turning_off() {
    for action in [Action::NewRecoveryCodes, Action::TurnOffTwoFactor] {
        let mut shell = at_two_factor(Way::Browser, on(5));
        let sent = send_code(&mut shell, action, CODE);
        fail(&mut shell, sent.id.0, refused(ErrorCode::SecondFactorInvalid, "Wrong."));
        says_error(&shell, "wrong, already used or too old");
        assert_eq!(value_of(&shell, "code"), Value::Null);
        // Turned off elsewhere meanwhile.
        let sent = send_code(&mut shell, action, CODE);
        let conflict = refused(ErrorCode::Conflict, "Conflict.");
        let read = reads_the_status(fail(&mut shell, sent.id.0, conflict));
        answer(&mut shell, read.id.0, Answer::TwoFactorStatus(off()));
        says_error(&shell, "no longer on");
        assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(true));
    }
}

#[test]
fn a_set_up_whose_answer_was_lost_shows_the_status_and_says_to_start_again() {
    for way in WAYS {
        let (mut shell, sent) = set_up_sent(way);
        let read = reads_the_status(fail(&mut shell, sent.id.0, Failure::OutcomeUnknown));
        answer(&mut shell, read.id.0, Answer::TwoFactorStatus(off()));
        says_error(&shell, "Start the set-up again");
        assert_eq!(enabled(&shell, Action::Retry), None);
        assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(way == Way::Browser));
    }
}

#[test]
fn a_confirm_whose_answer_was_lost_and_the_factor_is_on_asks_for_new_codes() {
    for way in WAYS {
        let mut shell = setting_up(way);
        let sent = send_code(&mut shell, Action::ConfirmTwoFactor, CODE);
        let read = reads_the_status(fail(&mut shell, sent.id.0, Failure::OutcomeUnknown));
        answer(&mut shell, read.id.0, Answer::TwoFactorStatus(on(10)));
        says_error(&shell, "your recovery codes were not shown");
        says_error(&shell, "fresh code");
        assert_eq!(field_names(&shell), ["code"]);
        assert_eq!(value_of(&shell, "code"), Value::Null);
        assert!(!snapshot_holds_a_secret(&shell));
    }
}

#[test]
fn a_confirm_whose_answer_was_lost_and_the_factor_still_off_keeps_the_set_up() {
    let mut shell = setting_up(Way::Directory);
    let sent = send_code(&mut shell, Action::ConfirmTwoFactor, CODE);
    let read = reads_the_status(fail(&mut shell, sent.id.0, Failure::OutcomeUnknown));
    answer(&mut shell, read.id.0, Answer::TwoFactorStatus(off()));
    says_error(&shell, "still off. Enter a fresh code");
    assert_eq!(field_names(&shell), ["secret", "otpauth_uri", "code"]);
    assert_eq!(value_of(&shell, "code"), Value::Null, "the same code is not sent again");
    assert_eq!(enabled(&shell, Action::ConfirmTwoFactor), Some(false));
    // A fresh code is sent as a new confirm, never as a retry.
    let again = send_code(&mut shell, Action::ConfirmTwoFactor, "111222");
    assert_eq!(again.retry_of, None);
}

#[test]
fn a_lost_confirm_whose_status_read_fails_says_what_follows_once_reloaded() {
    let mut shell = setting_up(Way::Password);
    let sent = send_code(&mut shell, Action::ConfirmTwoFactor, CODE);
    let read = reads_the_status(fail(&mut shell, sent.id.0, Failure::OutcomeUnknown));
    fail(&mut shell, read.id.0, Failure::Unreachable);
    assert!(!snapshot_holds_a_secret(&shell));
    let again = reads_the_status(invoke(&mut shell, Action::Reload).unwrap());
    answer(&mut shell, again.id.0, Answer::TwoFactorStatus(off()));
    says_error(&shell, "still off. Start the set-up again");
}

#[test]
fn new_codes_whose_answer_was_lost_say_the_old_ones_may_be_gone() {
    let mut shell = at_two_factor(Way::Password, on(4));
    let sent = send_code(&mut shell, Action::NewRecoveryCodes, CODE);
    let read = reads_the_status(fail(&mut shell, sent.id.0, Failure::OutcomeUnknown));
    answer(&mut shell, read.id.0, Answer::TwoFactorStatus(on(10)));
    says_error(&shell, "old ones may no longer work");
    says_error(&shell, "fresh code from your authenticator app");
    assert_eq!(value_of(&shell, "code"), Value::Null);
}

#[test]
fn turning_off_whose_answer_was_lost_shows_the_state_the_status_gives() {
    for (status, fields) in [(off(), ["password"]), (on(3), ["code"])] {
        let mut shell = at_two_factor(Way::Password, on(3));
        let sent = send_code(&mut shell, Action::TurnOffTwoFactor, CODE);
        let read = reads_the_status(fail(&mut shell, sent.id.0, Failure::OutcomeUnknown));
        answer(&mut shell, read.id.0, Answer::TwoFactorStatus(status));
        says_error(&shell, "shows whether two-factor sign-in is on or off");
        assert_eq!(field_names(&shell), fields);
    }
}

#[test]
fn a_refusal_this_build_cannot_read_shows_its_message_here_and_elsewhere() {
    let message = "A newer server says no.";
    let unknown = || Failure::RefusedUnknown(message.to_owned());
    let (mut shell, sent) = set_up_sent(Way::Password);
    fail(&mut shell, sent.id.0, unknown());
    says_error(&shell, message);
    let mut shell = at_two_factor(Way::Password, on(5));
    let sent = send_code(&mut shell, Action::TurnOffTwoFactor, CODE);
    fail(&mut shell, sent.id.0, unknown());
    says_error(&shell, message);
    assert_eq!(value_of(&shell, "code"), json!(CODE));
    // Home's record types.
    let mut shell = at_home(all_rights());
    let reload = only(invoke(&mut shell, Action::Reload).unwrap());
    fail(&mut shell, reload.id.0, unknown());
    says_error(&shell, message);
}

#[test]
fn back_drops_the_secret_and_the_codes() {
    for way in WAYS {
        let mut shell = setting_up(way);
        invoke(&mut shell, Action::Back).unwrap();
        assert_eq!(shell.snapshot().route, Route::Home);
        assert!(!debug_holds_a_secret(&shell));
        let read = only(invoke(&mut shell, Action::TwoFactor).unwrap());
        answer(&mut shell, read.id.0, Answer::TwoFactorStatus(off()));
        assert!(!snapshot_holds_a_secret(&shell));
    }
    let mut shell = at_two_factor(Way::Password, on(1));
    let sent = send_code(&mut shell, Action::NewRecoveryCodes, CODE);
    answer(&mut shell, sent.id.0, Answer::RecoveryCodes(recovery_codes()));
    invoke(&mut shell, Action::Back).unwrap();
    assert!(!debug_holds_a_secret(&shell));
}

#[test]
fn sign_out_and_a_session_that_ended_drop_everything() {
    let mut shell = setting_up(Way::Password);
    let out = only(invoke(&mut shell, Action::SignOut).unwrap());
    assert_eq!(out.request, Request::SignOut);
    assert_eq!(shell.snapshot().route, Route::SignIn);
    assert!(!debug_holds_a_secret(&shell));
    let mut shell = at_two_factor(Way::Directory, on(5));
    let sent = send_code(&mut shell, Action::NewRecoveryCodes, CODE);
    answer(&mut shell, sent.id.0, Answer::RecoveryCodes(recovery_codes()));
    let read = only(invoke(&mut shell, Action::Discard).unwrap());
    fail(&mut shell, read.id.0, Failure::SignedOut);
    assert_eq!(shell.snapshot().route, Route::SignIn);
    assert!(!debug_holds_a_secret(&shell));
    // Signed in again another way, a set-up sends that way's proof, not the old one's.
    let mut shell = signed_in(Way::Browser);
    let read = only(invoke(&mut shell, Action::TwoFactor).unwrap());
    answer(&mut shell, read.id.0, Answer::TwoFactorStatus(off()));
    let set_up = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
    assert_eq!(set_up.request, Request::SetUpTwoFactor(proof(Way::Browser)));
}

#[test]
fn debug_output_never_holds_the_secret_a_code_or_the_password() {
    for way in WAYS {
        let mut shell = at_two_factor(way, off());
        if way != Way::Browser {
            set(&mut shell, "password", json!(proof(way).current_password)).unwrap();
        }
        assert!(!debug_holds_a_secret(&shell));
        let set_up = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
        assert!(!format!("{set_up:?}").contains("hunter2"));
        answer(&mut shell, set_up.id.0, Answer::TwoFactorSecret(app_secret()));
        set(&mut shell, "code", json!(CODE)).unwrap();
        assert!(snapshot_holds_a_secret(&shell), "the secret is drawn while it is shown");
        assert!(!debug_holds_a_secret(&shell));
        let sent = only(invoke(&mut shell, Action::ConfirmTwoFactor).unwrap());
        assert!(!format!("{sent:?}").contains(CODE));
        answer(&mut shell, sent.id.0, Answer::RecoveryCodes(recovery_codes()));
        assert!(snapshot_holds_a_secret(&shell), "the codes are drawn while they are shown");
        assert!(!debug_holds_a_secret(&shell));
    }
}

#[test]
fn the_screen_ignores_changes_from_the_feed() {
    let mut shell = setting_up(Way::Password);
    let before = shell.snapshot();
    let change = Event::Changed {
        record_type: "company".to_owned(),
        id: Some(1),
        name: "ACME".to_owned(),
        change: ChangeKind::Updated,
    };
    assert_eq!(shell.handle(change), vec![]);
    assert_eq!(shell.handle(Event::Reset), vec![]);
    assert_eq!(shell.snapshot(), before);
}
