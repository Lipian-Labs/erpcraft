# erpcraft-admin

ERPCraft's set-up program (#22): runs the migrations once, as their own step, and creates tenants and their users, so ERPCraft runs on a database of your own and not only on the tests' fixtures. The server cannot do any of this: it never migrates, and its database role may read tenants but not create them. How to set up a server with it, step by step: [docs/setup.md](../../docs/setup.md).

## Commands

| Command | What it does | Exit codes |
|---|---|---|
| `erpcraft-admin migrate [--lock-timeout <seconds>]` | Applies the pending migrations (`erpcraft_db::MIGRATOR`), one line for each (`applied <version> <description>`), or says there is nothing to do; waits 60 seconds for another run's lock, or the seconds given (0 does not wait), then fails saying another migration is running | 0, 1 |
| `erpcraft-admin migrate --status` | Lists every migration as `applied` or `pending` (or `modified`, `failed`, `unknown`, which fail the command after the list); changes nothing | 0 none pending, 3 pending, 1 |
| `erpcraft-admin tenant create --name <name>` | Creates a tenant: `created tenant <id> <name>` | 0, 4 exists, 1 |
| `erpcraft-admin tenant list` | Every tenant's id and name, tab-separated, by id | 0, 1 |
| `erpcraft-admin user create --tenant <name> --email <email> --full-name <name> [--role <role>]...` | Creates a user of the tenant with the roles given (System Manager when none is) and the password asked for at the terminal | 0, 4 exists, 1 |
| `erpcraft-admin --help`, `--version` | The usage, the version | 0 |

Exit code 2 is an error in the arguments, for every command. Results go to standard output, one plain line each; errors go to standard error as `error: ...`, each cause that adds something as `caused by: ...`, and Postgres' hint as `hint: ...` when it gave one.

## How it works

- **Connection.** The Postgres URL comes from `ERPCRAFT_ADMIN_DATABASE_URL` only, never an argument (other users of the machine see arguments) and never printed; an error says the variable's name and drops the URL's parse error, which could repeat the password. The pool holds one connection, named `erpcraft-admin` in `pg_stat_activity`. TLS is asked for in the URL. When the connection would leave this machine, the URL must name its `sslmode` (`sslmode=verify-full`, or a weaker mode on purpose): sqlx's default is `prefer`, which falls back to plaintext when TLS is declined and would send the runner's password in clear. The check is erpcraft-db's `check_tls` (`src/endpoint.rs` there, where its README says how it follows sqlx-postgres 0.9.1), the same function erpcraft-server applies to `ERPCRAFT_DATABASE_URL`: a Unix socket, `localhost` and a loopback address stay here; a `hostaddr` parameter in the URL, or an inherited `PGHOSTADDR`, that points at another machine needs a mode whatever the host says; the mode counts only when named in the URL's query (never the fragment), and `PGSSLMODE` alone does not satisfy the rule. The error names what leaves the machine (the host, the `hostaddr` parameter, or `PGHOSTADDR`) and never a value.
- **The role.** It connects as the migration runner of `erpcraft-db`'s `migrations/20261210100000_ledger_roles.sql`: a superuser, or a role that owns the database and the schema the migrations run in, holds `erpcraft_owner` WITH SET TRUE, and has CREATEROLE while `erpcraft_app` does not exist yet. Before `migrate`, and before any tenant or user command, `src/privileges.rs` reads what the role holds from the catalogue (`pg_has_role`, with the `SET` privilege of Postgres 16) and refuses with the missing privilege and the statement that grants it. `migrate --status` needs only to read sqlx's table.
- **Acting as the owner.** Tenants and users are written as `erpcraft_owner`, the role that owns their tables (`src/owner.rs`): each transaction pins the search path to the current schema and switches role with `set_config('role', ..., true)`, which ends with the transaction. The application role cannot create tenants; acting as the owner keeps a superuser runner's writes to what the owner may do, and is the same for both kinds of runner. Tenant and user commands first check that the database holds every migration the program does (`NotMigrated` names how many are missing).
- **Migrations.** `migrate` runs sqlx's `Migrator::run` on a connection of its own (`src/migrate/apply.rs`). On Postgres sqlx takes `pg_advisory_lock` on a key made from the database's name before anything else and releases it after the last migration; each migration runs and is recorded in one transaction. A second run started meanwhile waits, then applies nothing. The program takes the same lock around sqlx's run (advisory locks nest within a session) so the rows it reads before and after are its own run's, and reports exactly what it applied. That first take is where the wait is bounded (`src/migrate/lock.rs`): sqlx's `pg_advisory_lock` would wait without end and without a word, also for a run that died and left its connection open, so the session's `lock_timeout` is set for that one statement and put back as it was once the lock is held (the migrations' own statements wait as before). The wait is `DEFAULT_LOCK_WAIT_SECS`, 60 seconds, or `--lock-timeout <seconds>`; when it runs out Postgres ends the statement with `55P03`, reported as `MigrationRunning` (exit 1, nothing applied). `--lock-timeout 0` does not wait: `lock_timeout = 0` would turn the timeout off, so it is Postgres's shortest, one millisecond. A wait longer than Postgres takes (about 24 days) is held to that. `migrate --status` takes no lock and refuses the option. sqlx refuses an applied migration whose checksum differs from the embedded one (`VersionMismatch`, reported as `MigrationModified` with the version) and a database holding a migration the program lacks (`VersionMissing`, `MigrationUnknown`). After an error the connection is dropped, not returned to a pool: sqlx leaves its lock held when a migration fails, and the lock ends with the session.
- **Tenants.** One row of `tenants`, inserted with `ON CONFLICT (name) DO NOTHING`: `tenants.name` is unique, so an exact duplicate is refused (exit 4) and two runs at once make one tenant. The triggers on `tenants` add the rest in the same transaction (currencies, countries, the settings row, the standard roles, the default permission rules). The name is refused rather than trimmed when it is empty, longer than 140 characters, starts or ends with white space, holds a control character, or holds one of a few invisible characters nobody could type back (the soft hyphen, the zero-width space, the word joiner, the byte-order mark, and the bidirectional marks and controls, which can also make one name display as another), because people type it at sign-in. Any script is taken (`Société Générale`, `東京`), a no-break space inside the name too, and so are the zero-width joiner and non-joiner some scripts and emoji need: the `x-tenant` header carries the name percent-encoded (erpcraft-api's `encode_tenant_name`). Names are stored and compared as typed, byte for byte, with no Unicode normalisation.
- **Users.** The email's shape, the privileges, the migrations, the tenant and the roles are checked before the password is asked for. The password is read through the `Terminal` trait (`src/password/`): twice at the terminal without echo (`rpassword`, which writes the prompt to the terminal itself, not standard output), or the first line of standard input when it is not a terminal; only the line ending is taken off. erpcraft-auth's `prepare_password` applies the server's policy and hashes it (argon2id) before the transaction, so no lock is held while argon2 runs. Then one transaction, as the owner, looks the tenant and roles up again (the role rows `FOR SHARE`, which holds off any `UPDATE` or `DELETE` of them until commit, so a role cannot be disabled between the check and the grant; `FOR KEY SHARE` would let `disabled` change), creates the user (`create_user_on`), stores the hash (`set_password_on`) and inserts the `user__roles` rows (from 1, in the order given), and commits all of it or nothing. A disabled role is refused: the permission checks drop disabled roles. `All` needs no row; every enabled user has it.
- **Output.** `src/output.rs` is the one place that writes; the writers are passed in, so tests read them. `src/run.rs` reads the arguments, connects, runs the command and formats its lines; `src/main.rs` only hands it the process's arguments, variable, standard streams and terminal.

## Files

| File | What it holds |
|---|---|
| `Cargo.toml` | The crate, its `erpcraft-admin` binary and the `postgres-tests` feature |
| `src/main.rs` | The binary: the arguments, `ERPCRAFT_ADMIN_DATABASE_URL`, the standard streams and terminal, the exit code |
| `src/lib.rs` | Crate root: the modules and re-exports |
| `src/run.rs` | One run: parse, connect, dispatch, the result lines, the exit code; `Invocation` and `Console`; tests of help, usage errors and a missing URL |
| `src/exit.rs` | `Exit`, the exit codes |
| `src/error.rs` | `AdminError`, each failure's message and exit code, and sqlx's migrator errors and erpcraft-db's TLS refusal mapped onto it |
| `src/output.rs` | `Output`: result lines on standard output, errors with their causes and Postgres' hint on standard error |
| `src/connect.rs` | `ERPCRAFT_ADMIN_DATABASE_URL` read into connection options without repeating it, under erpcraft-db's TLS check, and the pool |
| `src/privileges.rs` | `Runner`, what the connecting role holds, and `MissingPrivilege`, checked for `migrate` and for tenants and users |
| `src/owner.rs` | The set-up check (privileges and migrations) and transactions acting as `erpcraft_owner` |
| `src/cli/mod.rs` | Re-exports the command line |
| `src/cli/command.rs` | `Command`, `NewAdminUser`, `DEFAULT_ROLE` |
| `src/cli/parse.rs` | `parse` and `UsageError`: the arguments read by hand, values never repeated in errors |
| `src/cli/parse_tests.rs` | Tests of `parse` |
| `src/cli/usage.rs` | `USAGE`, the help text with the exit codes |
| `src/migrate/mod.rs` | Re-exports `migrate` and `migrate --status` |
| `src/migrate/status.rs` | `Status`: the embedded migrations against sqlx's rows (applied, pending, modified, failed, unknown) |
| `src/migrate/apply.rs` | `apply` and `apply_within`: sqlx's migrator under its advisory lock, and what this run applied |
| `src/migrate/lock.rs` | `LockWait` and `DEFAULT_LOCK_WAIT_SECS`: the migration lock taken within a set time, through the session's `lock_timeout` |
| `src/password/mod.rs` | Re-exports the password reading |
| `src/password/terminal.rs` | `Terminal`, and `SystemTerminal` over `rpassword` and standard input |
| `src/password/read.rs` | `read_new_password`: twice at a terminal or one line of standard input, with tests on a fake terminal |
| `src/tenant/mod.rs` | Re-exports the tenant commands |
| `src/tenant/name.rs` | What a tenant's name may be (any script; not empty, no white space at the ends, no control or invisible formatting characters, at most 140 characters) |
| `src/tenant/store.rs` | `create_tenant`, `list_tenants`, and the lookup by name |
| `src/user/mod.rs` | Re-exports `create_user` |
| `src/user/create.rs` | `create_user`: the checks, the password, and the one transaction |
| `src/user/roles.rs` | The tenant and roles looked up by name (role rows locked `FOR SHARE`), and the `user__roles` rows |
| `tests/common/mod.rs` | erpcraft-db's test helper (included), a database migrated by `apply`, and terminals for the tests |
| `tests/admin_postgres.rs` | Against Postgres: migrate twice and twice at once, a changed checksum, a second run giving up while the first holds the lock, a tenant and its duplicate, a user signed in with, a duplicate email, a weak password, an unknown tenant or role, migrations missing, a role short of privileges |

## Running the tests

The Postgres tests are built only with the `postgres-tests` feature and need `ERPCRAFT_TEST_DATABASE_URL`, as erpcraft-db's do (each test makes and drops its own database; one also makes and drops a throwaway login role):

```sh
ERPCRAFT_TEST_DATABASE_URL=postgres://postgres@localhost:55432/postgres cargo test -p erpcraft-admin --features postgres-tests
```

## Decisions

- **Arguments read by hand, not `clap`.** Five commands and six options. `clap` is in the lock file only through `criterion`, without its derive macros, so it would bring new crates for a few dozen lines; a hand-written parser is tested directly, and its errors repeat only known command and option names, never a typed word (a word in the wrong place could be a password). `-h` and `--help` ask for help only where a command, subcommand or option is expected; as an option's value they are the value.
- **`rpassword` for the prompt** (Apache-2.0, allowed by `deny.toml`): turning echo off needs the terminal's system calls, which `unsafe_code = "forbid"` keeps out of this crate. It is behind `Terminal`, so tests type the password themselves.
- **Duplicates refused, with their own exit code.** `tenants.name` and a tenant's user emails are unique; creating what exists changes nothing and exits with 4, so a script can tell "already there" from a failure.
- **No audit row** for tenants and users made here. The audit log takes a system actor (`audit_log.system_actor`), and writing one for set-up is left for when erpcraft-audit's shape for users is settled.
