# Setting up ERPCraft on one server

This page sets up one ERPCraft server on a Postgres database of your own: the database, the roles, the migrations, a tenant and its first user, the server, and a first sign-in from the desktop program. The full installation manual comes later, in phase 12 ([the plan](plan.md), "Phases"); one server is allowed but not the recommended architecture ([the plan](plan.md), "Deployment and high availability").

You need Postgres 16 or later (the roles are granted `WITH SET`, which came in 16; CI tests on 18), and the three programs built from this repository: `erpcraft-admin` (the set-up program, `crates/erpcraft-admin`), `erpcraft-server` and `erpcraft-desktop`. The commands below are for Linux; on Windows the programs end in `.exe` and the paths use `\`.

`cargo build --release` in the repository's folder puts the three programs in `target/release/`. Either run them from there by path (`target/release/erpcraft-admin`), or copy them onto the `PATH`, which the commands below assume:

On Linux all three programs need OpenSSL's development files and `pkg-config` before they build (on Debian or Ubuntu, `sudo apt-get install libssl-dev pkg-config`). The desktop program needs more packages for its window; `crates/erpcraft-desktop/README.md` lists them.

```sh
cargo build --release
sudo install -m 755 target/release/erpcraft-admin target/release/erpcraft-server /usr/local/bin/
install -D -m 755 target/release/erpcraft-desktop ~/.local/bin/erpcraft-desktop
```

## One cluster for each environment

ERPCraft's two database roles, `erpcraft_owner` and `erpcraft_app`, are cluster-wide: every database of a Postgres cluster shares them. Give each environment (development, test, staging, production) a cluster of its own. Two environments on one cluster would share one owner and one application role, and the application of one could read and write the other's books (`crates/erpcraft-db/migrations/20261210100000_ledger_roles.sql`).

## Tenants together, or customers apart

One server and one database can hold many tenants. Choose by who the tenants are to each other:

| | Tenants in one database | A cluster and a server for each customer |
|---|---|---|
| Fits | Businesses under one owner, or customers who accept sharing | Customers who do not know each other, or whose contract or law asks for separation |
| What keeps them apart | The server's checks, and row-level security behind them | Different Postgres clusters, logins and servers |
| If one server or its database login is taken over | Every tenant in the database is exposed | That customer only, if nothing in the list below is shared |
| Restoring a backup | Takes every tenant back together | Takes one customer back |
| Work | One system to upgrade, back up and watch | One for each customer |

A database for each customer on one shared cluster is not a middle way: the roles above belong to the whole cluster, so one customer's login could reach another's database.

To keep a customer apart, go through this page once for each, and share none of these between customers:

- the Postgres cluster (its own data folder and port, or its own machine)
- the passwords of the two login roles, `erpcraft_runner` and `erpcraft_server`
- the server process, its system user and its environment
- the attachments' folder (`ERPCRAFT_FILES_DIR`), or the S3 bucket and its keys
- the secrets folder (`ERPCRAFT_SECRETS_DIR`)
- the backups, and the key that encrypts them

Several customers' clusters and servers can run on one machine, each server under its own system user and port. Whoever takes over the machine as its administrator then reaches all of them, so give a customer a virtual machine of their own when that matters.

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
CREATE ROLE erpcraft_runner LOGIN;
GRANT erpcraft_owner TO erpcraft_runner WITH INHERIT FALSE, SET TRUE;
ALTER DATABASE erpcraft OWNER TO erpcraft_runner;
\password erpcraft_runner
```

`\password` is `psql`'s: it asks for the new password twice without showing it and sends it hashed, so it lands neither in the `psql` history nor in the server's log, as a `PASSWORD '...'` literal could.

On Postgres 15 and later the `public` schema belongs to `pg_database_owner`, so owning the database is enough; on a schema owned by someone else, `ALTER SCHEMA public OWNER TO erpcraft_runner` in that database. This guide keeps to `public`. If the runner's search path names another schema, the migrations and their record go there, and the server's login role (step 4) must find the same schema first: `ALTER ROLE erpcraft_server IN DATABASE erpcraft SET search_path = <schema>`, then check `/readyz` as in step 8, which answers `503` when the server cannot see the migrations. `erpcraft_owner` may have no member but the runner: the migrations refuse to run otherwise. Never give the runner's password to the server, which connects as a role of its own (step 4).

`erpcraft-admin` reads the runner's URL from `ERPCRAFT_ADMIN_DATABASE_URL` and nowhere else: never from an argument, which other users of the machine can see. It never prints the URL, and no error repeats it. The URL holds the runner's password, so type it at a prompt that keeps it out of the shell history, in the shell you run steps 3 to 6 from, and only there:

```sh
read -rs ERPCRAFT_ADMIN_DATABASE_URL   # paste postgres://erpcraft_runner:<password>@localhost:5432/erpcraft
export ERPCRAFT_ADMIN_DATABASE_URL
```

A URL whose host is another machine must say its TLS mode, for example `postgres://erpcraft_runner:<password>@db.example.com:5432/erpcraft?sslmode=verify-full` (with `sslrootcert=<file>` when the server's certificate is not signed by an authority the system trusts). sqlx's default, `prefer`, falls back to plaintext when TLS is declined, which would send the runner's password in clear, so `erpcraft-admin` refuses such a URL unless its query names a mode; a weaker one (`require`, even `disable`) is yours to choose. `localhost`, a loopback address and a Unix socket need none. The check follows where the connection really goes: a `hostaddr` parameter in the URL, or a `PGHOSTADDR` variable inherited from your environment, that points at another machine needs a mode too, whatever the host says. A mode set only in `PGSSLMODE`, or written after a `#`, does not count. `erpcraft-server` applies the same rule to its own URL, `ERPCRAFT_DATABASE_URL` (step 7), and does not start on a URL that breaks it.

## 3. Run the migrations

```sh
erpcraft-admin migrate
```

It applies every migration the program holds that the database does not, each in a transaction of its own, and prints one line for each (`applied <version> <description>`). Run again, it applies nothing and says so. Two runs at once are safe: sqlx's migrator takes an advisory lock on the database first, so the second waits and then finds nothing to do. It waits 60 seconds; if the lock is still held then, it stops with exit code 1, saying another migration is running, and applies nothing. `--lock-timeout <seconds>` changes the wait (`erpcraft-admin migrate --lock-timeout 600`; `0` does not wait at all). A run that died and left its connection open holds the lock until Postgres closes that session: end it there (`pg_terminate_backend`) and run `migrate` again. A migration that was applied with other contents than the program holds stops it with the migration's version, and so does a migration in the database that the program does not know (the program is older than the database).

```sh
erpcraft-admin migrate --status
```

It lists every migration as `applied` or `pending` and changes nothing. It exits with 0 when everything is applied and 3 when something is pending, so a script can wait for it. It is the full check: every migration by version, and the contents of each applied one against the program's (a changed one shows as `modified` and fails the command). Run `migrate` before starting a server of a new version: until the newest migration the server holds is applied, the server's readiness check answers `503` (step 8).

The exit codes of every command: 0 done or nothing to do; 1 failed (standard error says why, with Postgres' hint when it gave one); 2 the arguments could not be read; 3 migrations are pending (`migrate --status` only); 4 the tenant or user exists already, nothing changed.

## 4. Create the server's login role

The server connects as a login role of its own that is a member of `erpcraft_app`. As a superuser:

```sql
CREATE ROLE erpcraft_server LOGIN;
GRANT erpcraft_app TO erpcraft_server;
\password erpcraft_server
```

Keep it plain: no `SUPERUSER`, `BYPASSRLS`, `CREATEROLE`, `CREATEDB` or `REPLICATION`, no membership of `erpcraft_owner`, owning nothing in the database. A superuser, a role with `BYPASSRLS` and the tables' owner are exempt from the row-level security that keeps tenants apart, so a server connected as one answers `/readyz` with 503 and says why in its log. A login role that can create roles could hand itself more than `erpcraft_app` has, and the migrations cannot see or police the members of `erpcraft_app` (`20261210100000_ledger_roles.sql`). If you grant it `WITH INHERIT FALSE`, set `ERPCRAFT_DATABASE_ROLE=erpcraft_app` for the server (step 7) so each connection switches to it.

## 5. Create a tenant

```sh
erpcraft-admin tenant create --name "Acme Ltd"
```

It prints `created tenant <id> Acme Ltd`. The database gives the new tenant everything else it needs in the same transaction: its ISO currencies and countries, its settings, the standard roles (System Manager and All) and the default permission rules. Its users name it at sign-in, so the name is taken exactly as typed: one with white space at either end, a control character or an invisible character such as a zero-width space is refused, and so is a name another tenant has (exit code 4). Any script is fine (`--name "Société Générale"`). Companies are made later by the tenant's users.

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

### Later: shutting a user out, and letting one back in

The same program, with the runner's URL in `ERPCRAFT_ADMIN_DATABASE_URL` again, changes a user that exists. Each command names the user as `user create` does, by the tenant's name and the email, and fails with exit code 1 and a message naming both when there is no such user.

```sh
erpcraft-admin user disable --tenant "Acme Ltd" --email ana@example.com
erpcraft-admin user enable --tenant "Acme Ltd" --email ana@example.com
erpcraft-admin user reset-password --tenant "Acme Ltd" --email ana@example.com
```

`user disable` stops the user signing in and ends every session they have open, in one transaction; the server answers their sign-in exactly as it answers a wrong password. `user enable` lets them sign in again with the password they had. `user reset-password` asks for a new password the way `user create` does (twice at the terminal without showing it, or the first line of standard input; never an argument or an environment variable), applies the same policy, and ends every session the user has open: it is the way back in for an administrator who has forgotten theirs.

Every tenant and user this program creates or changes leaves an audit row in the same transaction. No ERPCraft user is signed in when it runs, so the row names the program (`erpcraft_admin`) and the operating-system account that ran it, read from `USER`, `LOGNAME` or `USERNAME` (`unknown` when none is set). No row holds a password or its hash.

## 7. Start the server

The set-up is done, so take the runner's credentials out of the shell before anything else starts from it:

```sh
unset ERPCRAFT_ADMIN_DATABASE_URL
```

The server must never see `ERPCRAFT_ADMIN_DATABASE_URL`: a process inherits its parent's environment, and that URL lets its holder change the schema and create users. Start the server from a shell that never had it, and never put it in the server's service environment (a systemd unit's `Environment=` or `EnvironmentFile=`, a container's variables).

Run the server as a system user of its own, with a group of the same name (`--user-group` creates it whatever the system's default for new users says), and give it a folder for attachments' content that it can write and others cannot read:

```sh
sudo useradd --system --user-group --home-dir /var/lib/erpcraft --shell /usr/sbin/nologin erpcraft
sudo install -d -o erpcraft -g erpcraft -m 750 /var/lib/erpcraft /var/lib/erpcraft/files
```

Then, as that user (for example in `sudo -u erpcraft -s`), with the server's own URL typed at a prompt as in step 2:

```sh
read -rs ERPCRAFT_DATABASE_URL   # paste postgres://erpcraft_server:<password>@localhost:5432/erpcraft
export ERPCRAFT_DATABASE_URL
export ERPCRAFT_LISTEN=127.0.0.1:8080
export ERPCRAFT_FILES_DIR=/var/lib/erpcraft/files
erpcraft-server
```

`ERPCRAFT_DATABASE_URL` is required, and must name its `sslmode` when its database is on another machine, as in step 2 (the `localhost` URL above needs none); `ERPCRAFT_LISTEN` defaults to `127.0.0.1:8080`, this machine only. Without `ERPCRAFT_FILES_DIR` (or an S3 bucket, `ERPCRAFT_S3_BUCKET`) the server has nowhere to keep attachments' content and its attachment routes answer `503`. Every variable, with its default, is in `crates/erpcraft-server/README.md`, "Configuration": among them `ERPCRAFT_DATABASE_ROLE`, `ERPCRAFT_DATABASE_MAX_CONNECTIONS`, `ERPCRAFT_REQUEST_TIMEOUT_SECS` and `ERPCRAFT_LOG`. The server never runs migrations: that is step 3, and it stops on Ctrl-C or SIGTERM after the requests in flight. To serve other machines, put it behind a reverse proxy that terminates HTTPS: the desktop program takes plain `http` only to this machine.

The desktop program needs no CORS, and neither does a browser page served from the server's own address. Only when a page on another origin calls the API from a browser (a web front end served elsewhere) does the server have to allow that origin: list it in `ERPCRAFT_CORS_ORIGINS`, exactly as the browser shows it in its address bar without the path (`export ERPCRAFT_CORS_ORIGINS=https://app.example.com`; several are separated by commas). Without the variable the server sends no CORS header and browsers keep its answers from every other origin. A wildcard, `null`, a path or a default port written out (`https://app.example.com:443`) stops the server at start with `ERPCRAFT_CORS_ORIGINS is not valid`. CORS only decides what a browser lets a page read: anyone with a valid token can still call the API, from any origin, without a browser.

## 8. Check it

```sh
curl -i http://127.0.0.1:8080/healthz
curl -i http://127.0.0.1:8080/readyz
```

`/healthz` answers `200` with `"status": "ok"` while the process is up; it never touches the database. `/readyz` answers `200` with `"status": "ready"` when the database answers `SELECT 1` within the readiness timeout and the newest migration recorded as successful in `_sqlx_migrations` is at least as new as the newest one this server embeds (`crates/erpcraft-server/src/health/handlers.rs`), and `503` with the error code `UNAVAILABLE` otherwise. It compares those two versions only: not each migration, and not their contents. For the full check, run `erpcraft-admin migrate --status` (step 3). Both routes are outside `/api/v1` and need no credentials.

## 9. Sign in with the desktop program

```sh
erpcraft-desktop http://localhost:8080
```

or set `ERPCRAFT_SERVER_URL` and run it with no argument (an `https` URL for any server but this machine). Sign in with the tenant's name, the user's email and the password from step 6.

## 10. Let an agent in (optional)

The server can also serve AI agents, through the Model Context Protocol (MCP), at `/mcp`. It is off until you switch it on: add this to the server's environment in step 7 and start it again.

```sh
export ERPCRAFT_MCP=on
```

An agent signs in with a key of its own, which acts as one user: it can do what that user's roles allow, shares that user's rate limits, and its changes are recorded under that user with the key's id. A good practice is a user made for the agent, with only the roles it needs. Make the key as in step 6, with the runner's credentials (`ERPCRAFT_ADMIN_DATABASE_URL`) and never in the server's shell:

```sh
erpcraft-admin agent-key create --tenant "Acme Ltd" --email ana@example.com --label "Ana's assistant"
```

It prints the key once; only a hash is stored. Without `--allow-writes` the key may only read; add it for an agent that should create, change and delete records. The server asks for no confirmation of a write, so use an agent program that asks its user before it changes anything.

Point the agent's program at the server with the URL and two headers:

| What | Value |
|---|---|
| URL | `https://erp.example.com/mcp` (or `http://127.0.0.1:8080/mcp` on this machine) |
| `Authorization` | `Bearer kag_…`, the key |
| `x-tenant` | The tenant's name, percent-encoded: `Acme%20Ltd` |

Many programs take them as JSON, in a form like this one (the names of the keys differ from program to program):

```json
{
  "mcpServers": {
    "erpcraft": {
      "type": "http",
      "url": "https://erp.example.com/mcp",
      "headers": {
        "Authorization": "Bearer kag_...",
        "x-tenant": "Acme%20Ltd"
      }
    }
  }
}
```

The key is a password: keep it out of files others can read and out of version control, and reach any server but this machine over `https` only. The endpoint is for programs, not web pages: a request with an `Origin` header, which browsers send, is refused.

To see a tenant's keys and to shut one out at once:

```sh
erpcraft-admin agent-key list --tenant "Acme Ltd"
erpcraft-admin agent-key revoke --tenant "Acme Ltd" --id 3
```

## 11. Sign in through your organisation's directory (optional)

If your organisation has Microsoft Entra ID, or any other OpenID Connect provider, its people can sign in to ERPCraft with the account they already have. They sign in on the provider's own page in their browser, by the organisation's own rules (two-factor sign-in, for example), and ERPCraft never sees that password. Each user must already exist in ERPCraft (step 6). [The plan](plan.md), "Signing in through an organisation's directory", says how it works and why. An organisation with only an LDAP directory (Active Directory on its own domain controllers, OpenLDAP, FreeIPA, 389 Directory Server) can use that instead: see "Or connect an LDAP directory" below; linking, turning passwords off and people leaving work the same way for both.

The server needs an address browsers can reach, its public URL: `https://erp.example.com` below. Plain `http` is taken only for this machine (`http://127.0.0.1:8080`), to try it out.

If more than one server uses the database, upgrade all of them before you set a provider. A server from before this feature can't refresh a session started through a provider, and does not know that passwords may be turned off.

### Register ERPCraft at the provider

In Microsoft Entra ID (the Microsoft Entra admin center, as someone who may register applications):

1. Under "App registrations", make a new registration. Name it ERPCraft, and allow accounts in this organisational directory only (single tenant).
2. For the redirect URI choose the platform "Web" and enter `https://erp.example.com/api/v1/auth/provider/callback`: your public URL and that path, exactly.
3. From the application's overview copy two values: the Application (client) ID and the Directory (tenant) ID.
4. Under "Certificates & secrets", make a new client secret. Copy its value now, since it is shown only once; the "Secret ID" beside it is not the secret. Note the day it expires: from that day nobody can sign in this way until there is a new one.
5. Under "Token configuration", add the optional claim `email` for ID tokens. Add the optional claim `xms_edov` too, which says whether the email's domain is one its owner has verified; if the list does not offer it, add it to `optionalClaims.idToken` in the application's manifest. ERPCraft needs both to link each user once: without `xms_edov`, or for an email whose domain is not verified, it links nobody.

The issuer is `https://login.microsoftonline.com/<Directory (tenant) ID>/v2.0`. The addresses with `common` or `organizations` in that place stand for every organisation at once and can't be used.

Any other provider (Keycloak, Okta, Google Workspace, Authentik, AD FS) needs the same: a confidential web application with the authorization code flow, that redirect address, and the scopes `openid`, `email` and `profile`. Copy the client id, the client secret and the issuer, which must be written exactly as in the provider's published document (the issuer followed by `/.well-known/openid-configuration`), with or without a `/` at the end as it is there. Its ID tokens must say `email_verified: true`, or no user can be linked.

### Give the server its address and the secret

The database holds only the secret's name. The secret itself is a file of that name in a folder the server can read and others cannot:

```sh
sudo install -d -o root -g erpcraft -m 750 /etc/erpcraft /etc/erpcraft/secrets
sudo install -o root -g erpcraft -m 640 /dev/null /etc/erpcraft/secrets/entra-client-secret
sudoedit /etc/erpcraft/secrets/entra-client-secret   # paste the secret's value, and nothing else
```

Add two variables to the server's environment in step 7 and start it again:

```sh
export ERPCRAFT_PUBLIC_URL=https://erp.example.com
export ERPCRAFT_SECRETS_DIR=/etc/erpcraft/secrets
```

The file is read each time it is needed: when the secret expires, put the new one in the file and it is used at once, with no restart. With several servers, each needs both variables and the file. The server connects to the provider directly, over `https`: it ignores proxy variables such as `HTTPS_PROXY`, so its firewall must let it out to the provider.

### Name the provider for the tenant

Run these as in step 6, with the runner's credentials (`ERPCRAFT_ADMIN_DATABASE_URL`) and never in the server's shell:

```sh
erpcraft-admin sign-in-provider set --tenant "Acme Ltd" \
  --issuer "https://login.microsoftonline.com/<Directory (tenant) ID>/v2.0" \
  --client-id "<Application (client) ID>" \
  --secret-name entra-client-secret \
  --label "Acme account"
erpcraft-admin sign-in-provider show --tenant "Acme Ltd"
```

The label is what people read on the sign-in button. Nothing else changes yet: passwords still work.

### Or connect an LDAP directory

A tenant has one way to sign in besides passwords: an OpenID Connect provider as above, or an LDAP directory. With a directory there is no browser and no public URL: people type their directory user name (or their email) and directory password in ERPCraft's own sign-in form, and the server checks them against the directory. It finds the person with a read-only service account, then checks the password by signing in to the directory as them. Everything is over TLS, LDAPS or StartTLS, and the server trusts only the directory's own CA when you give it one; plain LDAP is never used.

**Upgrade first.** Every server, every `erpcraft-admin` and every desktop program must be a version that knows directories before you connect one. An older server renews a directory session without asking the directory, an older `erpcraft-admin` cannot write a provider any more, and an older desktop program offers the browser, which a directory does not use. Before going back to an older version, do this for every tenant in the database that has a directory, with the current `erpcraft-admin`: let passwords in again (`erpcraft-admin password-sign-in on`), since a directory can't be removed while they are off, then remove the directory (`erpcraft-admin sign-in-provider remove`), which ends its sessions, and see that `erpcraft-admin sign-in-provider show` says the tenant has no provider. Start an older server only once all of them are done: it serves every tenant, and would go on renewing the sessions of one that was left.

**What to know first.**

- A wrong password typed into ERPCraft counts in the directory's own lock-out too. ERPCraft limits wrong passwords per account and per address as it does for its own passwords; keep the directory's lock-out threshold (in Active Directory, the "Account lockout threshold" of the domain's password policy) higher than that, so ERPCraft usually turns a guesser away before the directory locks the real person out. ERPCraft refuses a name after 5 wrong passwords within 15 minutes, but in Active Directory one account has two names that count apart here, `ana` (the same as `EXAMPLE\ana`) and `ana@example.com`: set the threshold above 10. The time the directory counts over matters as much (in Active Directory, "Reset account lockout counter after"): the longer it is, the more wrong passwords add up there. ERPCraft counts for each tenant alone, so where several tenants use the same directory, multiply the 10 by how many of them can reach the same people. None of this stops a patient guesser: one wrong password every 14 minutes stays under ERPCraft's limit and still reaches the directory's.
- The directory checks only the password. For a second factor, people turn on two-factor sign-in in ERPCraft (step 13): it then asks for a code from their app at every directory sign-in too. With an OpenID Connect provider instead, the organisation's own two-factor rules apply at the provider.
- ERPCraft links a directory account to a user by its email (`mail`) the first time, as for a provider. Where people may change their own `mail` in the directory, someone could give their own entry a colleague's address while linking is open and be linked to that colleague's user. There, name each person's directory account when you open linking (`sign-in-link open --email ana@example.com --directory-user ana`), and never use `--all`: then no other account can be linked.

**1. A read-only service account.** In Active Directory, create an ordinary user (for example `erpcraft-reader` in a service OU), with a long random password that does not expire, member of no group but Domain Users. It needs only to read people's entries, which Domain Users may by default. In OpenLDAP, FreeIPA or 389 DS, create an entry with a password that may search and read the people below the base (FreeIPA: a system account under `cn=sysaccounts,cn=etc`). It must not be able to change anything.

Besides names, mail and the stable id, it must be able to read the attributes that say an account is closed, or an open session goes on after the account is: in OpenLDAP `pwdAccountLockedTime` and `pwdEndTime`; in 389 DS `nsAccountLock` and `accountUnlockTime`. Active Directory and FreeIPA allow what is needed by default. In 389 DS this permission on the suffix is enough:

```
aci: (targetattr = "objectClass || uid || mail || nsUniqueId || nsAccountLock || accountUnlockTime")(version 3.0; acl "ERPCraft reads people"; allow (read, search, compare) userdn="ldap:///cn=erpcraft-reader,dc=example,dc=com";)
```

`check` (step 5) says so when 389 DS or FreeIPA hides one of them, but only for the first server that works, where it looks the person up. Give the account the same permissions on every server. OpenLDAP cannot be asked, so look yourself: on each server, as the service account, read the entry of a person who is locked and one that has an end date, and see that `pwdAccountLockedTime` and `pwdEndTime` are shown. One that is missing where you know it is set is hidden from the account.

**2. Its password as a file**, in the folder of secrets, as for a client secret:

```sh
sudo install -d -o root -g erpcraft -m 750 /etc/erpcraft /etc/erpcraft/secrets
sudo install -o root -g erpcraft -m 640 /dev/null /etc/erpcraft/secrets/acme-directory
sudoedit /etc/erpcraft/secrets/acme-directory   # the service account's password, and nothing else
```

Add `export ERPCRAFT_SECRETS_DIR=/etc/erpcraft/secrets` to the server's environment (step 7) and start it again. `ERPCRAFT_PUBLIC_URL` is not needed for a directory.

**3. The directory's CA certificate**, so the server trusts the domain controllers' certificates and nothing else. In Active Directory with its own certificate authority (AD CS): on a machine of the domain, open `certlm.msc`, find the root CA under "Trusted Root Certification Authorities", "Certificates", and export it ("All Tasks", "Export") as "Base-64 encoded X.509 (.CER)"; or run `certutil -ca.cert acme-ca.cer` on the CA. In OpenLDAP or 389 DS, it is the CA file the server's TLS is set up with; in FreeIPA, `/etc/ipa/ca.crt`. Put it in the same folder:

```sh
sudo install -o root -g erpcraft -m 640 acme-ca.cer /etc/erpcraft/secrets/acme-ca
```

Without a CA file the system's certificate authorities are trusted instead, which is right only when the directory's certificates come from a public CA. The certificate's names are checked: name each server as its certificate does (`dc1.example.com`), never by address.

**4. Name the directory for the tenant.** Give at least two domain controllers, so sign-in goes on while one is down; they are tried in order. LDAPS is port 636 and the default; `--start-tls` uses port 389 with StartTLS instead.

```sh
erpcraft-admin sign-in-directory set --tenant "Acme Ltd" --kind active-directory \
  --server dc1.example.com --server dc2.example.com \
  --base-dn "OU=People,DC=example,DC=com" \
  --bind-dn "CN=erpcraft-reader,OU=Service,DC=example,DC=com" \
  --secret-name acme-directory --ca-name acme-ca \
  --label "Acme account"
```

In Active Directory people sign in with their account name (`ana`), `EXAMPLE\ana` or `ana@example.com` (their user principal name). For OpenLDAP the same with `--kind openldap`, its servers, the base where people are (`ou=people,dc=example,dc=com`) and the service account's DN; people sign in with their `uid`. `--kind freeipa` and `--kind 389ds` work as OpenLDAP does. A directory replaces any provider the tenant had, and the links to it.

**5. Try it.** `check` tries every server and says for each whether it was reached, whether its certificate was trusted, whether the service account signed in and whether the base was found, and what to change where it failed. With `--user` it also looks one person up: whether the directory has exactly one entry for that name, with a stable id and one email, whether it is disabled, expired or locked, and which user of the tenant they would sign in as: the one linked to that account, or else the one with that email if linking is open for them. Until you have opened linking (step 6) it therefore says that sign-in cannot work for them and names the command. It changes nothing, sends no password but the service account's, and exits with 1 when sign-in could not work.

It reads `ERPCRAFT_SECRETS_DIR` as the server does. Run it as an account that may read that folder: root, or your own account as a member of the `erpcraft` group (`sudo usermod -aG erpcraft <you>`, then sign in again). Don't loosen the folder's permissions for it, and keep `ERPCRAFT_ADMIN_DATABASE_URL` in that shell only, never in the server's environment:

```sh
ERPCRAFT_SECRETS_DIR=/etc/erpcraft/secrets erpcraft-admin sign-in-directory check --tenant "Acme Ltd" --user ana
```

**6. Open linking**, as below ("Link each user once"): each person's first sign-in through the directory links their directory account to their ERPCraft user when linking is open for them and the entry's `mail` is the user's email. Then turn passwords off as below.

Disabling, expiring or locking a person in the directory stops their next sign-in, and their open sessions end when the server next checks the directory, at the session's refresh. Two things a directory tells nobody but the person signing in: in FreeIPA a lock-out after wrong passwords, in 389 DS a password or account that expired by policy. They stop the next sign-in, but an open session goes on until its 12 hours are over, so to end someone's sessions there, disable the account. A change of the service account's password needs only the file changed; the next sign-in reads it.

### Link each user once

ERPCraft never takes an email alone for proof of who someone is. The first time a person signs in through the provider, their account there is linked to their ERPCraft user, and only if you have opened linking for that user and the provider's email is the user's. Open it for one user or for all, and tell them to sign in within the time given (7 days unless you say otherwise):

```sh
erpcraft-admin sign-in-link open --tenant "Acme Ltd" --email ana@example.com
erpcraft-admin sign-in-link open --tenant "Acme Ltd" --all --days 14
```

With a directory, name the person's account there too. `erpcraft-admin` looks it up, refuses if its `mail` is not the user's email, and lets that account alone be linked, whatever another entry's `mail` says. Run it with `ERPCRAFT_SECRETS_DIR` set, as for `check`:

```sh
ERPCRAFT_SECRETS_DIR=/etc/erpcraft/secrets erpcraft-admin sign-in-link open --tenant "Acme Ltd" --email ana@example.com --directory-user ana
```

From then on the person is known by their account at the provider, whatever happens to their email there. If a link is wrong, or a person has a new account, remove the link and open linking again:

```sh
erpcraft-admin sign-in-link remove --tenant "Acme Ltd" --email ana@example.com
```

Someone told that their account is not linked had linking closed, or their email at the provider (or their `mail` in the directory) is not the one their ERPCraft user has. For any other failure look in the server's log, which has the cause under the request id.

### Turn passwords off

While passwords work, someone removed from the directory can still sign in with an old ERPCraft password. Once people sign in through the provider, turn passwords off for everyone but a local administrator, who can still get in when the provider is misconfigured or down. Add that user first:

```sh
erpcraft-admin local-admin add --tenant "Acme Ltd" --email admin@example.com
erpcraft-admin local-admin list --tenant "Acme Ltd"
erpcraft-admin password-sign-in off --tenant "Acme Ltd"
```

Sign in as the local administrator with their password once, before you need to. Give that user a long password that is used nowhere else. `password-sign-in on` takes it back, and `local-admin remove` removes a local administrator, but never the last one while passwords are off.

### When someone leaves

Disabling a person in the directory stops them from signing in through the provider, and a session started that way ends after 12 hours at most. It does not stop a password: while password sign-in is on, anyone who has one can still use it, and a local administrator always can. So disable the user in ERPCraft too (step 6, "Later"), which also ends their sessions at once. If they are the last local administrator, add another first: ERPCraft refuses to disable the last one while password sign-in is off.

**API keys and agent keys are not sign-ins.** They go on working whatever the directory says, until they are revoked on their own (step 10 for agent keys) or their user is disabled in ERPCraft.

Signing out of ERPCraft does not sign the person out at the provider. To stop using the provider for a tenant, let everybody use a password again first, since a provider can't be removed while passwords are off:

```sh
erpcraft-admin password-sign-in on --tenant "Acme Ltd"
erpcraft-admin sign-in-provider remove --tenant "Acme Ltd"
```

## 12. Protect the server's database login

Postgres keeps tenants apart by the tenant the server names ([the plan](plan.md), "Tenant isolation in Postgres"). That stops a query that forgets its tenant. It does not stop someone who holds the server's own database login and runs SQL of their choosing: they can name any tenant themselves. They could then read that tenant's data, password hashes included, change its ordinary records, and add journals, users and sessions. They could not change or delete posted journals or the audit log, turn the isolation off, or become the tables' owner.

So guard that login as you would the data:

- **Keep its password in one place,** readable only by the server's system user: not in a repository, a ticket, a shared script or a backup others can read. Give no person and no reporting tool this login.
- **Keep Postgres off the public network.** Let `listen_addresses` and `pg_hba.conf` admit only the machines that run ERPCraft and its administration, with `scram-sha-256`, and with TLS (`hostssl`) when they are other machines.
- **Keep the server's machine up to date, and few people on it.** Whoever controls the server controls the login.
- **Give customers who must be strictly separate a Postgres cluster and a server each.** Tenants in one database share one login. "Tenants together, or customers apart", at the top of this page, says when and how.

If the login may have leaked, stop the servers, change its password (`\password erpcraft_server`) and end its open connections, as a superuser:

```sql
SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE usename = 'erpcraft_server';
```

Then treat every tenant in that database as read: look for users, roles, sessions, keys and journals nobody recognises, revoke what should not be there, and have users choose new passwords before you start the servers again.

## 13. Turn on two-factor sign-in (optional)

People can protect their account with a code from an authenticator app on top of their password: any app that takes TOTP codes (RFC 6238), such as Microsoft Authenticator, Google Authenticator, Aegis or a password manager that keeps codes. Each person turns it on for themself; from then on their password, or their directory password (step 11), signs them in only with a code from the app or one of ten recovery codes, which they are shown once. Turning it on asks for a password again, so a stolen session is not enough to lock someone out: ERPCraft's own password for someone who has one that the tenant still accepts, even if they sign in through the directory; otherwise the directory password (with the user name there); nothing for someone who has neither and signs in only through a provider. The desktop program asks for the one the server says it will check, and labels the field to match; someone asked for their directory password who signed in another way is told to sign out and sign in through the directory first. The desktop program asks for the code at sign-in: after a right password (with either sign-in button) it shows one field for the code from the app or a recovery code, then signs in. Each person turns the factor on in the desktop program, from the home screen: it asks for their password, shows a QR code to scan with the app (with a phone's camera, or a password manager's scan button on the computer), and with it the secret to type in and the `otpauth://` address to paste into an app that takes one, asks for the app's first code and then shows the recovery codes once, to copy and keep somewhere safe. Only the newest set-up can be finished: starting a second one (in another window, or on another device) replaces the first, and the first screen then says so and shows whether the factor is on or still off, so the key it showed is never left in the app by mistake. The same screen makes new recovery codes and turns the factor off, each with a code from the app or a recovery code. Other programs can do the same through the server's `/api/v1/two-factor` routes (`crates/erpcraft-server/README.md`, "Two-factor sign-in"). A tenant can require it of its administrators or of everyone ("Require it", below).

It does not cover API keys or agent keys (step 10), which are not sign-ins, nor a sign-in through an OpenID Connect provider, where the provider's own rules apply. It does not protect from someone who holds the server's database login either (step 12).

**Upgrade first.** Every server must be a version that knows two-factor sign-in before anyone turns it on, and going back to an older server afterwards leaves the people who have it on unable to sign in. A set-up somebody had open on their screen during such a step back can't be finished on the older server (it refuses the set-up's id): on an older server that knows two-factor sign-in it must be begun again, and on one from before two-factor sign-in it can't be begun at all. The desktop program sends a code from this version on; an older one can't, so someone who has the factor on can sign in only with this version of the desktop program or a newer one: update it before people turn the factor on.

### Make the key

The server derives each person's secret from a key of its own: the file `two-factor-key` in the folder of secrets. The database holds only a random salt for each person and a short fingerprint of the key, never the secret. Make the folder as in step 11 if it is not there yet, then the key, 32 random bytes written as 64 hex digits:

```sh
sudo install -d -o root -g erpcraft -m 750 /etc/erpcraft /etc/erpcraft/secrets
sudo install -o root -g erpcraft -m 640 /dev/null /etc/erpcraft/secrets/two-factor-key
openssl rand -hex 32 | sudo tee /etc/erpcraft/secrets/two-factor-key > /dev/null
```

The file must hold exactly the 64 hex digits (a line break at the end is fine). Only root may write it and only the server's group read it, as the commands above leave it; don't loosen that. Add `export ERPCRAFT_SECRETS_DIR=/etc/erpcraft/secrets` to the server's environment (step 7) if it is not there, and start the server again. The server reads the file each time it needs it, so a file put in place is used at once.

**The same file on every server.** Copy it to every server of the deployment, with the same owner and permissions. A server with no key can't set the factor up. A server with another key can, but the codes of someone who set it up there work only on servers with that same key. Either way a server without the right key refuses codes from the app (`503`); people can still sign in there with a recovery code. Where customers are kept apart, each has a key of their own, in their own folder of secrets ("Tenants together, or customers apart").

**A backup kept apart from the database's.** Keep a copy of the file somewhere safe that the database's backups don't go to: a password manager or a secrets store. Whoever has both a database backup and the key can make anyone's codes; either one alone is not enough.

**What losing or changing it means.** The key can't be made again from the database. Without it, or with a new one, no code from anyone's app works any more. Each person who had the factor on then signs in with one recovery code, turns the factor off with a second one and sets it up again (the old entry in their app is useless from then on). Someone with a single code left can sign in once but not turn the factor off, so they need an administrator, below, as does someone with none. If they are still signed in somewhere, they should turn the factor off from there with that code instead of spending it on a sign-in. Where the tenant requires the factor of them ("Require it", below), nobody can turn it off themself, whatever codes they have left: each of them needs the administrator's reset below, then sets it up again with the new key. So change the key only on purpose, when it may have leaked, and on every server at once.

### Someone who lost their app and their recovery codes

With the runner's credentials, as in step 6, and only once you are sure the request comes from that person, since this undoes their second factor:

```sh
erpcraft-admin user reset-two-factor --tenant "Acme Ltd" --email ana@example.com
```

It removes their factor and their recovery codes and ends every session they have open, in one transaction. They sign in with their password alone and can set the factor up again. A password reset (step 6) leaves the factor on.

### Require it

Each person chooses until you decide otherwise. With the runner's credentials, as in step 6, a tenant can require two-factor sign-in of its administrators (its users with the System Manager role) or of everyone, and go back to nobody, the default:

```sh
erpcraft-admin two-factor-sign-in require --tenant "Acme Ltd" --for administrators
erpcraft-admin two-factor-sign-in require --tenant "Acme Ltd" --for everyone
erpcraft-admin two-factor-sign-in require --tenant "Acme Ltd" --for nobody
erpcraft-admin sign-in-provider show --tenant "Acme Ltd"
```

`sign-in-provider show` ends with the line `two-factor-required`, also for a tenant without a provider. Each change leaves a security event naming the program and your operating-system account; setting the rule it has already changes nothing and says so. There is no way to change it from the server or the desktop program.

Someone the rule covers whose factor is off can still sign in with their password, but until they turn the factor on they can do nothing else: every request but those of the two-factor screen is refused with `SECOND_FACTOR_SETUP_REQUIRED` ("Your organisation requires two-factor sign-in. Turn it on to continue."). That holds from the next request of sessions already open, not only for the next sign-in. An open change feed is checked again within 30 seconds, then ended with the same refusal; the server does not bring it back once the factor is on, so a program that follows the feed subscribes again from where it stopped (the desktop program follows none yet). The desktop program opens the two-factor screen by itself when it is refused so, right after sign-in in place of the home screen: it says the organisation requires the factor, and Back is not offered until it is on. Once it is on, everything works again, with the same session, and Back returns to the screen they were on, which loads again. While the rule covers them they can't turn it off; making new recovery codes still works. Someone who lost their app is reset by an administrator as above and must set it up again at their next sign-in.

The rule does not cover someone who signs in only through an OpenID Connect provider (step 11), since no code is ever asked of them there, nor API keys or agent keys: a key a person made before the rule was set keeps working while their factor is off (they can make no new one until it is on), so revoke such keys first if that matters to you. Under `administrators`, someone who becomes a System Manager is covered from their next request.

**Before you set it:** make the key on every server, so people can set the factor up, and upgrade every server first: a server older than this version does not read the rule. A desktop program older than this version does not open the set-up screen by itself: tell people who still use one to open the two-factor screen from the home screen when they are refused.

## 14. Carry on a numbering series from another system (optional)

Records named by a numbering series (`SINV-.YYYY.-.#####`) take the next number of a counter kept per tenant, pattern and prefix (`SINV-2026-`). When the books move from another system, the first invoice of the year may have to carry on from where that system stopped. With the runner's credentials, as in step 6:

```sh
erpcraft-admin series list --tenant "Acme Ltd"
erpcraft-admin series set --tenant "Acme Ltd" --prefix SINV-2026- --next 1043
```

`series list` shows each counter on a line: the last number given out, the next number, the pattern and the prefix. `series set` makes the next record named from that counter get `1043`; the numbers between are skipped for good. It never sets a counter back to a number it has given out, even one whose record was deleted since, so no two documents ever share a number; setting the next number the counter gives already changes nothing and says so. A counter exists once the first record has been named from it, and only an existing counter can be set: a prefix no record has been named from yet (a new year's, say) can't be set ahead, so its first record gets 1, and the counter can be set from the second on. Where two patterns share the prefix, name the one meant with `--series`. Each set leaves an audit row naming the program and your operating-system account. There is no way to set a counter from the server or the desktop program.

## Upgrading

Stop every old server, run `erpcraft-admin migrate` with the new version, then start the new servers. An old server left running through a migration can stop working while `/readyz` still answers `200`. With the migration that brought tenant isolation (`20261227090000_tenant_isolation.sql`), for example, it refuses every sign-in. No data is lost, and the new server carries on with the same sessions.
