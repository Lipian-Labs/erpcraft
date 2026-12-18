// SPDX-License-Identifier: AGPL-3.0-only
//! What a person types that the sign-in form and the two-factor screen share: a secret kept out
//! of `Debug` output, a field's filled text, and the code field (a code from the authenticator
//! app or a recovery code), with its cap and how a typed code is sent.

use erpcraft_api::FieldKind;
use serde_json::Value;

use crate::FieldState;

use super::text;
use super::value_check::{check, is_filled};

/// The code field's name, at the sign-in form's code step and on the two-factor screen.
pub(super) const CODE: &str = "code";
/// The longest code the field takes: a recovery code with its hyphens and a few stray spaces
/// fits many times over. Its shape is the server's to judge.
pub(super) const CODE_MAX_LENGTH: u16 = 64;

/// A secret as typed: a password, or a second factor's code. Its `Debug` shows nothing of it.
#[derive(Default)]
pub(super) struct Secret(pub(super) Value);

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Secret(..)")
    }
}

/// The field's text, if it is filled and is text of at most `max_length` characters.
pub(super) fn filled_text(value: &Value, max_length: u16) -> Option<String> {
    let value = check(&FieldKind::Data { max_length }, value).ok().filter(is_filled)?;
    value.as_str().map(str::to_owned)
}

/// The code as it is sent: the field's text without white space at either end, when it fits
/// and is more than white space.
pub(super) fn typed_code(value: &Value) -> Option<String> {
    let typed = filled_text(value, CODE_MAX_LENGTH)?;
    let code = typed.trim();
    (!code.is_empty()).then(|| code.to_owned())
}

/// The code field, required and showing what was typed (a code works once, so it is not
/// hidden), with an error when it is not text or too long.
pub(super) fn code_field(value: &Value) -> FieldState {
    let kind = FieldKind::Data { max_length: CODE_MAX_LENGTH };
    let error = check(&kind, value).err().map(text::issue_text);
    FieldState {
        name: CODE.to_owned(),
        label: text::CODE_LABEL.to_owned(),
        kind,
        value: value.clone(),
        required: true,
        read_only: false,
        secret: false,
        sensitive: false,
        scannable: false,
        error,
    }
}
