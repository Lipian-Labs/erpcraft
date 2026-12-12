// SPDX-License-Identifier: AGPL-3.0-only
//! The bodies of the user administration routes: `POST /api/v1/users` takes a
//! [`NewUserRequest`] and answers with the user as `GET /api/v1/users/{name}` reads it;
//! `PUT /api/v1/users/{name}/password` takes a [`PasswordRequest`] (with the current password
//! when users change their own); and
//! `POST /api/v1/users/{name}/disable` takes no body. The two with a password print nothing of
//! it in `Debug`.

use serde::{Deserialize, Serialize};

/// The path segment, after a user's path, of the route that sets their password.
pub const PASSWORD_SEGMENT: &str = "password";

/// The path segment, after a user's path, of the route that disables them.
pub const DISABLE_SEGMENT: &str = "disable";

/// Whether a user works in the desktop app or the portal, as the User record's `user_type`
/// stores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UserType {
    /// Staff, a new user's default.
    #[default]
    Staff,
    /// A portal user (a customer's or a supplier's contact).
    Portal,
}

/// A new user. The email is also the user's name; it is trimmed and lower-cased when stored.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewUserRequest {
    /// The email.
    pub email: String,
    /// The name people see.
    pub full_name: String,
    /// A language tag (`en`, `pt-BR`), or `None` for the tenant's language.
    #[serde(default)]
    pub language: Option<String>,
    /// An IANA time zone name (`America/Chicago`), or `None` for the tenant's time zone.
    #[serde(default)]
    pub time_zone: Option<String>,
    /// Staff unless given.
    #[serde(default)]
    pub user_type: UserType,
    /// The user's first password, or `None` to leave them unable to sign in until one is set.
    #[serde(default)]
    pub password: Option<String>,
}

/// A new password for a user.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordRequest {
    /// The new password as typed.
    pub password: String,
    /// The user's current password: required when users change their own password, ignored
    /// when someone with Write on the user sets it for them.
    #[serde(default)]
    pub current_password: Option<String>,
}

impl std::fmt::Debug for NewUserRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NewUserRequest")
            .field("user_type", &self.user_type)
            .field("has_password", &self.password.is_some())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PasswordRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("PasswordRequest").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_user_needs_only_email_and_full_name() {
        let body = r#"{"email":"ana@example.com","full_name":"Ana Lopez"}"#;
        let request: NewUserRequest = serde_json::from_str(body).unwrap();
        assert_eq!(request.email, "ana@example.com");
        assert_eq!(request.full_name, "Ana Lopez");
        assert_eq!((request.language, request.time_zone, request.password), (None, None, None));
        assert_eq!(request.user_type, UserType::Staff);
    }

    #[test]
    fn user_types_are_written_as_the_record_stores_them() {
        assert_eq!(serde_json::to_string(&UserType::Staff).unwrap(), r#""Staff""#);
        assert_eq!(serde_json::to_string(&UserType::Portal).unwrap(), r#""Portal""#);
    }

    #[test]
    fn the_current_password_may_be_left_out() {
        let request: PasswordRequest = serde_json::from_str(r#"{"password":"x"}"#).unwrap();
        assert_eq!(request.current_password, None);
        let body = r#"{"password":"x","current_password":"y"}"#;
        let request: PasswordRequest = serde_json::from_str(body).unwrap();
        assert_eq!(request.current_password.as_deref(), Some("y"));
    }

    #[test]
    fn unknown_fields_are_refused() {
        let body = r#"{"email":"a@example.com","full_name":"A","enabled":false}"#;
        assert!(serde_json::from_str::<NewUserRequest>(body).is_err());
        assert!(serde_json::from_str::<PasswordRequest>(r#"{"password":"x","y":1}"#).is_err());
    }

    #[test]
    fn debug_shows_no_password_or_personal_value() {
        let request = NewUserRequest {
            email: "ana@example.com".to_owned(),
            full_name: "Ana Lopez".to_owned(),
            language: None,
            time_zone: None,
            user_type: UserType::Staff,
            password: Some("correct horse".to_owned()),
        };
        let shown = format!("{request:?}");
        assert!(!shown.contains("horse") && !shown.contains("example"), "{shown}");
        assert!(!shown.contains("Lopez"), "{shown}");
        let password = PasswordRequest {
            password: "correct horse".to_owned(),
            current_password: Some("battery staple".to_owned()),
        };
        let shown = format!("{password:?}");
        assert!(!shown.contains("horse") && !shown.contains("staple"), "{shown}");
    }
}
