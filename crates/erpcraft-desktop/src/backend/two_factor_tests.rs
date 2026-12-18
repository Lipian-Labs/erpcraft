// SPDX-License-Identifier: AGPL-3.0-only
//! The two-factor screen's requests through the real client, against a server on this machine
//! the test opens (`loopback_server.rs`): each request's call and answer, the second send after a
//! refresh with its body built again, a wrong code refused with no refresh, a set-up refused
//! again after a refresh as its password's refusal, a change whose result may be lost answered
//! as not known and sent exactly once, a request marked as a retry not sent, and a refusal with
//! an error code this build does not know shown with its message. Expected values are written out
//! by hand.

use erpcraft_api::{ApiError, ErrorCode, TwoFactorSetupProof, TwoFactorStatus};
use erpcraft_ui_model::{
    Answer, Effect, Failure, OneTimeCode, RecoveryCodeList, Request, RequestId, SetUpProof,
    TwoFactorConfirm, TwoFactorSecret,
};

use super::loopback_server::{
    DIRECTORY, EXPIRED, Harness, REFRESH, Reply, SIGN_IN, Script, UNAVAILABLE, credentials,
    first_attempt, targets,
};

const STATUS: &str = "GET /api/v1/two-factor";
const SET_UP: &str = "POST /api/v1/two-factor/setup";
const CONFIRM: &str = "POST /api/v1/two-factor/confirm";
const RECOVERY_CODES: &str = "POST /api/v1/two-factor/recovery-codes";
const TURN_OFF: &str = "POST /api/v1/two-factor/disable";

/// The code the tests send, and the body that carries it.
const CODE: &str = "123456";
const CODE_BODY: &str = r#"{"code":"123456"}"#;

/// The factor off, on a server that names the directory's password as the set-up's proof.
const STATUS_DIRECTORY: &str = concat!(
    r#"{"data":{"is_on":false,"recovery_codes_left":0,"is_available":true,"#,
    r#""is_required":false,"setup_proof":"directory"},"#,
    r#""error":null,"meta":{"request_id":"r7","cursor":null,"has_more":null}}"#,
);

/// The factor on, with nine recovery codes left, on a server that can check codes and is too old
/// to name the set-up's proof.
const STATUS_ON: &str = concat!(
    r#"{"data":{"is_on":true,"recovery_codes_left":9,"is_available":true},"#,
    r#""error":null,"meta":{"request_id":"r8","cursor":null,"has_more":null}}"#,
);

/// The secret for the app, and the same as an `otpauth://` address.
const SECRET: &str = "JBSWY3DPEHPK3PXP";
const OTPAUTH_URI: &str = "otpauth://totp/acme:ana?secret=JBSWY3DPEHPK3PXP";
/// The set-up's id the server gives.
const SETUP_ID: &str = "5f0c8a2e-3b1d-4c6e-9a7f-2d4b6c8e0a1f";
const SET_UP_ANSWER: &str = concat!(
    r#"{"data":{"secret":"JBSWY3DPEHPK3PXP","#,
    r#""otpauth_uri":"otpauth://totp/acme:ana?secret=JBSWY3DPEHPK3PXP","#,
    r#""setup_id":"5f0c8a2e-3b1d-4c6e-9a7f-2d4b6c8e0a1f"},"#,
    r#""error":null,"meta":{"request_id":"r9","cursor":null,"has_more":null}}"#,
);
/// A set-up's answer from a server too old to give an id.
const SET_UP_ANSWER_WITHOUT_ID: &str = concat!(
    r#"{"data":{"secret":"JBSWY3DPEHPK3PXP","#,
    r#""otpauth_uri":"otpauth://totp/acme:ana?secret=JBSWY3DPEHPK3PXP"},"#,
    r#""error":null,"meta":{"request_id":"r9","cursor":null,"has_more":null}}"#,
);

/// Two recovery codes, as the server sends them.
const FIRST_RECOVERY_CODE: &str = "AAAA-BBBB-CCCC-DDDD";
const SECOND_RECOVERY_CODE: &str = "EEEE-FFFF-GGGG-HHHH";
const CODES_ANSWER: &str = concat!(
    r#"{"data":{"recovery_codes":["AAAA-BBBB-CCCC-DDDD","EEEE-FFFF-GGGG-HHHH"]},"#,
    r#""error":null,"meta":{"request_id":"r10","cursor":null,"has_more":null}}"#,
);

/// The refusal of a wrong, used or old code.
const WRONG_CODE_MESSAGE: &str = "That code is wrong, already used or too old.";
const WRONG_CODE: &str = concat!(
    r#"{"data":null,"error":{"code":"SECOND_FACTOR_INVALID","#,
    r#""message":"That code is wrong, already used or too old.","details":[]},"#,
    r#""meta":{"request_id":"r11","cursor":null,"has_more":null}}"#,
);

/// A refusal with a code this build does not know: a newer server's.
const UNKNOWN_MESSAGE: &str = "A newer server refused this.";
const UNKNOWN_CODE: &str = concat!(
    r#"{"data":null,"error":{"code":"SOMETHING_NEW","#,
    r#""message":"A newer server refused this.","details":[]},"#,
    r#""meta":{"request_id":"r12","cursor":null,"has_more":null}}"#,
);

/// A success whose body is not the envelope.
const NOT_THE_ENVELOPE: &str = "not the envelope";

/// The code the tests send, as the model gives it.
fn code() -> OneTimeCode {
    OneTimeCode(CODE.to_owned())
}

/// The confirm with the tests' code, naming `setup_id`.
fn confirm(setup_id: Option<&str>) -> Request {
    let setup_id = setup_id.map(str::to_owned);
    Request::ConfirmTwoFactor(TwoFactorConfirm { code: code(), setup_id })
}

/// A set-up proved by the current password alone, as for a password sign-in.
fn set_up() -> Request {
    Request::SetUpTwoFactor(SetUpProof {
        user_name: None,
        current_password: Some("secret".to_owned()),
    })
}

/// The four changes and where each is sent.
fn changes() -> [(Request, &'static str); 4] {
    [
        (set_up(), SET_UP),
        (confirm(None), CONFIRM),
        (Request::NewRecoveryCodes(code()), RECOVERY_CODES),
        (Request::TurnOffTwoFactor(code()), TURN_OFF),
    ]
}

/// The recovery codes the server sends, as the model's answer.
fn recovery_codes() -> Answer {
    let codes = [FIRST_RECOVERY_CODE, SECOND_RECOVERY_CODE].map(str::to_owned).to_vec();
    Answer::RecoveryCodes(RecoveryCodeList(codes))
}

#[test]
fn the_status_is_read() {
    let harness =
        Harness::signed_in(|_, _| Reply::Answer { status: "200 OK", etag: None, body: STATUS_ON });
    let outcome = harness.run(first_attempt(2, Request::TwoFactorStatus));
    let status = TwoFactorStatus {
        is_on: true,
        recovery_codes_left: 9,
        is_available: true,
        is_required: false,
        setup_proof: None,
    };
    assert_eq!(outcome, Ok(Answer::TwoFactorStatus(status)));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, STATUS]);
}

#[test]
fn the_status_names_the_proof_a_set_up_needs() {
    let harness = Harness::signed_in(|_, _| Reply::Answer {
        status: "200 OK",
        etag: None,
        body: STATUS_DIRECTORY,
    });
    let outcome = harness.run(first_attempt(2, Request::TwoFactorStatus));
    let Ok(Answer::TwoFactorStatus(status)) = outcome else { panic!("{outcome:?}") };
    assert_eq!(status.setup_proof, Some(TwoFactorSetupProof::Directory));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, STATUS]);
}

#[test]
fn a_set_up_sends_the_proof_with_no_key_and_gives_the_secret() {
    let harness = Harness::signed_in(|_, _| Reply::Answer {
        status: "200 OK",
        etag: None,
        body: SET_UP_ANSWER,
    });
    let directory = Request::SetUpTwoFactor(SetUpProof {
        user_name: Some("ana".to_owned()),
        current_password: Some("secret".to_owned()),
    });
    let outcome = harness.run(first_attempt(2, directory));
    let secret = TwoFactorSecret {
        secret: SECRET.to_owned(),
        otpauth_uri: OTPAUTH_URI.to_owned(),
        setup_id: Some(SETUP_ID.to_owned()),
    };
    assert_eq!(outcome, Ok(Answer::TwoFactorSecret(secret)));
    let seen = harness.requests();
    assert_eq!(targets(&seen), [SIGN_IN, SET_UP]);
    assert_eq!(seen[1].body, r#"{"user_name":"ana","current_password":"secret"}"#);
    assert_eq!(seen[1].header("idempotency-key"), None);
}

#[test]
fn a_confirm_and_new_recovery_codes_send_the_code_and_give_the_codes() {
    let harness = Harness::signed_in(|_, _| Reply::Answer {
        status: "200 OK",
        etag: None,
        body: CODES_ANSWER,
    });
    let confirmed = harness.run(first_attempt(2, confirm(None)));
    assert_eq!(confirmed, Ok(recovery_codes()));
    let replaced = harness.run(first_attempt(3, Request::NewRecoveryCodes(code())));
    assert_eq!(replaced, Ok(recovery_codes()));
    let seen = harness.requests();
    assert_eq!(targets(&seen), [SIGN_IN, CONFIRM, RECOVERY_CODES]);
    for request in &seen[1..] {
        assert_eq!(request.body, CODE_BODY, "{}", request.target);
        assert_eq!(request.header("idempotency-key"), None, "{}", request.target);
    }
}

#[test]
fn a_confirm_sends_the_set_up_id_it_was_given_and_none_from_an_older_server() {
    let harness = Harness::signed_in(|target, _| {
        let body = if target == SET_UP { SET_UP_ANSWER_WITHOUT_ID } else { CODES_ANSWER };
        Reply::Answer { status: "200 OK", etag: None, body }
    });
    let named = harness.run(first_attempt(2, confirm(Some(SETUP_ID))));
    assert_eq!(named, Ok(recovery_codes()));
    let older = harness.run(first_attempt(3, set_up()));
    let Ok(Answer::TwoFactorSecret(secret)) = older else { panic!("{older:?}") };
    assert_eq!(secret.setup_id, None);
    let unnamed = harness.run(first_attempt(4, confirm(secret.setup_id.as_deref())));
    assert_eq!(unnamed, Ok(recovery_codes()));
    let seen = harness.requests();
    assert_eq!(targets(&seen), [SIGN_IN, CONFIRM, SET_UP, CONFIRM]);
    let named_body = format!(r#"{{"code":"123456","setup_id":"{SETUP_ID}"}}"#);
    assert_eq!(seen[1].body, named_body);
    assert_eq!(seen[3].body, CODE_BODY);
}

#[test]
fn turning_the_factor_off_is_done() {
    let harness =
        Harness::signed_in(|_, _| Reply::Answer { status: "204 No Content", etag: None, body: "" });
    let outcome = harness.run(first_attempt(2, Request::TurnOffTwoFactor(code())));
    assert_eq!(outcome, Ok(Answer::Done));
    let seen = harness.requests();
    assert_eq!(targets(&seen), [SIGN_IN, TURN_OFF]);
    assert_eq!(seen[1].body, CODE_BODY);
}

#[test]
fn a_code_refused_for_an_expired_token_is_sent_again_after_a_refresh() {
    let harness = Harness::signed_in(|_, before| match before {
        0 => Reply::Answer { status: "401 Unauthorized", etag: None, body: EXPIRED },
        _ => Reply::Answer { status: "200 OK", etag: None, body: CODES_ANSWER },
    });
    let outcome = harness.run(first_attempt(2, confirm(None)));
    assert_eq!(outcome, Ok(recovery_codes()));
    let seen = harness.requests();
    assert_eq!(targets(&seen), [SIGN_IN, CONFIRM, REFRESH, CONFIRM]);
    // The client consumed the first body: the second was built again from the request.
    assert_eq!(seen[1].body, CODE_BODY);
    assert_eq!(seen[3].body, CODE_BODY);
}

#[test]
fn a_wrong_code_is_refused_with_no_refresh() {
    let harness = Harness::signed_in(|_, _| Reply::Answer {
        status: "401 Unauthorized",
        etag: None,
        body: WRONG_CODE,
    });
    let outcome = harness.run(first_attempt(2, confirm(None)));
    let refusal = ApiError::new(ErrorCode::SecondFactorInvalid, WRONG_CODE_MESSAGE);
    assert_eq!(outcome, Err(Failure::Refused(refusal)));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, CONFIRM]);
}

/// Every request refused for an expired token, before and after the refresh.
fn always_expired(_: &str, _: usize) -> Reply {
    Reply::Answer { status: "401 Unauthorized", etag: None, body: EXPIRED }
}

#[test]
fn a_set_up_refused_again_after_a_refresh_was_refused_for_its_password() {
    let harness = Harness::signed_in(always_expired);
    let outcome = harness.run(first_attempt(2, set_up()));
    let refusal = ApiError::new(ErrorCode::Unauthenticated, "The session has expired.");
    assert_eq!(outcome, Err(Failure::Refused(refusal)));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, SET_UP, REFRESH, SET_UP]);
}

#[test]
fn any_other_request_refused_again_after_a_refresh_signs_out() {
    let harness = Harness::signed_in(always_expired);
    let outcome = harness.run(first_attempt(2, confirm(None)));
    assert_eq!(outcome, Err(Failure::SignedOut));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, CONFIRM, REFRESH, CONFIRM]);
}

/// Runs each change against a server that answers it as `script` says, and checks that it is
/// not known and was sent exactly once.
fn each_change_is_not_known_and_sent_once(script: Script) {
    for (request, target) in changes() {
        let harness = Harness::signed_in(script);
        let outcome = harness.run(first_attempt(2, request));
        assert_eq!(outcome, Err(Failure::OutcomeUnknown), "{target}");
        assert_eq!(targets(&harness.requests()), [SIGN_IN, target]);
    }
}

#[test]
fn a_change_answered_with_a_server_error_is_not_known_and_not_sent_again() {
    each_change_is_not_known_and_sent_once(|_, _| Reply::Answer {
        status: "503 Service Unavailable",
        etag: None,
        body: UNAVAILABLE,
    });
}

#[test]
fn a_change_whose_answer_was_lost_is_not_known_and_not_sent_again() {
    each_change_is_not_known_and_sent_once(|_, _| Reply::Close);
}

#[test]
fn a_change_whose_successful_answer_could_not_be_read_is_not_known_and_not_sent_again() {
    // A success cut short: applied, with its result gone (for turning it off too, whose `204`
    // carries nothing to decode).
    each_change_is_not_known_and_sent_once(|_, _| Reply::CutShort {
        status: "200 OK",
        body: NOT_THE_ENVELOPE,
    });
}

#[test]
fn a_change_whose_successful_answer_is_not_the_envelope_is_not_known() {
    let harness = Harness::signed_in(|_, _| Reply::Answer {
        status: "200 OK",
        etag: None,
        body: NOT_THE_ENVELOPE,
    });
    let outcome = harness.run(first_attempt(2, confirm(None)));
    assert_eq!(outcome, Err(Failure::OutcomeUnknown));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, CONFIRM]);
}

#[test]
fn a_two_factor_request_marked_as_a_retry_is_not_sent() {
    let harness = Harness::signed_in(|_, _| Reply::Close);
    for (request, target) in changes() {
        let retry = Effect { id: RequestId(3), request, retry_of: Some(RequestId(2)) };
        assert_eq!(harness.run(retry), Err(Failure::CannotRetry), "{target}");
    }
    assert_eq!(targets(&harness.requests()), [SIGN_IN]);
}

#[test]
fn a_refusal_with_an_unknown_code_is_shown_with_its_message() {
    // Every request but the harness's own sign-in is refused with a code this build does not
    // know. The sign-in comes last: it replaces the session the others are sent under.
    let harness = Harness::signed_in(|_, _| Reply::Answer {
        status: "409 Conflict",
        etag: None,
        body: UNKNOWN_CODE,
    });
    let expected = Err(Failure::RefusedUnknown(UNKNOWN_MESSAGE.to_owned()));
    assert_eq!(harness.run(first_attempt(2, Request::TwoFactorStatus)), expected, "a read");
    let turn_off = harness.run(first_attempt(3, Request::TurnOffTwoFactor(code())));
    assert_eq!(turn_off, expected, "a change");
    let directory = harness.run(first_attempt(4, Request::DirectorySignIn(credentials())));
    assert_eq!(directory, expected, "a sign-in");
    assert_eq!(targets(&harness.requests()), [SIGN_IN, STATUS, TURN_OFF, DIRECTORY]);
}
