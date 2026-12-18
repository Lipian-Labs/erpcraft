// SPDX-License-Identifier: AGPL-3.0-only
//! The element ids the screens are drawn with, stable across frames and documented, so a test
//! (or later an accessibility layer or an agent, #67) finds a field, a row or an action by what
//! it is rather than by where it is drawn.

use erpcraft_ui_model::Action;

/// The screen's title.
pub const TITLE_ID: &str = "title";
/// The busy indicator, drawn while a request is out.
pub const BUSY_ID: &str = "busy";
/// The snapshot's notice.
pub const NOTICE_ID: &str = "notice";
/// Why the last command was refused.
pub const REFUSAL_ID: &str = "refusal";
/// A table row, with its index in the table: `(ROW_ID, index)`.
pub const ROW_ID: &str = "row";
/// What a table says when a load of it finished with no rows.
pub const EMPTY_TABLE_ID: &str = "empty-table";
/// What a table says when the model has more rows than it shows.
pub const MORE_ROWS_ID: &str = "more-rows";

/// The id of the input of the field `name`.
pub fn field_id(name: &str) -> String {
    format!("field-{name}")
}

/// The id of what is wrong with the field `name`, drawn under its input.
pub fn field_error_id(name: &str) -> String {
    format!("field-error-{name}")
}

/// The id of the QR code drawn under the input of the `scannable` field `name`.
pub fn field_qr_code_id(name: &str) -> String {
    format!("field-qr-code-{name}")
}

/// The id of the toolbar button of `action`.
pub fn action_id(action: Action) -> &'static str {
    match action {
        Action::SignIn => "action-sign-in",
        Action::SignOut => "action-sign-out",
        Action::Back => "action-back",
        Action::Reload => "action-reload",
        Action::LoadMore => "action-load-more",
        Action::New => "action-new",
        Action::Save => "action-save",
        Action::Discard => "action-discard",
        Action::Delete => "action-delete",
        Action::Retry => "action-retry",
        Action::SignInWithProvider => "action-sign-in-with-provider",
        Action::Cancel => "action-cancel",
        Action::SignInWithDirectory => "action-sign-in-with-directory",
        Action::TwoFactor => "action-two-factor",
        Action::SetUpTwoFactor => "action-set-up-two-factor",
        Action::ConfirmTwoFactor => "action-confirm-two-factor",
        Action::NewRecoveryCodes => "action-new-recovery-codes",
        Action::TurnOffTwoFactor => "action-turn-off-two-factor",
    }
}
