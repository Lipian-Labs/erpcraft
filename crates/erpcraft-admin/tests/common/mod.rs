// SPDX-License-Identifier: AGPL-3.0-only
//! Shared by the set-up program's Postgres tests: erpcraft-db's test helper (included
//! unchanged) for a fresh empty database per test, the database migrated by the program's own
//! `migrate`, the operator the tests run the program as, and terminals that hand over a password
//! or must not be asked for one.
//!
//! Needs `ERPCRAFT_TEST_DATABASE_URL`, as erpcraft-db's tests do: a superuser, which is one of the
//! roles the program accepts as the migration runner.
// Each test uses only part of this module.
#![allow(dead_code, unused_imports)]

#[path = "../../../erpcraft-db/tests/common/mod.rs"]
pub mod db;

use std::io;

use sqlx::Connection as _;

use erpcraft_admin::migrate::apply;
use erpcraft_admin::operator::{Admin, operator_named};
use erpcraft_admin::password::Terminal;
use sqlx::PgConnection;
use sqlx::postgres::PgPool;

pub use db::{MIGRATIONS, TestDb, unique_name};

/// The password every test user is given.
pub const PASSWORD: &str = "correct horse battery staple";

/// The operating-system account the tests run the program as: what every audit row must name.
pub const OS_USER: &str = "ana.operator";

/// The program over `pool`, run by [`OS_USER`].
pub fn as_operator(pool: &PgPool) -> Admin {
    let operator = operator_named(OS_USER).expect("an operator");
    Admin { pool: pool.clone(), operator, secrets_dir: None }
}

/// A connection of its own, out of the test database's pool (so the migrator's lock goes with it
/// when it is dropped).
pub async fn own_connection(db: &TestDb) -> PgConnection {
    db.pool.acquire().await.expect("a connection").detach()
}

/// A new empty database migrated by `erpcraft-admin migrate`'s code, under the shared migration
/// lock as every migration in erpcraft-db's tests runs.
pub async fn migrated_by_admin() -> TestDb {
    let db = TestDb::empty().await;
    let shared = MIGRATIONS.read().await;
    let mut conn = own_connection(&db).await;
    apply(&mut conn).await.expect("migrate the empty database");
    drop(shared);
    conn.close().await.expect("close");
    db
}

/// Standard input that is not a terminal and holds `line`.
pub struct Piped(pub Option<String>);

impl Piped {
    /// Standard input holding `password` and a newline.
    pub fn line(password: &str) -> Self {
        Self(Some(format!("{password}\n")))
    }
}

impl Terminal for Piped {
    fn stdin_is_terminal(&self) -> bool {
        false
    }

    fn prompt_hidden(&mut self, _prompt: &str) -> io::Result<String> {
        panic!("standard input is not a terminal: nothing is prompted")
    }

    fn read_stdin_line(&mut self) -> io::Result<Option<String>> {
        Ok(self.0.take())
    }
}

/// A terminal that must not be asked: the command fails before the password.
pub struct NotAsked;

impl Terminal for NotAsked {
    fn stdin_is_terminal(&self) -> bool {
        false
    }

    fn prompt_hidden(&mut self, _prompt: &str) -> io::Result<String> {
        panic!("the password is asked for after a refusal")
    }

    fn read_stdin_line(&mut self) -> io::Result<Option<String>> {
        panic!("the password is read after a refusal")
    }
}
