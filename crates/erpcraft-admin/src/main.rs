// SPDX-License-Identifier: AGPL-3.0-only
//! `erpcraft-admin`: gathers the arguments, `ERPCRAFT_ADMIN_DATABASE_URL`,
//! `ERPCRAFT_SECRETS_DIR`, the name of the operating-system account from the environment, the
//! standard streams and the terminal, runs the command (the library's `run`) and exits with its
//! code.

use std::process::ExitCode;

use erpcraft_admin::connect::DATABASE_URL_VAR;
use erpcraft_admin::operator::{SECRETS_DIR_VAR, os_user_from};
use erpcraft_admin::output::Output;
use erpcraft_admin::password::SystemTerminal;
use erpcraft_admin::{Console, Invocation, run};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let invocation = Invocation {
        args: std::env::args_os().skip(1).collect(),
        database_url: std::env::var_os(DATABASE_URL_VAR),
        os_user: os_user_from(std::env::var_os),
        secrets_dir: std::env::var_os(SECRETS_DIR_VAR),
    };
    let (stdout, stderr) = (std::io::stdout(), std::io::stderr());
    let (mut out, mut err) = (stdout.lock(), stderr.lock());
    let mut terminal = SystemTerminal;
    let mut console = Console { output: Output::new(&mut out, &mut err), terminal: &mut terminal };
    ExitCode::from(run(invocation, &mut console).await.code())
}
