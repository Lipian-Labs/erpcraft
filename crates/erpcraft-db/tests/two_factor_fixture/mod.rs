// SPDX-License-Identifier: AGPL-3.0-only
//! Shared by the two two-factor test binaries (`two_factor`, `two_factor_setup`), on top of the
//! provider fixture: the servers' key, a factor turned on for the fixture's user, the codes their
//! app shows, and sign-ins with a code.
// Each test binary compiles this module and uses only part of it.
#![allow(dead_code)]

use std::collections::HashSet;
use std::time::Duration;

use erpcraft_auth::clock::{Clock as _, Timestamp};
use erpcraft_auth::password::Password;
use erpcraft_auth::{
    AuthError, BeginTwoFactor, Principal, RecoveryCodes, SecondFactor, SessionTokens, SignIn,
    TwoFactorKey, TwoFactorSetup, TwoFactorStatus, UseTwoFactor, two_factor_code,
};

use crate::provider_fixture::{ADDRESS, EMAIL, Fixture, HERE, PASSWORD};

/// The servers' two-factor key.
pub const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
/// Another key, as a server set up wrongly would have.
pub const OTHER_KEY: &str = "f0e0d0c0b0a090807060504030201000ffeeddccbbaa99887766554433221100";
/// One step of the codes.
pub const STEP: Duration = Duration::from_secs(30);
/// A password that is not the user's.
pub const WRONG_PASSWORD: &str = "correct horse battery stapler";

/// The servers' key.
pub fn key() -> TwoFactorKey {
    TwoFactorKey::from_hex(KEY).unwrap()
}

/// The key of a server set up wrongly.
pub fn other_key() -> TwoFactorKey {
    TwoFactorKey::from_hex(OTHER_KEY).unwrap()
}

/// A factor turned on: its secret, its recovery codes as shown, and the session that did it.
pub struct TurnedOn {
    pub secret: String,
    pub recovery_codes: Vec<String>,
    pub session: SessionTokens,
}

impl Fixture {
    /// The fixture's user.
    pub fn principal(&self) -> Principal {
        Principal { tenant_id: HERE, user_id: self.user }
    }

    /// Turns on the user's two-factor sign-in with `key`, from a password sign-in of its own,
    /// then moves the clock one step on, so the code it was confirmed with is not the current one.
    pub async fn turn_on_two_factor(&self, key: &TwoFactorKey) -> TurnedOn {
        let session = self.sign_in_with_password(EMAIL).await.expect("sign in before the set-up");
        let setup = self.begin_two_factor(&session, (Some(PASSWORD), key)).await.expect("begin");
        let secret = setup.secret_base32().to_owned();
        self.settle(&secret);
        let code = self.code_at(&secret, 0);
        let confirm = self.use_two_factor(&session, &code, Some(key));
        let confirmed = self.app.confirm_two_factor(confirm, Some(setup.setup_id())).await;
        let codes = confirmed.expect("confirm the set-up");
        self.clock.advance(STEP);
        TurnedOn { secret, recovery_codes: codes.expose().to_vec(), session }
    }

    /// Begins a set-up as `session`, with `password` as the current one.
    pub async fn begin_two_factor(
        &self,
        session: &SessionTokens,
        (password, key): (Option<&str>, &TwoFactorKey),
    ) -> Result<TwoFactorSetup, AuthError> {
        let begin = BeginTwoFactor {
            principal: self.principal(),
            access_token: session.access_token.expose(),
            current_password: password.map(|typed| Password::new(typed.to_owned())),
            directory_account: None,
            client_address: ADDRESS,
            key,
        };
        self.app.begin_two_factor(begin).await
    }

    /// A step with `code`, as `session`.
    pub fn use_two_factor<'a>(
        &self,
        session: &'a SessionTokens,
        code: &'a str,
        key: Option<&'a TwoFactorKey>,
    ) -> UseTwoFactor<'a> {
        UseTwoFactor {
            principal: self.principal(),
            access_token: session.access_token.expose(),
            code,
            client_address: ADDRESS,
            key,
        }
    }

    /// Confirms a set-up with `code` as `session`, with the servers' key, naming `setup_id` (`None`
    /// as a client that names none).
    pub async fn confirm_setup(
        &self,
        session: &SessionTokens,
        (code, setup_id): (&str, Option<&str>),
    ) -> Result<RecoveryCodes, AuthError> {
        let key = key();
        self.app.confirm_two_factor(self.use_two_factor(session, code, Some(&key)), setup_id).await
    }

    /// The code an app with `secret` shows `steps` steps from now (before it, if negative).
    pub fn code_at(&self, secret: &str, steps: i64) -> String {
        two_factor_code(secret, self.steps_from_now(steps)).unwrap()
    }

    /// Moves the clock to a time with no two equal codes near it, so a code stands for one step.
    pub fn settle(&self, secret: &str) {
        loop {
            let codes: Vec<String> = (-3..=5).map(|steps| self.code_at(secret, steps)).collect();
            let distinct: HashSet<&String> = codes.iter().collect();
            if distinct.len() == codes.len() {
                return;
            }
            self.clock.advance(STEP);
        }
    }

    /// Six digits that are none of the three codes of `secret` taken now.
    pub fn wrong_code(&self, secret: &str) -> String {
        let taken = [-1, 0, 1].map(|steps| self.code_at(secret, steps));
        let mut tries = (0..4).map(|digits| format!("{digits:06}"));
        tries.find(|code| !taken.contains(code)).unwrap()
    }

    /// The time `steps` steps from now.
    pub fn steps_from_now(&self, steps: i64) -> Timestamp {
        let now = self.clock.now();
        let offset = STEP.checked_mul(u32::try_from(steps.unsigned_abs()).unwrap()).unwrap();
        if steps < 0 { now.checked_sub(offset) } else { now.checked_add(offset) }.unwrap()
    }

    /// A sign-in with [`EMAIL`] and [`PASSWORD`] and `factor`.
    pub async fn sign_in_with_factor(
        &self,
        factor: SecondFactor<'_>,
    ) -> Result<SessionTokens, AuthError> {
        self.sign_in_typed(PASSWORD, factor).await
    }

    /// A sign-in with [`EMAIL`], `password` and `factor`.
    pub async fn sign_in_typed(
        &self,
        password: &str,
        second_factor: SecondFactor<'_>,
    ) -> Result<SessionTokens, AuthError> {
        let password = Password::new(password.to_owned());
        let sign_in = SignIn { email: EMAIL, password, client_address: ADDRESS, second_factor };
        self.app.sign_in(HERE, sign_in).await
    }

    /// The user's two-factor status.
    pub async fn two_factor_status(&self) -> TwoFactorStatus {
        self.app.two_factor_status(self.principal(), Some(&key())).await.unwrap()
    }

    /// The outcomes of the tenant's sign-in attempts, oldest first.
    pub async fn outcomes(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT outcome::text FROM sign_in_attempts ORDER BY attempted_at, id")
            .fetch_all(&self.db.pool)
            .await
            .unwrap()
    }

    /// How each of the user's sessions was started and with which factor, oldest first.
    pub async fn session_factors(&self) -> Vec<(String, Option<String>)> {
        sqlx::query_as(
            "SELECT started_with::text, second_factor::text FROM user_sessions \
              WHERE tenant_id = $1 AND user_id = $2 ORDER BY id",
        )
        .bind(HERE.0)
        .bind(self.user.0)
        .fetch_all(&self.db.pool)
        .await
        .unwrap()
    }

    /// The tenant's security events, oldest first.
    pub async fn security_events(&self) -> Vec<String> {
        sqlx::query_scalar("SELECT event::text FROM security_events ORDER BY id")
            .fetch_all(&self.db.pool)
            .await
            .unwrap()
    }
}
