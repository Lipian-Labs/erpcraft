// SPDX-License-Identifier: AGPL-3.0-only
//! The person's organisation requires two-factor sign-in and theirs is off: a request refused
//! with `SECOND_FACTOR_SETUP_REQUIRED` opens the two-factor screen by itself, which says why,
//! holds Back until the factor is on, offers no Turn off while it is required, and sends the
//! person back to a screen that loads again.

use erpcraft_api::ErrorCode;
use erpcraft_ui_model::{
    Action, Answer, CommandError, Failure, NoticeLevel, RecordTarget, Request, Route, Shell,
    TwoFactorStatus,
};
use serde_json::json;

use crate::support::{
    WAYS, Way, act, all_rights, answer, app_secret, at_acme_form, at_company_list, at_home,
    at_two_factor, company_summary, enabled, fail, filled_sign_in, invoke, notice_of, off, on,
    only, open, recovery_codes, refused, send_code, set, settings_summary, setting_up, signed_in,
    value_of,
};

/// What the server says with the refusal.
const REFUSAL: &str = "Your organisation requires two-factor sign-in. Turn it on to continue.";

/// The refusal for a factor the organisation requires and the person has not set up.
fn setup_required() -> Failure {
    refused(ErrorCode::SecondFactorSetupRequired, REFUSAL)
}

/// Off, required by the organisation, and the server can set it up.
fn required_off() -> TwoFactorStatus {
    TwoFactorStatus { is_required: true, ..off() }
}

/// On with `left` recovery codes, and required by the organisation.
fn required_on(left: u32) -> TwoFactorStatus {
    TwoFactorStatus { is_required: true, ..on(left) }
}

/// The open screen's request `id` refused for a factor not set up: the two-factor screen is open
/// and reads the status, and Back is not offered yet. Gives the status read's number.
fn refused_to_set_up(shell: &mut Shell, id: u64) -> u64 {
    let read = only(fail(shell, id, setup_required()));
    assert_eq!(read.request, Request::TwoFactorStatus);
    let snapshot = shell.snapshot();
    assert_eq!(snapshot.route, Route::TwoFactor);
    assert!(snapshot.busy);
    assert_eq!(snapshot.notice, None);
    assert_eq!(snapshot.actions, vec![act(Action::SignOut, "Sign out", true)]);
    read.id.0
}

/// Signed in `way`, home's Reload refused for a factor not set up, and the status answered as
/// `status`.
fn sent_from_home(way: Way, status: TwoFactorStatus) -> Shell {
    let mut shell = signed_in(way);
    let types = only(invoke(&mut shell, Action::Reload).unwrap());
    let read = refused_to_set_up(&mut shell, types.id.0);
    assert_eq!(answer(&mut shell, read, Answer::TwoFactorStatus(status)), vec![]);
    shell
}

#[test]
fn homes_first_read_refused_lands_on_the_two_factor_screen() {
    let mut shell = filled_sign_in();
    let sign_in = only(invoke(&mut shell, Action::SignIn).unwrap());
    let types = only(answer(&mut shell, sign_in.id.0, Answer::SignedIn));
    assert_eq!(types.request, Request::RecordTypes);
    let read = refused_to_set_up(&mut shell, types.id.0);
    answer(&mut shell, read, Answer::TwoFactorStatus(required_off()));
    let notice = notice_of(&shell);
    assert_eq!(notice.level, NoticeLevel::Info);
    for said in [
        "Your organisation requires two-factor sign-in",
        "nothing else can be done until it is on",
        "Enter your password and choose Set up.",
    ] {
        assert!(notice.text.contains(said), "{}", notice.text);
    }
    let actions = vec![
        act(Action::SetUpTwoFactor, "Set up", false),
        act(Action::SignOut, "Sign out", true),
    ];
    assert_eq!(shell.snapshot().actions, actions);
}

#[test]
fn the_off_text_says_it_is_required_for_every_way() {
    let expected = [
        (Way::Password, "Enter your password and choose Set up."),
        (Way::Directory, "Enter your directory password and choose Set up."),
        (Way::Browser, "Choose Set up."),
    ];
    for (way, step) in expected {
        let shell = sent_from_home(way, required_off());
        let text = notice_of(&shell).text;
        assert!(text.starts_with("Your organisation requires two-factor sign-in"), "{text}");
        assert!(text.ends_with(step), "{way:?}: {text}");
        assert_eq!(enabled(&shell, Action::Back), None, "{way:?}");
        assert_eq!(enabled(&shell, Action::SignOut), Some(true));
    }
}

#[test]
fn required_and_unavailable_says_to_ask_the_administrator() {
    for way in WAYS {
        let status = TwoFactorStatus { is_available: false, ..required_off() };
        let shell = sent_from_home(way, status);
        let text = notice_of(&shell).text;
        assert!(text.contains("nothing else can be done until it is on"), "{text}");
        assert!(text.contains("cannot set it up"), "{text}");
        assert!(text.contains("Ask your administrator"), "{text}");
        assert_eq!(shell.snapshot().actions, vec![act(Action::SignOut, "Sign out", true)]);
    }
}

#[test]
fn a_lists_refused_read_lands_there_and_the_list_loads_again_after() {
    // The first page refused.
    let mut shell = at_company_list(all_rights());
    let first = only(invoke(&mut shell, Action::Reload).unwrap());
    let read = refused_to_set_up(&mut shell, first.id.0);
    answer(&mut shell, read, Answer::TwoFactorStatus(required_on(10)));
    let again = only(invoke(&mut shell, Action::Back).unwrap());
    assert_eq!(again.request, Request::List { path: "companies".to_owned(), cursor: None });
    let snapshot = shell.snapshot();
    assert_eq!(snapshot.route, Route::List { record_type: "company".to_owned() });
    assert_eq!(snapshot.notice, None);

    // The description refused, as the list opens.
    let mut shell = at_home(all_rights());
    let describe = only(open(&mut shell, "company").unwrap());
    let read = refused_to_set_up(&mut shell, describe.id.0);
    answer(&mut shell, read, Answer::TwoFactorStatus(required_on(10)));
    let again = only(invoke(&mut shell, Action::Back).unwrap());
    assert_eq!(again.request, Request::Describe { record_type: "company".to_owned() });
}

#[test]
fn a_forms_refused_read_lands_there_and_the_form_reads_again_after() {
    let mut shell = at_acme_form(all_rights());
    let read = only(invoke(&mut shell, Action::Reload).unwrap());
    let status = refused_to_set_up(&mut shell, read.id.0);
    answer(&mut shell, status, Answer::TwoFactorStatus(required_on(10)));
    let again = only(invoke(&mut shell, Action::Back).unwrap());
    let by_id = Request::Read { path: "companies".to_owned(), record: RecordTarget::Id(1) };
    assert_eq!(again.request, by_id);
    assert!(matches!(shell.snapshot().route, Route::Form { .. }));
}

#[test]
fn a_refused_save_keeps_the_drafts_for_after() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    let save = only(invoke(&mut shell, Action::Save).unwrap());
    let status = refused_to_set_up(&mut shell, save.id.0);
    answer(&mut shell, status, Answer::TwoFactorStatus(required_on(10)));
    // Nothing is read over the drafts: Save sends them again.
    assert_eq!(invoke(&mut shell, Action::Back), Ok(vec![]));
    assert_eq!(value_of(&shell, "employees"), json!(40));
    assert_eq!(shell.snapshot().notice, None);
    assert_eq!(enabled(&shell, Action::Save), Some(true));
}

#[test]
fn a_retry_refused_so_leaves_the_lost_save_not_known() {
    let mut shell = at_acme_form(all_rights());
    set(&mut shell, "employees", json!(40)).unwrap();
    let save = only(invoke(&mut shell, Action::Save).unwrap());
    assert_eq!(fail(&mut shell, save.id.0, Failure::OutcomeUnknown), vec![]);
    let retry = invoke(&mut shell, Action::Retry).unwrap();
    assert_eq!(retry.len(), 1);
    let status = refused_to_set_up(&mut shell, retry[0].id.0);
    answer(&mut shell, status, Answer::TwoFactorStatus(required_on(10)));
    assert_eq!(invoke(&mut shell, Action::Back), Ok(vec![]));
    // The gate refused before the stored answer was looked at: the first attempt may still
    // have landed, so Retry is still offered.
    assert_eq!(enabled(&shell, Action::Retry), Some(true));
}

#[test]
fn the_sign_in_form_and_the_two_factor_screen_do_not_make_way() {
    let mut shell = filled_sign_in();
    let sign_in = only(invoke(&mut shell, Action::SignIn).unwrap());
    assert_eq!(fail(&mut shell, sign_in.id.0, setup_required()), vec![]);
    assert_eq!(shell.snapshot().route, Route::SignIn);

    // The status read refused so shows the refusal and offers Reload.
    let mut shell = signed_in(Way::Password);
    let read = only(invoke(&mut shell, Action::TwoFactor).unwrap());
    assert_eq!(fail(&mut shell, read.id.0, setup_required()), vec![]);
    assert_eq!(shell.snapshot().route, Route::TwoFactor);
    assert_eq!(notice_of(&shell).text, REFUSAL);
    assert_eq!(enabled(&shell, Action::Reload), Some(true));

    // So does a set-up refused so.
    let mut shell = at_two_factor(Way::Browser, off());
    let set_up = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
    assert_eq!(fail(&mut shell, set_up.id.0, setup_required()), vec![]);
    assert_eq!(notice_of(&shell).text, REFUSAL);
}

#[test]
fn back_is_not_offered_while_required_and_off() {
    // Opened from home, before the refusal: the status says it is required.
    let mut shell = at_two_factor(Way::Password, required_off());
    assert_eq!(enabled(&shell, Action::Back), None);
    assert_eq!(invoke(&mut shell, Action::Back), Err(CommandError::NotAvailable(Action::Back)));
    // Nor while setting it up, nor after giving the set-up up.
    let mut shell = sent_from_home(Way::Browser, required_off());
    let set_up = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
    answer(&mut shell, set_up.id.0, Answer::TwoFactorSecret(app_secret()));
    assert_eq!(enabled(&shell, Action::Back), None);
    assert_eq!(enabled(&shell, Action::Cancel), Some(true));
    invoke(&mut shell, Action::Cancel).unwrap();
    assert_eq!(enabled(&shell, Action::Back), None);
}

#[test]
fn a_rule_gone_meanwhile_offers_back_again() {
    let shell = sent_from_home(Way::Password, off());
    assert_eq!(enabled(&shell, Action::Back), Some(true));
}

#[test]
fn once_on_and_the_codes_left_back_reaches_a_home_that_reads_again() {
    let mut shell = sent_from_home(Way::Password, required_off());
    set(&mut shell, "password", json!("hunter2-hunter2")).unwrap();
    let set_up = only(invoke(&mut shell, Action::SetUpTwoFactor).unwrap());
    answer(&mut shell, set_up.id.0, Answer::TwoFactorSecret(app_secret()));
    let confirm = send_code(&mut shell, Action::ConfirmTwoFactor, "123456");
    answer(&mut shell, confirm.id.0, Answer::RecoveryCodes(recovery_codes()));
    assert_eq!(enabled(&shell, Action::Back), Some(true), "the factor is on");
    let read = only(invoke(&mut shell, Action::Discard).unwrap());
    answer(&mut shell, read.id.0, Answer::TwoFactorStatus(required_on(10)));
    let types = only(invoke(&mut shell, Action::Back).unwrap());
    assert_eq!(types.request, Request::RecordTypes);
    let home = shell.snapshot();
    assert_eq!(home.route, Route::Home);
    assert!(home.busy);
    assert_eq!(home.notice, None);
    let summaries = vec![company_summary(all_rights()), settings_summary()];
    assert_eq!(answer(&mut shell, types.id.0, Answer::RecordTypes(summaries)), vec![]);
    assert_eq!(shell.snapshot().table.map(|table| table.rows.len()), Some(2));
}

#[test]
fn required_and_on_offers_new_codes_and_no_turn_off() {
    for way in WAYS {
        let mut shell = at_two_factor(way, required_on(10));
        let actions = vec![
            act(Action::Back, "Back", true),
            act(Action::NewRecoveryCodes, "New recovery codes", false),
            act(Action::SignOut, "Sign out", true),
        ];
        assert_eq!(shell.snapshot().actions, actions, "{way:?}");
        let text = notice_of(&shell).text;
        assert!(text.contains("your organisation requires it"), "{text}");
        assert!(text.contains("New recovery codes"), "{text}");
        set(&mut shell, "code", json!("123456")).unwrap();
        assert_eq!(enabled(&shell, Action::NewRecoveryCodes), Some(true));
        let refusal = CommandError::NotAvailable(Action::TurnOffTwoFactor);
        assert_eq!(invoke(&mut shell, Action::TurnOffTwoFactor), Err(refusal));
    }
}

#[test]
fn a_turn_off_refused_as_a_conflict_says_what_the_status_shows() {
    let cases = [
        (required_on(10), "your organisation now requires it", false),
        (on(10), "could not be turned off and is still on", true),
        (off(), "no longer on", false),
    ];
    for (status, said, offers_turn_off) in cases {
        let mut shell = at_two_factor(Way::Password, on(10));
        let sent = send_code(&mut shell, Action::TurnOffTwoFactor, "123456");
        let conflict = refused(ErrorCode::Conflict, "Your organisation requires it.");
        let read = only(fail(&mut shell, sent.id.0, conflict));
        assert_eq!(read.request, Request::TwoFactorStatus);
        answer(&mut shell, read.id.0, Answer::TwoFactorStatus(status));
        let notice = notice_of(&shell);
        assert_eq!(notice.level, NoticeLevel::Error);
        assert!(notice.text.contains(said), "{}", notice.text);
        let listed = enabled(&shell, Action::TurnOffTwoFactor).is_some();
        assert_eq!(listed, offers_turn_off, "{status:?}");
    }
}

#[test]
fn a_late_refusal_of_this_session_lands_there_when_nothing_is_out() {
    let mut shell = at_home(all_rights());
    let describe = only(open(&mut shell, "company").unwrap());
    assert_eq!(invoke(&mut shell, Action::Back), Ok(vec![]));
    let read = refused_to_set_up(&mut shell, describe.id.0);
    answer(&mut shell, read, Answer::TwoFactorStatus(required_on(10)));
    let types = only(invoke(&mut shell, Action::Back).unwrap());
    assert_eq!(types.request, Request::RecordTypes);
    assert_eq!(shell.snapshot().route, Route::Home);
}

#[test]
fn a_late_refusal_waits_while_the_open_screen_waits_for_its_own() {
    let mut shell = at_home(all_rights());
    let describe = only(open(&mut shell, "company").unwrap());
    assert_eq!(invoke(&mut shell, Action::Back), Ok(vec![]));
    let types = only(invoke(&mut shell, Action::Reload).unwrap());
    assert_eq!(fail(&mut shell, describe.id.0, setup_required()), vec![]);
    assert_eq!(shell.snapshot().route, Route::Home);
    // Its own refusal takes the person there.
    refused_to_set_up(&mut shell, types.id.0);
}

#[test]
fn a_refusal_for_a_request_never_made_or_of_a_session_over_changes_nothing() {
    let mut shell = at_home(all_rights());
    let before = shell.snapshot();
    assert_eq!(fail(&mut shell, 99, setup_required()), vec![]);
    assert_eq!(shell.snapshot(), before);

    // Request 2 was the first session's; a second sign-in began another.
    let sign_out = only(invoke(&mut shell, Action::SignOut).unwrap());
    answer(&mut shell, sign_out.id.0, Answer::SessionEnded { revoked: true });
    set(&mut shell, "tenant", json!("acme")).unwrap();
    set(&mut shell, "email", json!("ana@example.com")).unwrap();
    set(&mut shell, "password", json!("hunter2-hunter2")).unwrap();
    let sign_in = only(invoke(&mut shell, Action::SignIn).unwrap());
    let types = only(answer(&mut shell, sign_in.id.0, Answer::SignedIn));
    let summaries = vec![company_summary(all_rights())];
    assert_eq!(answer(&mut shell, types.id.0, Answer::RecordTypes(summaries)), vec![]);
    let before = shell.snapshot();
    assert_eq!(fail(&mut shell, 2, setup_required()), vec![]);
    assert_eq!(shell.snapshot(), before);
}

#[test]
fn sign_out_is_offered_while_required_and_off() {
    let mut shell = sent_from_home(Way::Password, required_off());
    assert_eq!(enabled(&shell, Action::SignOut), Some(true));
    let sign_out = only(invoke(&mut shell, Action::SignOut).unwrap());
    assert_eq!(sign_out.request, Request::SignOut);
    assert_eq!(shell.snapshot().route, Route::SignIn);
}

#[test]
fn without_the_rule_the_set_up_still_offers_back() {
    let shell = setting_up(Way::Password);
    assert_eq!(enabled(&shell, Action::Back), Some(true));
}
