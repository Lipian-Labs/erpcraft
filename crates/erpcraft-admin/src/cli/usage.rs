// SPDX-License-Identifier: AGPL-3.0-only
//! The text `--help` prints.

/// The usage, printed by `--help` on standard output.
pub const USAGE: &str = "\
erpcraft-admin: sets up an ERPCraft database.

Usage:
  erpcraft-admin migrate [--lock-timeout <seconds>]
      Apply the migrations not applied yet, once (two runs at once are safe). It waits 60 seconds
      for another run to finish, or the seconds given (0: no wait; at most 2147483), then fails.
  erpcraft-admin migrate --status
      List the applied and pending migrations; change nothing.
  erpcraft-admin tenant create --name <name>
  erpcraft-admin tenant list
  erpcraft-admin user create --tenant <name> --email <email> --full-name <name> [--role <role>]...
      A user of the tenant, with the roles given (System Manager if none is).
  erpcraft-admin user disable --tenant <name> --email <email>
      The user can no longer sign in, and every session they have open ends.
  erpcraft-admin user enable --tenant <name> --email <email>
      A disabled user can sign in again, with the password they had.
  erpcraft-admin user reset-password --tenant <name> --email <email>
      A new password for the user; every session they have open ends.
  erpcraft-admin --help
  erpcraft-admin --version

The database URL is read from ERPCRAFT_ADMIN_DATABASE_URL, never from an argument. Its role must
be the migration runner: a superuser, or a role that owns the database and its schema and holds
erpcraft_owner WITH SET TRUE (docs/setup.md). A URL to another machine must name its sslmode
(sslmode=verify-full, or a weaker mode on purpose).

The password of `user create` and `user reset-password` is asked for at the terminal, twice,
without echo; when standard input is not a terminal, it is its first line. Never an argument or an
environment variable.

Every tenant and user created or changed leaves an audit row in the same transaction, naming this
program and the operating-system account that ran it (USER, LOGNAME or USERNAME).

Exit codes:
  0  done, or nothing to do
  1  failed (standard error says why)
  2  the arguments could not be read
  3  migrations are pending (`migrate --status` only)
  4  the tenant or user already exists; nothing changed
";
