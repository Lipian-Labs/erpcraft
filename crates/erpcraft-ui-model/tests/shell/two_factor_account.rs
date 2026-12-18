// SPDX-License-Identifier: AGPL-3.0-only
//! The two-factor screen (#23), its states and the way between them, for a person signed in with
//! a password, through a directory and through the browser: opened from home, the status read,
//! off (with the password the way asks for, or a server that cannot set it up), a set-up with its
//! secret, the recovery codes shown once, on with the codes left, and back to off. Refusals, lost
//! answers and what is never kept are in `two_factor_account_safety.rs`.

use erpcraft_api::{ErrorCode, FieldKind};
use erpcraft_ui_model::{
    Action, Answer, CommandError, Failure, FieldState, NoticeLevel, OneTimeCode, Request, Route,
    Snapshot, TwoFactorConfirm, TwoFactorStatus,
};
use serde_json::{Value, json};

use crate::support::{
    WAYS, Way, act, answer, app_secret, at_two_factor, data, enabled, fail, field, field_names,
    field_of, invoke, notice_of, off, on, only, proof, recovery_codes, refused, send_code, set,
    setting_up, signed_in, value_of,
};

/// The code typed in these tests, with stray spaces the screen does not send.
const TYPED_CODE: &str = " 123456 ";

/// The code as sent.
fn code() -> OneTimeCode {
    OneTimeCode("123456".to_owned())
}

/// The code field, empty.
fn code_field() -> FieldState {
    FieldState {
        required: true,
        ..field("code", "Code from your authenticator app, or a recovery code", data(64))
    }
}

/// A read-only text field showing `value`.
fn shown(name: &str, label: &str, value: &str) -> FieldState {
    let plain = field(name, label, FieldKind::Text);
    FieldState { value: json!(value), read_only: true, sensitive: true, ..plain }
}

/// Signed in `way`, the factor on with `left` codes and the code typed.
fn on_with_code(way: Way, left: u32) -> Snapshot {
    let mut shell = at_two_factor(way, on(left));
    set(&mut shell, "code", json!(TYPED_CODE)).unwrap();
    shell.snapshot()
}

#[test]
fn home_opens_the_screen_which_reads_the_status() {
    for way in WAYS {
        let mut shell = signed_in(way);
        assert_eq!(enabled(&shell, Action::TwoFactor), Some(true));
        let read = only(invoke(&mut shell, Action::TwoFactor).unwrap());
        assert_eq!(read.request, Request::TwoFactorStatus);
        let expected = Snapshot {
            route: Route::TwoFactor,
            title: "Two-factor sign-in".to_owned(),
            busy: true,
            notice: None,
            sections: vec![],
            table: None,
            actions: vec![act(Action::Back, "Back", true), act(Action::SignOut, "Sign out", true)],
        };
        assert_eq!(shell.snapshot(), expected);
        // Back while the status is out returns home, and its answer is dropped.
        assert_eq!(invoke(&mut shell, Action::Back), Ok(vec![]));
        assert_eq!(shell.snapshot().route, Route::Home);
        assert_eq!(answer(&mut shell, read.id.0, Answer::TwoFactorStatus(off())), vec![]);
        assert_eq!(shell.snapshot().route, Route::Home);
    }
}

#[test]
fn a_status_that_cannot_be_read_offers_reload() {
    let mut shell = signed_in(Way::Password);
    let read = only(invoke(&mut shell, Action::TwoFactor).unwrap());
    assert_eq!(fail(&mut shell, read.id.0, Failure::Unreachable), vec![]);
    let snapshot = shell.snapshot();
    assert!(!snapshot.busy);
    assert_eq!(snapshot.sections, vec![]);
    let notice = snapshot.notice.expect("a notice");
    assert_eq!(notice.level, NoticeLevel::Error);
    assert!(notice.text.starts_with("The server could not be reached"), "{}", notice.text);
    let actions = vec![
        act(Action::Back, "Back", true),
        act(Action::Reload, "Reload", true),
        act(Action::SignOut, "Sign out", true),
    ];
    assert_eq!(snapshot.actions, actions);
    let again = only(invoke(&mut shell, Action::Reload).unwrap());
    assert_eq!(again.request, Request::TwoFactorStatus);
    assert_eq!(shell.snapshot().notice, None);
    answer(&mut shell, again.id.0, Answer::TwoFactorStatus(on(10)));
    assert_eq!(field_names(&shell), ["code"]);
}

#[test]
fn off_asks_for_the_password_the_way_signed_in_takes() {
    let expected = [
        (Way::Password, Some(("Password", 128)), "Enter your password and choose Set up."),
        (Way::Directory, Some(("Directory password", 1_024)), "Enter your directory password"),
        (Way::Browser, None, "Choose Set up."),
    ];
    for (way, password, says) in expected {
        let shell = at_two_factor(way, off());
        let snapshot = shell.snapshot();
        assert_eq!(snapshot.route, Route::TwoFactor);
        let fields: Vec<FieldState> =
            snapshot.sections.iter().flat_map(|section| section.fields.clone()).collect();
        let wanted: Vec<FieldState> = password
            .map(|(label, max_length)| FieldState {
                required: true,
                secret: true,
                ..field("password", label, data(max_length))
            })
            .into_iter()
            .collect();
        assert_eq!(fields, wanted, "{way:?}");
        let notice = snapshot.notice.expect("a notice");
        assert_eq!(notice.level, NoticeLevel::Info);
        assert!(notice.text.starts_with("Two-factor sign-in is off."), "{}", notice.text);
        assert!(notice.text.contains(says), "{}", notice.text);
        // A browser sign-in has nothing to type: the set-up is ready at once.
        let ready = way == Way::Browser;
        let actions = vec![
            act(Action::Back, "Back", true),
            act(Action::SetUpTwoFactor, "Set up", ready),
            act(Action::SignOut, "Sign out", true),
        ];
        assert_eq!(snapshot.actions, actions, "{way:?}");
    }
}

#[test]
fn the_set_up_sends_what_the_way_signed_in_needs_and_the_password_is_gone() {
    for way in WAYS {
        let mut shell = at_two_factor(way, off());
        if way != Way::Browser {
            assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(false));
            let typed = proof(way).current_password;
            set(&mut shell, "password", json!(typed)).unwrap();
            assert_eq!(value_of(&shell, "password"), Value::Null, "never shown");
        }
        let sent = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
        assert_eq!(sent.request, Request::SetUpTwoFactor(proof(way)));
        assert!(shell.snapshot().busy);
        assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(false));
        assert_eq!(invoke(&mut shell, Action::SetUpTwoFactor), Err(CommandError::Busy));
        // Refused for a wrong password, the field must be typed again.
        fail(&mut shell, sent.id.0, refused(ErrorCode::Unauthenticated, "Invalid credentials."));
        let ready = way == Way::Browser;
        assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(ready), "{way:?}");
    }
}

#[test]
fn a_password_too_long_shows_why_and_is_not_sent() {
    for (way, max_length) in [(Way::Password, 128_usize), (Way::Directory, 1_024)] {
        let mut shell = at_two_factor(way, off());
        let too_long = "p".repeat(max_length.checked_add(1).unwrap());
        set(&mut shell, "password", json!(too_long)).unwrap();
        let error = field_of(&shell, "password").error;
        assert_eq!(error, Some(format!("Enter at most {max_length} characters.")));
        assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(false));
    }
    // A directory's limit is in bytes too.
    let mut shell = at_two_factor(Way::Directory, off());
    set(&mut shell, "password", json!("é".repeat(600))).unwrap();
    let error = field_of(&shell, "password").error.expect("an error");
    assert!(error.contains("too long for a directory sign-in"), "{error}");
    assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(false));
}

#[test]
fn off_on_a_server_that_cannot_set_it_up_offers_nothing_to_do() {
    for way in WAYS {
        let unavailable = TwoFactorStatus { is_available: false, ..off() };
        let mut shell = at_two_factor(way, unavailable);
        assert_eq!(field_names(&shell), Vec::<String>::new());
        let notice = notice_of(&shell);
        assert_eq!(notice.level, NoticeLevel::Info);
        assert!(notice.text.contains("an administrator must first give"), "{}", notice.text);
        let actions = vec![act(Action::Back, "Back", true), act(Action::SignOut, "Sign out", true)];
        assert_eq!(shell.snapshot().actions, actions);
        let refused = CommandError::NoSuchField("password".to_owned());
        assert_eq!(set(&mut shell, "password", json!("x")), Err(refused));
    }
}

#[test]
fn a_set_up_shows_the_secret_in_fours_its_address_and_asks_for_the_first_code() {
    for way in WAYS {
        let mut shell = setting_up(way);
        let snapshot = shell.snapshot();
        assert!(!snapshot.busy);
        // Only the address is drawn as a QR code too.
        let address =
            shown("otpauth_uri", "Address for your authenticator app", &app_secret().otpauth_uri);
        let fields = vec![
            shown("secret", "Key for your authenticator app", "JBSW Y3DP EHPK 3PXP"),
            FieldState { scannable: true, ..address },
            code_field(),
        ];
        assert_eq!(snapshot.sections.len(), 1);
        assert_eq!(snapshot.sections[0].fields, fields);
        let notice = snapshot.notice.expect("a notice");
        assert_eq!(notice.level, NoticeLevel::Info);
        let says = "Scan the QR code with your authenticator app";
        assert!(notice.text.contains(says), "{}", notice.text);
        let actions = vec![
            act(Action::Back, "Back", true),
            act(Action::ConfirmTwoFactor, "Turn on", false),
            act(Action::Cancel, "Cancel", true),
            act(Action::SignOut, "Sign out", true),
        ];
        assert_eq!(snapshot.actions, actions);
        for read_only in ["secret", "otpauth_uri"] {
            let refused = CommandError::ReadOnly(read_only.to_owned());
            assert_eq!(set(&mut shell, read_only, json!("x")), Err(refused));
        }
    }
}

#[test]
fn a_code_not_filled_or_too_long_is_not_sent() {
    let mut shell = setting_up(Way::Password);
    for (typed, error) in [
        (json!("   "), None),
        (json!(123_456), Some("Enter text.")),
        (json!("1".repeat(65)), Some("Enter at most 64 characters.")),
    ] {
        set(&mut shell, "code", typed).unwrap();
        assert_eq!(field_of(&shell, "code").error.as_deref(), error);
        assert_eq!(enabled(&shell, Action::ConfirmTwoFactor), Some(false));
        let refused = CommandError::NotAvailable(Action::ConfirmTwoFactor);
        assert_eq!(invoke(&mut shell, Action::ConfirmTwoFactor), Err(refused));
    }
    set(&mut shell, "code", json!("1".repeat(64))).unwrap();
    assert_eq!(enabled(&shell, Action::ConfirmTwoFactor), Some(true));
}

#[test]
fn the_first_code_turns_it_on_and_shows_the_recovery_codes_once() {
    for way in WAYS {
        let mut shell = setting_up(way);
        let sent = send_code(&mut shell, Action::ConfirmTwoFactor, TYPED_CODE);
        // A server that gave no set-up id is sent none, as before.
        let confirm = TwoFactorConfirm { code: code(), setup_id: None };
        assert_eq!(sent.request, Request::ConfirmTwoFactor(confirm));
        assert_eq!(enabled(&shell, Action::Cancel), Some(false), "not while the code is out");
        answer(&mut shell, sent.id.0, Answer::RecoveryCodes(recovery_codes()));
        let snapshot = shell.snapshot();
        let codes = recovery_codes().0.join("\n");
        let fields = vec![shown("recovery_codes", "Recovery codes", &codes)];
        assert_eq!(snapshot.sections[0].fields, fields);
        let notice = snapshot.notice.expect("a notice");
        for said in ["shown this once", "each works once", "somewhere safe"] {
            assert!(notice.text.contains(said), "{}", notice.text);
        }
        let actions = vec![
            act(Action::Back, "Back", true),
            act(Action::Discard, "I have saved them", true),
            act(Action::SignOut, "Sign out", true),
        ];
        assert_eq!(snapshot.actions, actions);
        // Leaving them drops them at once and reads the status again.
        let read = only(invoke(&mut shell, Action::Discard).unwrap());
        assert_eq!(read.request, Request::TwoFactorStatus);
        assert!(!serde_json::to_string(&shell.snapshot()).unwrap().contains("RCVR"));
        answer(&mut shell, read.id.0, Answer::TwoFactorStatus(on(10)));
        assert_eq!(field_names(&shell), ["code"]);
    }
}

#[test]
fn cancel_drops_the_secret_and_goes_back_to_off() {
    for way in WAYS {
        let mut shell = setting_up(way);
        set(&mut shell, "code", json!("123")).unwrap();
        assert_eq!(invoke(&mut shell, Action::Cancel), Ok(vec![]));
        let shown = serde_json::to_string(&shell.snapshot()).unwrap();
        assert!(!shown.contains("JBSW") && !shown.contains("otpauth"), "{shown}");
        assert!(notice_of(&shell).text.starts_with("Two-factor sign-in is off."));
        let ready = way == Way::Browser;
        assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(ready));
        // A new set-up starts afresh, with an empty code.
        if way == Way::Browser {
            let again = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
            answer(&mut shell, again.id.0, Answer::TwoFactorSecret(app_secret()));
            assert_eq!(value_of(&shell, "code"), Value::Null);
        }
    }
}

#[test]
fn on_tells_the_codes_left_and_offers_new_codes_and_turning_off() {
    for way in WAYS {
        let mut shell = at_two_factor(way, on(10));
        assert_eq!(shell.snapshot().sections[0].fields, vec![code_field()]);
        let notice = notice_of(&shell);
        assert_eq!(notice.level, NoticeLevel::Info);
        let opening = "Two-factor sign-in is on. You have 10 recovery codes left.";
        assert!(notice.text.starts_with(opening), "{}", notice.text);
        let disabled = vec![
            act(Action::Back, "Back", true),
            act(Action::NewRecoveryCodes, "New recovery codes", false),
            act(Action::TurnOffTwoFactor, "Turn off", false),
            act(Action::SignOut, "Sign out", true),
        ];
        assert_eq!(shell.snapshot().actions, disabled);
        set(&mut shell, "code", json!(TYPED_CODE)).unwrap();
        assert_eq!(enabled(&shell, Action::NewRecoveryCodes), Some(true));
        assert_eq!(enabled(&shell, Action::TurnOffTwoFactor), Some(true));
    }
}

#[test]
fn few_recovery_codes_left_and_none_are_warned_of() {
    for (left, level, said) in [
        (4, NoticeLevel::Info, "You have 4 recovery codes left. To get"),
        (3, NoticeLevel::Error, "You have 3 recovery codes left. That is few"),
        (1, NoticeLevel::Error, "You have 1 recovery code left. That is few"),
        (0, NoticeLevel::Error, "You have no recovery codes left: get new ones now"),
    ] {
        let notice = on_with_code(Way::Password, left).notice.expect("a notice");
        assert_eq!(notice.level, level, "{left}");
        assert!(notice.text.contains(said), "{}", notice.text);
    }
}

#[test]
fn on_a_server_that_cannot_check_app_codes_asks_for_a_recovery_code() {
    let status = TwoFactorStatus { is_available: false, ..on(8) };
    let shell = at_two_factor(Way::Directory, status);
    let text = notice_of(&shell).text;
    assert!(text.contains("cannot check codes from your authenticator app"), "{text}");
    assert!(text.contains("use a recovery code"), "{text}");
    assert_eq!(field_names(&shell), ["code"]);
}

#[test]
fn new_recovery_codes_are_shown_once_too() {
    for way in WAYS {
        let mut shell = at_two_factor(way, on(2));
        let sent = send_code(&mut shell, Action::NewRecoveryCodes, "ABCD-EFGH-IJKL-MNOP");
        let recovery = OneTimeCode("ABCD-EFGH-IJKL-MNOP".to_owned());
        assert_eq!(sent.request, Request::NewRecoveryCodes(recovery));
        answer(&mut shell, sent.id.0, Answer::RecoveryCodes(recovery_codes()));
        assert_eq!(field_names(&shell), ["recovery_codes"]);
        assert_eq!(enabled(&shell, Action::Discard), Some(true));
    }
}

#[test]
fn turning_it_off_goes_to_off_with_a_notice() {
    for way in WAYS {
        let mut shell = at_two_factor(way, on(9));
        let sent = send_code(&mut shell, Action::TurnOffTwoFactor, TYPED_CODE);
        assert_eq!(sent.request, Request::TurnOffTwoFactor(code()));
        let read = only(answer(&mut shell, sent.id.0, Answer::Done));
        assert_eq!(read.request, Request::TwoFactorStatus);
        assert_eq!(answer(&mut shell, read.id.0, Answer::TwoFactorStatus(off())), vec![]);
        let notice = notice_of(&shell);
        assert_eq!(notice.level, NoticeLevel::Info);
        assert!(notice.text.contains("now off"), "{}", notice.text);
        let has_password = way != Way::Browser;
        assert_eq!(field_names(&shell).contains(&"password".to_owned()), has_password);
        assert!(!field_names(&shell).contains(&"code".to_owned()));
        assert_eq!(enabled(&shell, Action::SetUpTwoFactor), Some(!has_password));
    }
}

#[test]
fn back_returns_home_but_waits_for_a_change_that_is_out() {
    let mut shell = at_two_factor(Way::Password, on(10));
    let sent = send_code(&mut shell, Action::TurnOffTwoFactor, TYPED_CODE);
    assert_eq!(enabled(&shell, Action::Back), Some(false));
    assert_eq!(invoke(&mut shell, Action::Back), Err(CommandError::NotAvailable(Action::Back)));
    answer(&mut shell, sent.id.0, Answer::Done);
    assert_eq!(invoke(&mut shell, Action::Back), Ok(vec![]));
    assert_eq!(shell.snapshot().route, Route::Home);
    assert_eq!(shell.snapshot().notice, None);
}

#[test]
fn the_screen_takes_only_its_own_fields_and_no_rows() {
    let mut shell = at_two_factor(Way::Password, on(10));
    let refused = CommandError::NoSuchField("password".to_owned());
    assert_eq!(set(&mut shell, "password", json!("x")), Err(refused));
    let refused = CommandError::NoSuchRow("company".to_owned());
    assert_eq!(crate::support::open(&mut shell, "company"), Err(refused));
    let refused = CommandError::NotAvailable(Action::Save);
    assert_eq!(invoke(&mut shell, Action::Save), Err(refused));
}
