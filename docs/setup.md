# Setting up ERPCraft on one server

This page sets up one ERPCraft server on a Postgres database of your own: the database, the roles, the migrations, a tenant and its first user, the server, and a first sign-in from the desktop program. The full installation manual comes later, in phase 12 ([the plan](plan.md), "Phases"); one server is allowed but not the recommended architecture ([the plan](plan.md), "Deployment and high availability").

You need Postgres 16 or later (the roles are granted `WITH SET`, which came in 16; CI tests on 18), and the three programs built from this repository: `erpcraft-admin` (the set-up program, `crates/erpcraft-admin`), `erpcraft-server` and `erpcraft-desktop` (`cargo build --release`).

## One cluster for each environment

ERPCraft's two database roles, `erpcraft_owner` and `erpcraft_app`, are cluster-wide: every database of a Postgres cluster shares them. Give each environment (development, test, staging, production) a cluster of its own. Two environments on one cluster would share one owner and one application role, and the application of one could read and write the other's books (`crates/erpcraft-db/migrations/20261210100000_ledger_roles.sql`).

## 1. Create the database

As a superuser of the cluster, for example in `psql`:

```sql
CREATE DATABASE erpcraft;
```

## 2. Choose the role that runs erpcraft-admin

`erpcraft-admin` connects as the migration runner, the role that applies the migrations. The migrations create every table as `erpcraft_owner`, take privileges on the database and its schema away from `PUBLIC`, and grant `erpcraft_app` what the server needs. `erpcraft-admin` also writes tenants and users as `erpcraft_owner`, because the application role may read tenants but never create them. So the runner must be able to act as `erpcraft_owner`, and `erpcraft-admin` checks that it can before it does anything, saying which privilege is missing and how to grant it.

The simplest runner is a superuser. A runner with less is a role that owns the database and the schema the migrations run in (`public` unless its search path says otherwise) and holds `erpcraft_owner` `WITH SET TRUE`; while `erpcraft_app` does not exist yet it needs `CREATEROLE` as well, or a superuser creates that role first. As a superuser:

```sql
CREATE ROLE erpcraft_owner NOLOGIN;
CREATE ROLE erpcraft_app NOLOGIN;
CREATE ROLE erpcraft_runner LOGIN PASSWORD 'choose one';
GRANT erpcraft_owner TO erpcraft_runner WITH INHERIT FALSE, SET TRUE;
ALTER DATABASE erpcraft OWNER TO erpcraft_runner;
```

On Postgres 15 and later the `public` schema belongs to `pg_database_owner`, so owning the database is enough; on a schema owned by someone else, `ALTER SCHEMA public OWNER TO erpcraft_runner` in that database. `erpcraft_owner` may have no member but the runner: the migrations refuse to run otherwise. Never give the runner's password to the server, which connects as a role of its own (step 4).

`erpcraft-admin` reads the runner's URL from `ERPCRAFT_ADMIN_DATABASE_URL` and nowhere else: never from an argument, which other users of the machine can see. It never prints the URL, and no error repeats it. The URL holds the password, so set the variable in a way that keeps it out of your shell history.

```sh
export ERPCRAFT_ADMIN_DATABASE_URL='postgres://erpcraft_runner:...@localhost:5432/erpcraft'
```

## 3. Run the migrations

```sh
erpcraft-admin migrate
```

It applies every migration the program holds that the database does not, each in a transaction of its own, and prints one line for each (`applied <version> <description>`). Run again, it applies nothing and says so. Two runs at once are safe: sqlx's migrator takes an advisory lock on the database first, so the second waits and then finds nothing to do. A migration that was applied with other contents than the program holds stops it with the migration's version, and so does a migration in the database that the program does not know (the program is older than the database).

```sh
erpcraft-admin migrate --status
```

It lists every migration as `applied` or `pending` and changes nothing. It exits with 0 when everything is applied and 3 when something is pending, so a script can wait for it. Run `migrate` before starting a server of a new version: until the database holds every migration the server holds, the server's readiness check answers `503` (step 8).

The exit codes of every command: 0 done or nothing to do; 1 failed (standard error says why, with Postgres' hint when it gave one); 2 the arguments could not be read; 3 migrations are pending (`migrate --status` only); 4 the tenant or user exists already, nothing changed.

## 4. Create the server's login role

The server connects as a login role of its own that is a member of `erpcraft_app`. As a superuser:

```sql
CREATE ROLE erpcraft_server LOGIN PASSWORD 'choose another';
GRANT erpcraft_app TO erpcraft_server;
```

Keep it plain: no `SUPERUSER`, `CREATEROLE`, `CREATEDB` or `REPLICATION`, no membership of `erpcraft_owner`, owning nothing in the database. A login role that can create roles could hand itself more than `erpcraft_app` has, and the migrations cannot see or police the members of `erpcraft_app` (`20261210100000_ledger_roles.sql`). If you grant it `WITH INHERIT FALSE`, set `ERPCRAFT_DATABASE_ROLE=erpcraft_app` for the server (step 7) so each connection switches to it.

## 5. Create a tenant

```sh
erpcraft-admin tenant create --name "Acme Ltd"
```

It prints `created tenant <id> Acme Ltd`. The database gives the new tenant everything else it needs in the same transaction: its ISO currencies and countries, its settings, the standard roles (System Manager and All) and the default permission rules. Its users name it at sign-in, so the name is taken exactly as typed: one with white space at either end or a control character is refused, and so is a name another tenant has (exit code 4). Companies are made later by the tenant's users.

```sh
erpcraft-admin tenant list
```

It prints each tenant's id and name, separated by a tab.

## 6. Create the first user

```sh
erpcraft-admin user create --tenant "Acme Ltd" --email ana@example.com --full-name "Ana Example"
```

It asks for the password twice at the terminal, without showing it. When standard input is not a terminal (a script piping it in from a secrets store), it reads the first line instead. It never takes the password from an argument or an environment variable. The password goes through the same policy and hashing as the server's (12 to 128 characters, argon2id). The user gets System Manager; `--role` gives other roles instead, and can be given more than once (`--role "System Manager" --role "Accounts User"`). Every role must exist in the tenant and be enabled.

Everything that can be refused without the password (the email, the tenant, the roles) is checked before it asks. The user, the password and the roles are written in one transaction, so a refusal or a failure leaves no half-made user. A user with the email already exists: exit code 4, nothing changed. Run it again for each further user.

## 7. Start the server

```sh
export ERPCRAFT_DATABASE_URL='postgres://erpcraft_server:...@localhost:5432/erpcraft'
export ERPCRAFT_LISTEN=127.0.0.1:8080
export ERPCRAFT_FILES_DIR=/var/lib/erpcraft/files
erpcraft-server
```

`ERPCRAFT_DATABASE_URL` is required; `ERPCRAFT_LISTEN` defaults to `127.0.0.1:8080`, this machine only. Without `ERPCRAFT_FILES_DIR` (or an S3 bucket, `ERPCRAFT_S3_BUCKET`) the server has nowhere to keep attachments' content and its attachment routes answer `503`. Every variable, with its default, is in `crates/erpcraft-server/README.md`, "Configuration": among them `ERPCRAFT_DATABASE_ROLE`, `ERPCRAFT_DATABASE_MAX_CONNECTIONS`, `ERPCRAFT_REQUEST_TIMEOUT_SECS` and `ERPCRAFT_LOG`. The server never runs migrations: that is step 3, and it stops on Ctrl-C or SIGTERM after the requests in flight. To serve other machines, put it behind a reverse proxy that terminates HTTPS: the desktop program takes plain `http` only to this machine.

## 8. Check it

```sh
curl -i http://127.0.0.1:8080/healthz
curl -i http://127.0.0.1:8080/readyz
```

`/healthz` answers `200` with `"status": "ok"` while the process is up; it never touches the database. `/readyz` answers `200` with `"status": "ready"` when the database answers and holds every migration this server holds, and `503` with the error code `UNAVAILABLE` otherwise. Both are outside `/api/v1` and need no credentials.

## 9. Sign in with the desktop program

```sh
erpcraft-desktop http://localhost:8080
```

or set `ERPCRAFT_SERVER_URL` and run it with no argument (an `https` URL for any server but this machine). Sign in with the tenant's name, the user's email and the password from step 6.
