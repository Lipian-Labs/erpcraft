// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through the tenant's provider (#102): the methods asked when the tenant field is
//! left, the provider offered or not, the wait for the browser, Cancel and the late answer, and
//! what each failure tells the user to do.

use erpcraft_ui_model::{
    Action, Answer, Command, CommandError, Effect, Failure, Notice, NoticeLevel,
    ProviderSignInError, Request, RequestId, Route, Shell, SignInMethods, SignInProvider,
    SignInProviderKind,
};
use serde_json::json;

use crate::support::{act, answer, effect, enabled, fail, invoke, set};

fn leave(shell: &mut Shell, name: &str) -> Result<Vec<Effect>, CommandError> {
    shell.dispatch(Command::LeaveField { name: name.to_owned() })
}

fn methods(password: bool, provider: Option<&str>) -> Answer {
    let provider = provider
        .map(|label| SignInProvider { label: label.to_owned(), kind: SignInProviderKind::Browser });
    Answer::SignInMethods(SignInMethods { password, provider })
}

fn lookup(tenant: &str) -> Request {
    Request::SignInMethods { tenant: tenant.to_owned() }
}

/// The sign-in form for `acme`, whose methods came back (request 1) as `password` and Contoso.
fn with_contoso(password: bool) -> Shell {
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    assert_eq!(leave(&mut shell, "tenant").unwrap(), vec![effect(1, lookup("acme"))]);
    assert_eq!(answer(&mut shell, 1, methods(password, Some("Contoso"))), vec![]);
    shell
}

/// As [`with_contoso`] with passwords on, and the browser out for request 2.
fn waiting_for_browser() -> Shell {
    let mut shell = with_contoso(true);
    let sent = invoke(&mut shell, Action::SignInWithProvider).unwrap();
    let tenant = "acme".to_owned();
    assert_eq!(sent, vec![effect(2, Request::ProviderSignIn { tenant })]);
    shell
}

#[test]
fn leaving_the_tenant_field_asks_its_methods_without_making_the_form_busy() {
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("  acme ")).unwrap();
    assert_eq!(leave(&mut shell, "tenant").unwrap(), vec![effect(1, lookup("acme"))]);
    assert!(!shell.snapshot().busy);
    // Typing goes on while the question is out.
    assert_eq!(set(&mut shell, "email", json!("ana@example.com")), Ok(vec![]));
    assert_eq!(set(&mut shell, "password", json!("hunter2-hunter2")), Ok(vec![]));
    assert_eq!(enabled(&shell, Action::SignIn), Some(true));
}

#[test]
fn a_lookup_refused_with_a_code_this_build_cannot_read_shows_the_message() {
    let refusal = || Failure::RefusedUnknown("This tenant is being moved.".to_owned());
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    leave(&mut shell, "tenant").unwrap();
    assert_eq!(fail(&mut shell, 1, refusal()), vec![]);
    assert_eq!(shell.snapshot().notice.unwrap().text, "This tenant is being moved.");
    // About a tenant no longer in the field, it says nothing.
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    leave(&mut shell, "tenant").unwrap();
    set(&mut shell, "tenant", json!("other")).unwrap();
    assert_eq!(fail(&mut shell, 1, refusal()), vec![]);
    assert_eq!(shell.snapshot().notice, None);
}

#[test]
fn leaving_asks_only_about_a_tenant_not_yet_known_or_asked() {
    let mut shell = Shell::new();
    assert_eq!(leave(&mut shell, "tenant"), Ok(vec![]), "an empty field names no tenant");
    set(&mut shell, "tenant", json!("acme")).unwrap();
    assert_eq!(leave(&mut shell, "tenant").unwrap(), vec![effect(1, lookup("acme"))]);
    assert_eq!(leave(&mut shell, "tenant"), Ok(vec![]), "already asked");
    answer(&mut shell, 1, methods(true, None));
    assert_eq!(leave(&mut shell, "tenant"), Ok(vec![]), "already known");
    assert_eq!(leave(&mut shell, "email"), Ok(vec![]));
    assert_eq!(leave(&mut shell, "password"), Ok(vec![]));
    let unknown = leave(&mut shell, "colour");
    assert_eq!(unknown, Err(CommandError::NoSuchField("colour".to_owned())));
}

#[test]
fn a_tenant_without_a_provider_keeps_the_password_form_as_it_was() {
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    leave(&mut shell, "tenant").unwrap();
    let before = shell.snapshot();
    answer(&mut shell, 1, methods(true, None));
    assert_eq!(shell.snapshot(), before);
    assert_eq!(shell.snapshot().actions, vec![act(Action::SignIn, "Sign in", false)]);
}

#[test]
fn a_provider_is_offered_after_the_password() {
    let shell = with_contoso(true);
    let expected = vec![
        act(Action::SignIn, "Sign in with password", false),
        act(Action::SignInWithProvider, "Sign in with Contoso", true),
    ];
    assert_eq!(shell.snapshot().actions, expected);
}

#[test]
fn with_passwords_off_the_provider_comes_first_and_the_password_still_works() {
    let mut shell = with_contoso(false);
    let expected = vec![
        act(Action::SignInWithProvider, "Sign in with Contoso", true),
        act(Action::SignIn, "Sign in with password", false),
    ];
    assert_eq!(shell.snapshot().actions, expected);
    // A local administrator signs in with a password: the fields still take one.
    set(&mut shell, "email", json!("admin@example.com")).unwrap();
    set(&mut shell, "password", json!("hunter2-hunter2")).unwrap();
    assert_eq!(enabled(&shell, Action::SignIn), Some(true));
    let sent = invoke(&mut shell, Action::SignIn).unwrap();
    assert!(matches!(&sent[..], [Effect { request: Request::SignIn(_), .. }]), "{sent:?}");
}

#[test]
fn the_provider_is_offered_only_while_the_field_names_its_tenant() {
    let mut shell = with_contoso(true);
    set(&mut shell, "tenant", json!("globex")).unwrap();
    assert_eq!(enabled(&shell, Action::SignInWithProvider), None);
    let refused = invoke(&mut shell, Action::SignInWithProvider);
    assert_eq!(refused, Err(CommandError::NotAvailable(Action::SignInWithProvider)));
    set(&mut shell, "tenant", json!("acme ")).unwrap();
    assert_eq!(enabled(&shell, Action::SignInWithProvider), Some(true));
}

#[test]
fn an_answer_for_a_tenant_no_longer_in_the_field_is_ignored() {
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    leave(&mut shell, "tenant").unwrap();
    set(&mut shell, "tenant", json!("globex")).unwrap();
    answer(&mut shell, 1, methods(true, Some("Contoso")));
    assert_eq!(enabled(&shell, Action::SignInWithProvider), None);
    // Back to acme: what came for it was not kept, so it is asked again.
    set(&mut shell, "tenant", json!("acme")).unwrap();
    assert_eq!(enabled(&shell, Action::SignInWithProvider), None);
    assert_eq!(leave(&mut shell, "tenant").unwrap(), vec![effect(2, lookup("acme"))]);
}

#[test]
fn an_answer_to_an_earlier_question_is_dropped() {
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    leave(&mut shell, "tenant").unwrap();
    set(&mut shell, "tenant", json!("globex")).unwrap();
    assert_eq!(leave(&mut shell, "tenant").unwrap(), vec![effect(2, lookup("globex"))]);
    set(&mut shell, "tenant", json!("acme")).unwrap();
    // Request 1 asked about acme, which the field names again, but request 2 replaced it.
    answer(&mut shell, 1, methods(true, Some("Contoso")));
    assert_eq!(enabled(&shell, Action::SignInWithProvider), None);
}

#[test]
fn a_failed_question_changes_nothing_and_leaving_again_asks_again() {
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    leave(&mut shell, "tenant").unwrap();
    let before = shell.snapshot();
    assert_eq!(fail(&mut shell, 1, Failure::Unreachable), vec![]);
    assert_eq!(shell.snapshot(), before);
    assert_eq!(shell.snapshot().notice, None);
    // Leaving any field asks again: the user need not go back to the tenant's.
    assert_eq!(leave(&mut shell, "email").unwrap(), vec![effect(2, lookup("acme"))]);
    fail(&mut shell, 2, Failure::Unreachable);
    assert_eq!(leave(&mut shell, "password").unwrap(), vec![effect(3, lookup("acme"))]);
    answer(&mut shell, 3, methods(false, Some("Contoso")));
    assert_eq!(enabled(&shell, Action::SignInWithProvider), Some(true));
}

#[test]
fn leaving_a_field_of_a_busy_form_asks_nothing_and_is_not_refused() {
    let mut shell = Shell::new();
    set(&mut shell, "tenant", json!("acme")).unwrap();
    set(&mut shell, "email", json!("ana@example.com")).unwrap();
    set(&mut shell, "password", json!("hunter2-hunter2")).unwrap();
    invoke(&mut shell, Action::SignIn).unwrap();
    assert!(shell.snapshot().busy);
    assert_eq!(leave(&mut shell, "tenant"), Ok(vec![]));
    assert_eq!(leave(&mut shell, "password"), Ok(vec![]));
}

#[test]
fn signing_in_through_the_provider_waits_for_the_browser_and_offers_cancel() {
    let mut shell = waiting_for_browser();
    let snapshot = shell.snapshot();
    assert!(snapshot.busy);
    let waiting = "Your browser has opened your organisation's sign-in page. Sign in there, then come back to this window. Cancel stops waiting.";
    assert_eq!(
        snapshot.notice,
        Some(Notice { level: NoticeLevel::Info, text: waiting.to_owned() })
    );
    let expected = vec![
        act(Action::SignIn, "Sign in with password", false),
        act(Action::SignInWithProvider, "Sign in with Contoso", false),
        act(Action::Cancel, "Cancel", true),
    ];
    assert_eq!(snapshot.actions, expected);
    assert_eq!(set(&mut shell, "tenant", json!("globex")), Err(CommandError::Busy));
    let next = answer(&mut shell, 2, Answer::SignedIn);
    assert_eq!(next, vec![effect(3, Request::RecordTypes)]);
    assert_eq!(shell.snapshot().route, Route::Home);
}

#[test]
fn cancel_stops_waiting_and_a_late_answer_signs_nobody_in() {
    let mut shell = waiting_for_browser();
    let sent = invoke(&mut shell, Action::Cancel).unwrap();
    let cancel = Request::CancelProviderSignIn { sign_in: RequestId(2) };
    assert_eq!(sent, vec![effect(3, cancel)]);
    let snapshot = shell.snapshot();
    assert!(!snapshot.busy);
    assert_eq!(snapshot.notice, None);
    assert_eq!(enabled(&shell, Action::Cancel), None);
    assert_eq!(enabled(&shell, Action::SignInWithProvider), Some(true));
    // The sign-in's answer, and the cancel's, come late and change nothing.
    assert_eq!(answer(&mut shell, 2, Answer::SignedIn), vec![]);
    assert_eq!(answer(&mut shell, 3, Answer::Done), vec![]);
    assert_eq!(shell.snapshot(), snapshot);
    assert_eq!(shell.snapshot().route, Route::SignIn);
}

#[test]
fn cancel_is_not_available_while_nothing_waits_for_the_browser() {
    let mut shell = with_contoso(true);
    assert_eq!(invoke(&mut shell, Action::Cancel), Err(CommandError::NotAvailable(Action::Cancel)));
}

#[test]
fn each_failure_of_the_provider_says_what_to_do_next() {
    let texts = [
        (
            Failure::Provider(ProviderSignInError::Refused),
            "Your organisation's sign-in page did not let you in. Try again, and ask your administrator if it keeps refusing.",
        ),
        (
            Failure::Provider(ProviderSignInError::NotLinked),
            "You signed in at your organisation, but that account is not linked to a user here. Ask an administrator to link your account, then sign in again.",
        ),
        (
            Failure::Provider(ProviderSignInError::Expired),
            "The sign-in took too long and was given up. Start it again.",
        ),
        (
            Failure::Provider(ProviderSignInError::Unavailable),
            "Your organisation's sign-in service could not be reached or did not answer as it should. Try again later; a local administrator can still sign in with a password.",
        ),
        (
            Failure::BrowserNotOpened,
            "Your browser could not be opened. Check that a web browser is installed and set as the default, then try again.",
        ),
    ];
    for (failure, text) in texts {
        let mut shell = waiting_for_browser();
        assert_eq!(fail(&mut shell, 2, failure.clone()), vec![]);
        let snapshot = shell.snapshot();
        let expected = Notice { level: NoticeLevel::Error, text: text.to_owned() };
        assert_eq!(snapshot.notice, Some(expected), "{failure:?}");
        assert!(!snapshot.busy);
        // The provider stays offered: starting again is one click.
        assert_eq!(enabled(&shell, Action::SignInWithProvider), Some(true), "{failure:?}");
    }
}

#[test]
fn a_refused_start_shows_the_servers_message() {
    let mut shell = waiting_for_browser();
    let refusal = erpcraft_api::ApiError::new(
        erpcraft_api::ErrorCode::BadRequest,
        "This tenant has no provider.",
    );
    fail(&mut shell, 2, Failure::Refused(refusal));
    let expected =
        Notice { level: NoticeLevel::Error, text: "This tenant has no provider.".to_owned() };
    assert_eq!(shell.snapshot().notice, Some(expected));
}

#[test]
fn leaving_a_field_shows_its_name_in_debug() {
    let shown = format!("{:?}", Command::LeaveField { name: "tenant".to_owned() });
    assert_eq!(shown, r#"LeaveField { name: "tenant" }"#);
}
