// SPDX-License-Identifier: AGPL-3.0-only
//! One run of the program: read the arguments, connect, do the command, write its result, and
//! give the exit code. `main.rs` only gathers the arguments, the database URL and the process's
//! own standard streams and terminal.

use std::ffi::OsString;
use std::path::PathBuf;

use sqlx::Connection as _;
use sqlx::postgres::PgPool;

use crate::agent_key;
use crate::cli::{Command, NewAdminUser, USAGE, UserRef, parse};
use crate::connect::{connect, options_from};
use crate::error::AdminError;
use crate::exit::Exit;
use crate::migrate::{Entry, LockWait, State, apply_within, embedded, read_status};
use crate::operator::{Admin, operator_named};
use crate::output::Output;
use crate::password::Terminal;
use crate::series;
use crate::sign_in;
use crate::tenant::{create_tenant, list_tenants};
use crate::user::{
    Switched, UserAccount, create_user, disable_user, enable_user, reset_password, reset_two_factor,
};

/// What the program was started with.
#[derive(Debug, Clone, Default)]
pub struct Invocation {
    /// The arguments after the program's name.
    pub args: Vec<OsString>,
    /// The value of `ERPCRAFT_ADMIN_DATABASE_URL`, if set.
    pub database_url: Option<OsString>,
    /// The operating-system account's name, from the environment (`operator::os_user_from`);
    /// empty when the environment names none.
    pub os_user: String,
    /// The value of `ERPCRAFT_SECRETS_DIR`, if set: `sign-in-directory check` and
    /// `sign-in-link open --directory-user` read it.
    pub secrets_dir: Option<OsString>,
}

/// Where the run writes, and where a password is typed.
pub struct Console<'io> {
    /// Results and errors.
    pub output: Output<'io>,
    /// The terminal or standard input a password comes from.
    pub terminal: &'io mut dyn Terminal,
}

/// Said after an error in the arguments.
const USAGE_ADVICE: &str = "Run `erpcraft-admin --help` for the commands.";

/// Runs the command `invocation` asks for and returns how it ended; every failure is written to
/// standard error first.
pub async fn run(invocation: Invocation, console: &mut Console<'_>) -> Exit {
    match execute(invocation, console).await {
        Ok(exit) => exit,
        Err(error) => {
            let advice = matches!(error, AdminError::Usage(_)).then_some(USAGE_ADVICE);
            // If standard error cannot be written either, the exit code is all that is left.
            let _unwritten = console.output.error(&error, advice);
            error.exit()
        }
    }
}

async fn execute(invocation: Invocation, console: &mut Console<'_>) -> Result<Exit, AdminError> {
    let command = parse(invocation.args)?;
    match command {
        Command::Help => {
            console.output.text(USAGE).map_err(AdminError::Output)?;
            Ok(Exit::Success)
        }
        Command::Version => {
            let version = format!("erpcraft-admin {}", env!("CARGO_PKG_VERSION"));
            console.output.line(&version).map_err(AdminError::Output)?;
            Ok(Exit::Success)
        }
        command => {
            let operator = operator_named(&invocation.os_user)?;
            let pool = connect(options_from(invocation.database_url)?).await?;
            let secrets_dir = invocation.secrets_dir.map(PathBuf::from);
            let admin = Admin { pool, operator, secrets_dir };
            let result = dispatch(&admin, command, console).await;
            admin.pool.close().await;
            result
        }
    }
}

async fn dispatch(
    admin: &Admin,
    command: Command,
    console: &mut Console<'_>,
) -> Result<Exit, AdminError> {
    let pool = &admin.pool;
    match command {
        Command::Help | Command::Version => Ok(Exit::Success),
        Command::Migrate { lock_wait } => migrate(pool, lock_wait, &mut console.output).await,
        Command::MigrateStatus => status(pool, &mut console.output).await,
        Command::TenantCreate { name } => {
            let tenant = create_tenant(admin, &name).await?;
            result_line(
                &mut console.output,
                &format!("created tenant {} {}", tenant.id, tenant.name),
            )
        }
        Command::TenantList => {
            for tenant in list_tenants(pool).await? {
                result_line(&mut console.output, &format!("{}\t{}", tenant.id, tenant.name))?;
            }
            Ok(Exit::Success)
        }
        Command::UserCreate(new) => {
            let user = create_user(admin, &new, &mut *console.terminal).await?;
            result_line(&mut console.output, &created_user_line(&new, user.id, &user.email))
        }
        Command::UserDisable(named) => {
            let switched = disable_user(admin, &named).await?;
            result_line(&mut console.output, &switched_line(&named, &switched, Switch::Disabled))
        }
        Command::UserEnable(named) => {
            let switched = enable_user(admin, &named).await?;
            result_line(&mut console.output, &switched_line(&named, &switched, Switch::Enabled))
        }
        Command::UserResetPassword(named) => {
            let user = reset_password(admin, &named, &mut *console.terminal).await?;
            result_line(&mut console.output, &new_password_line(&named, &user))
        }
        Command::UserResetTwoFactor(named) => {
            let reset = reset_two_factor(admin, &named).await?;
            result_line(&mut console.output, &two_factor_reset_line(&named, &reset))
        }
        Command::AgentKey(command) => agent_key::run(admin, &command, &mut console.output).await,
        Command::SignIn(command) => sign_in::run(admin, &command, &mut console.output).await,
        Command::Series(command) => series::run(admin, &command, &mut console.output).await,
    }
}

/// The line `user reset-password` ends with.
fn new_password_line(named: &UserRef, user: &UserAccount) -> String {
    let (id, email, tenant) = (user.id, &user.email, &named.tenant);
    format!(
        "set a new password for user {id} {email} in tenant {tenant}; their open sessions were \
         ended"
    )
}

/// The line `user reset-two-factor` ends with.
fn two_factor_reset_line(named: &UserRef, reset: &Switched) -> String {
    let (id, email, tenant) = (reset.user.id, &reset.user.email, &named.tenant);
    if reset.changed {
        format!(
            "turned off two-factor sign-in for user {id} {email} in tenant {tenant}; their open \
             sessions were ended"
        )
    } else {
        format!("user {id} {email} in tenant {tenant} has no two-factor sign-in; nothing changed")
    }
}

/// What `user disable` or `user enable` set out to make the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Switch {
    Disabled,
    Enabled,
}

/// The line `user disable` and `user enable` end with.
fn switched_line(named: &UserRef, switched: &Switched, wanted: Switch) -> String {
    let (id, email, tenant) = (switched.user.id, &switched.user.email, &named.tenant);
    match (wanted, switched.changed) {
        (Switch::Disabled, true) => {
            format!("disabled user {id} {email} in tenant {tenant}; their open sessions were ended")
        }
        (Switch::Disabled, false) => {
            format!("user {id} {email} in tenant {tenant} is disabled already; nothing changed")
        }
        (Switch::Enabled, true) => format!("enabled user {id} {email} in tenant {tenant}"),
        (Switch::Enabled, false) => {
            format!("user {id} {email} in tenant {tenant} is enabled already; nothing changed")
        }
    }
}

/// `migrate`: on a connection of its own, dropped after an error so the migrator's lock goes
/// with it (see `migrate/apply.rs`), waiting at most `lock_wait` for another run's lock.
async fn migrate(
    pool: &PgPool,
    lock_wait: LockWait,
    output: &mut Output<'_>,
) -> Result<Exit, AdminError> {
    let action = "taking a connection";
    let mut conn = pool.acquire().await.map_err(AdminError::database(action))?.detach();
    let applied = apply_within(&mut conn, lock_wait).await?;
    let total = embedded().len();
    for entry in &applied {
        result_line(output, &format!("applied {} {}", entry.version, entry.description))?;
    }
    let summary = if applied.is_empty() {
        format!("nothing to do: all {total} migrations are applied")
    } else {
        format!("applied {} migration(s); all {total} are applied now", applied.len())
    };
    result_line(output, &summary)?;
    conn.close().await.map_err(AdminError::database("closing the connection"))?;
    Ok(Exit::Success)
}

/// `migrate --status`: every migration and where it stands; a problem fails after the list.
async fn status(pool: &PgPool, output: &mut Output<'_>) -> Result<Exit, AdminError> {
    let mut conn = pool.acquire().await.map_err(AdminError::database("taking a connection"))?;
    let status = read_status(&mut conn).await?;
    for entry in &status.entries {
        result_line(output, &status_line(entry))?;
    }
    for version in &status.unknown {
        result_line(output, &format!("unknown  {version} (in the database, not in this program)"))?;
    }
    let pending = status.pending();
    let applied = status.entries.iter().filter(|entry| entry.state == State::Applied).count();
    result_line(output, &format!("{applied} applied, {pending} pending"))?;
    if let Some(problem) = status.problem() {
        return Err(problem);
    }
    Ok(if pending == 0 { Exit::Success } else { Exit::Pending })
}

/// One line of `migrate --status`.
fn status_line(entry: &Entry) -> String {
    let state = match entry.state {
        State::Applied => "applied",
        State::Pending => "pending",
        State::Modified => "modified",
        State::Failed => "failed",
    };
    format!("{state:<8} {} {}", entry.version, entry.description)
}

/// The line `user create` ends with.
fn created_user_line(new: &NewAdminUser, id: i64, email: &str) -> String {
    let roles = new.roles.join(", ");
    format!("created user {id} {email} in tenant {} with roles: {roles}", new.tenant)
}

/// Writes one result line; the command succeeded.
fn result_line(output: &mut Output<'_>, line: &str) -> Result<Exit, AdminError> {
    output.line(line).map_err(AdminError::Output)?;
    Ok(Exit::Success)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::password::SystemTerminal;

    /// Runs `args` with no database URL, returning the exit and both streams.
    fn run_offline(args: &[&str]) -> (Exit, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut terminal = SystemTerminal;
        let mut console =
            Console { output: Output::new(&mut out, &mut err), terminal: &mut terminal };
        let invocation = Invocation {
            args: args.iter().map(OsString::from).collect(),
            database_url: None,
            os_user: "ana".to_owned(),
            secrets_dir: None,
        };
        let runtime = tokio::runtime::Builder::new_current_thread().build().expect("a runtime");
        let exit = runtime.block_on(run(invocation, &mut console));
        (exit, String::from_utf8(out).expect("utf-8"), String::from_utf8(err).expect("utf-8"))
    }

    #[test]
    fn help_prints_the_usage_on_standard_output() {
        let (exit, out, err) = run_offline(&["--help"]);
        assert_eq!(exit, Exit::Success);
        assert_eq!(out, USAGE);
        assert_eq!(err, "");
    }

    #[test]
    fn bad_arguments_exit_with_the_usage_code_and_advice() {
        let (exit, out, err) = run_offline(&["tenant", "drop"]);
        assert_eq!(exit, Exit::Usage);
        assert_eq!(out, "");
        assert_eq!(
            err,
            format!(
                "error: unknown subcommand of `tenant`; it takes create, list\n{USAGE_ADVICE}\n"
            )
        );
    }

    #[test]
    fn a_command_without_the_database_url_names_the_variable() {
        let (exit, out, err) = run_offline(&["tenant", "list"]);
        assert_eq!(exit, Exit::Failure);
        assert_eq!(out, "");
        assert_eq!(err, "error: ERPCRAFT_ADMIN_DATABASE_URL is not set\n");
    }

    #[test]
    fn a_disable_or_an_enable_says_what_it_did_or_that_nothing_changed() {
        let named = UserRef { tenant: "Acme".to_owned(), email: " Ana@Example.com".to_owned() };
        let user = UserAccount { id: 7, email: "ana@example.com".to_owned(), tenant_id: 2 };
        let done = Switched { user: user.clone(), changed: true };
        let same = Switched { user, changed: false };
        assert_eq!(
            switched_line(&named, &done, Switch::Disabled),
            "disabled user 7 ana@example.com in tenant Acme; their open sessions were ended"
        );
        assert_eq!(
            switched_line(&named, &same, Switch::Disabled),
            "user 7 ana@example.com in tenant Acme is disabled already; nothing changed"
        );
        assert_eq!(
            switched_line(&named, &done, Switch::Enabled),
            "enabled user 7 ana@example.com in tenant Acme"
        );
        assert_eq!(
            switched_line(&named, &same, Switch::Enabled),
            "user 7 ana@example.com in tenant Acme is enabled already; nothing changed"
        );
        assert_eq!(
            new_password_line(&named, &same.user),
            "set a new password for user 7 ana@example.com in tenant Acme; their open sessions \
             were ended"
        );
    }

    #[test]
    fn status_lines_line_up() {
        let entry = Entry { version: 1, description: "old".to_owned(), state: State::Pending };
        assert_eq!(status_line(&entry), "pending  1 old");
    }
}
