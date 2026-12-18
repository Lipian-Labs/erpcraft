// SPDX-License-Identifier: AGPL-3.0-only
//! What the two-factor screen shows in each state: its fields, its actions and the notice that
//! explains the state when nothing else is to be said.

use erpcraft_api::FieldKind;
use serde_json::Value;

use crate::{
    Action, ActionState, FieldState, Notice, NoticeLevel, Route, SectionState, Snapshot,
    TwoFactorStatus,
};

use super::super::entry::{CODE, code_field};
use super::super::offer::offer;
use super::super::sign_in::{DIRECTORY_PASSWORD_MAX_LENGTH, PASSWORD, PASSWORD_MAX_LENGTH};
use super::super::text;
use super::super::value_check::check;
use super::{SignInWay, State, TwoFactorScreen};

/// The read-only field with the secret.
const SECRET: &str = "secret";
/// The read-only field with the secret's `otpauth://` address.
const OTPAUTH_URI: &str = "otpauth_uri";
/// The read-only field with the recovery codes, one per line.
const RECOVERY_CODES: &str = "recovery_codes";
/// How many characters of the secret go in each group, for reading it into the app.
const SECRET_GROUP: usize = 4;
/// At or below this many recovery codes left, the screen warns that they are running out.
const FEW_RECOVERY_CODES: u32 = 3;

impl TwoFactorScreen {
    /// What the screen shows now.
    pub(in super::super) fn snapshot(&self) -> Snapshot {
        let fields = self.fields();
        let sections =
            if fields.is_empty() { Vec::new() } else { vec![SectionState { label: None, fields }] };
        Snapshot {
            route: Route::TwoFactor,
            title: text::TWO_FACTOR_TITLE.to_owned(),
            busy: self.status.busy(),
            notice: self.status.notice.clone().or_else(|| self.state_notice()),
            sections,
            table: None,
            actions: self.actions(),
        }
    }

    /// Back (not while a change is out, so its answer is not lost; not listed while the person
    /// may not leave, the factor being required and off), the state's own actions (no Turn off
    /// while the factor is required), and Sign out.
    pub(in super::super) fn actions(&self) -> Vec<ActionState> {
        let busy = self.status.busy();
        let mut actions = Vec::new();
        if self.may_leave {
            actions.push(offer(Action::Back, !self.change_out(), busy));
        }
        let has_code = self.typed().is_some();
        match &self.state {
            State::Loading => {}
            State::Failed => actions.push(offer(Action::Reload, true, busy)),
            State::Off(status) if status.is_available => {
                actions.push(offer(Action::SetUpTwoFactor, self.proof().is_some(), busy));
            }
            State::Off(_) => {}
            State::SettingUp { .. } => {
                actions.push(offer(Action::ConfirmTwoFactor, has_code, busy));
                // Elsewhere Cancel is taken while busy; here it would drop the secret under a
                // confirm still out.
                actions.push(offer(Action::Cancel, !busy, busy));
            }
            State::Codes(_) => {
                let saved = offer(Action::Discard, true, busy);
                actions.push(ActionState { label: text::CODES_SAVED.to_owned(), ..saved });
            }
            State::On(_) => {
                actions.push(offer(Action::NewRecoveryCodes, has_code, busy));
                if self.may_turn_off() {
                    actions.push(offer(Action::TurnOffTwoFactor, has_code, busy));
                }
            }
        }
        actions.push(offer(Action::SignOut, true, busy));
        actions
    }

    /// The names of the fields shown now, in order.
    pub(super) fn field_names(&self) -> Vec<&'static str> {
        match &self.state {
            State::Off(_) if self.shows_password() => vec![PASSWORD],
            State::SettingUp { .. } => vec![SECRET, OTPAUTH_URI, CODE],
            State::Codes(_) => vec![RECOVERY_CODES],
            State::On(_) => vec![CODE],
            State::Loading | State::Failed | State::Off(_) => Vec::new(),
        }
    }

    /// The fields shown now: the password, the set-up's secret, address and code, the recovery
    /// codes, or the code while on.
    fn fields(&self) -> Vec<FieldState> {
        match &self.state {
            State::Off(_) if self.shows_password() => vec![self.password_field()],
            State::SettingUp { secret, .. } => vec![
                shown(SECRET, text::SECRET_LABEL, grouped(&secret.secret)),
                FieldState {
                    scannable: true,
                    ..shown(OTPAUTH_URI, text::OTPAUTH_LABEL, secret.otpauth_uri.clone())
                },
                code_field(&self.code.0),
            ],
            State::Codes(codes) => {
                vec![shown(RECOVERY_CODES, text::RECOVERY_CODES_LABEL, codes.0.join("\n"))]
            }
            State::On(_) => vec![code_field(&self.code.0)],
            State::Loading | State::Failed | State::Off(_) => Vec::new(),
        }
    }

    /// The password field: its value never shown, its error when it is not text or too long
    /// (for a directory, in characters or in bytes).
    fn password_field(&self) -> FieldState {
        let is_directory = matches!(self.way, SignInWay::Directory { .. });
        let (label, max_length) = if is_directory {
            (text::DIRECTORY_PASSWORD_LABEL, DIRECTORY_PASSWORD_MAX_LENGTH)
        } else {
            (text::PASSWORD_LABEL, PASSWORD_MAX_LENGTH)
        };
        let kind = FieldKind::Data { max_length };
        let typed = &self.password.0;
        let bytes = typed.as_str().map_or(0, str::len);
        let too_many_bytes = is_directory && bytes > usize::from(max_length);
        let error = match check(&kind, typed) {
            Err(issue) => Some(text::issue_text(issue)),
            Ok(_) if too_many_bytes => Some(text::PASSWORD_TOO_MANY_BYTES.to_owned()),
            Ok(_) => None,
        };
        FieldState {
            name: PASSWORD.to_owned(),
            label: label.to_owned(),
            kind,
            value: Value::Null,
            required: true,
            read_only: false,
            secret: true,
            sensitive: false,
            scannable: false,
            error,
        }
    }

    /// What the state says when the screen has nothing else to say.
    fn state_notice(&self) -> Option<Notice> {
        let said = match &self.state {
            State::Loading | State::Failed => return None,
            State::Off(status) => self.off_text(*status),
            State::SettingUp { .. } => text::SET_UP_BEGUN,
            State::Codes(_) => text::CODES_SHOWN,
            State::On(status) => return Some(on_notice(*status)),
        };
        Some(Notice { level: NoticeLevel::Info, text: said.to_owned() })
    }

    /// What the off state says: whether the organisation requires the factor, whether the server
    /// can set it up, and what to type for the way the person signed in.
    fn off_text(&self, status: TwoFactorStatus) -> &'static str {
        let password = match self.way {
            SignInWay::Password => true,
            SignInWay::Directory { .. } => return directory_off_text(status),
            SignInWay::Browser => self.asks_password,
        };
        match (status.is_available, status.is_required, password) {
            (false, false, _) => text::OFF_UNAVAILABLE,
            (false, true, _) => text::REQUIRED_OFF_UNAVAILABLE,
            (true, false, true) => text::OFF_WITH_PASSWORD,
            (true, false, false) => text::OFF_WITH_BROWSER,
            (true, true, true) => text::REQUIRED_OFF_WITH_PASSWORD,
            (true, true, false) => text::REQUIRED_OFF_WITH_BROWSER,
        }
    }
}

/// What the off state says to a person who signed in through a directory.
fn directory_off_text(status: TwoFactorStatus) -> &'static str {
    match (status.is_available, status.is_required) {
        (false, false) => text::OFF_UNAVAILABLE,
        (false, true) => text::REQUIRED_OFF_UNAVAILABLE,
        (true, false) => text::OFF_WITH_DIRECTORY,
        (true, true) => text::REQUIRED_OFF_WITH_DIRECTORY,
    }
}

/// What the screen says while the factor is on: an error when the recovery codes are running
/// out, so it is not missed.
fn on_notice(status: TwoFactorStatus) -> Notice {
    let few = status.recovery_codes_left <= FEW_RECOVERY_CODES;
    let level = if few { NoticeLevel::Error } else { NoticeLevel::Info };
    Notice { level, text: text::on_notice(status, few) }
}

/// A read-only text field showing `value`: the secret, its address or the recovery codes. Not
/// scannable; the address is made so where it is shown.
fn shown(name: &str, label: &str, value: String) -> FieldState {
    FieldState {
        name: name.to_owned(),
        label: label.to_owned(),
        kind: FieldKind::Text,
        value: Value::String(value),
        required: false,
        read_only: true,
        secret: false,
        sensitive: true,
        scannable: false,
        error: None,
    }
}

/// The secret in groups of four characters, for reading it into the app (`JBSW Y3DP EHPK 3PXP`).
fn grouped(secret: &str) -> String {
    let characters: Vec<char> = secret.chars().filter(|c| !c.is_whitespace()).collect();
    let groups: Vec<String> =
        characters.chunks(SECRET_GROUP).map(|group| group.iter().collect()).collect();
    groups.join(" ")
}

#[cfg(test)]
mod tests {
    use super::grouped;

    #[test]
    fn the_secret_is_grouped_in_fours() {
        assert_eq!(grouped("JBSWY3DPEHPK3PXP"), "JBSW Y3DP EHPK 3PXP");
        assert_eq!(grouped("JBSWY3DPEH"), "JBSW Y3DP EH");
        assert_eq!(grouped(""), "");
    }
}
