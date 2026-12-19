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
  erpcraft-admin user reset-two-factor --tenant <name> --email <email>
      Turns off the user's two-factor sign-in, for one who lost their authenticator and their
      recovery codes; every session they have open ends. They sign in with their password alone
      and may turn it on again.
  erpcraft-admin agent-key create --tenant <name> --email <email> --label <label> [--allow-writes]
      A key for an AI agent, which acts as the user over MCP. It may only read, unless
      --allow-writes is given; that is fixed, so to change it revoke the key and make another. The
      key is printed once, on standard output, and can't be shown again.
  erpcraft-admin agent-key list --tenant <name>
      The tenant's agent keys, one a line, tab-separated: id, email, read-only or may-write, when
      it was made, active or when it was revoked, label. Never the key itself.
  erpcraft-admin agent-key revoke --tenant <name> --id <id>
      The key is refused from now on; the user's other keys and sessions are untouched.
  erpcraft-admin sign-in-provider set --tenant <name> --issuer <url> --client-id <id>
                                      --secret-name <name> [--label <label>]
      Let the tenant's users sign in through their organisation's OpenID Connect provider (for
      Microsoft Entra ID, the issuer is https://login.microsoftonline.com/<directory id>/v2.0).
      The secret name is the name the server finds the client secret by; the secret itself is
      never given here. The label is what the button says after \"Sign in with\". Another issuer
      removes every link to the old one.
  erpcraft-admin sign-in-directory set --tenant <name> --kind <kind> --server <host[:port]>...
                                       [--start-tls] --base-dn <dn> --bind-dn <dn>
                                       --secret-name <name> [--ca-name <name>] [--label <label>]
      Let the tenant's users sign in with their directory's user name and password, in place of
      any provider. The kind is active-directory, openldap, freeipa or 389ds. Each --server is
      tried in order (1 to 5; port 636, or 389 with --start-tls); name each as its certificate
      does. --bind-dn is a read-only service account; the server reads its password from the file
      named by --secret-name in ERPCRAFT_SECRETS_DIR, and the CA certificates (PEM) the servers'
      certificates must chain to from the file named by --ca-name (without it, the system's).
  erpcraft-admin sign-in-directory check --tenant <name> [--user <user name>]
      Try every server: reached, certificate trusted, service account signed in, base DN found,
      and what to change where it failed. With --user, also whether the directory has one entry
      for that user name, with a stable id and one email, not disabled, expired or locked, and
      whether a user of the tenant has that email. Reads ERPCRAFT_SECRETS_DIR as the server does
      and changes nothing; exits 1 when sign-in could not work.
  erpcraft-admin sign-in-provider show --tenant <name>
      The provider's or directory's settings; never a secret, only the names it is found by. Last,
      whom two-factor sign-in is required of, also when there is no provider.
  erpcraft-admin sign-in-provider remove --tenant <name>
      Removes the provider or directory. Refused while password sign-in is off. Every link goes
      with it.
  erpcraft-admin password-sign-in off --tenant <name>
      Only the local administrators may use a password, and everybody else's password sessions
      end. It needs a provider, and a local administrator who is enabled, has a password and is a
      System Manager; the last such one is then kept until it is on again.
  erpcraft-admin password-sign-in on --tenant <name>
  erpcraft-admin local-admin add --tenant <name> --email <email>
  erpcraft-admin local-admin remove --tenant <name> --email <email>
  erpcraft-admin local-admin list --tenant <name>
      Who may use a password while that is off, one a line, tab-separated: id, email, and ready or
      what they lack.
  erpcraft-admin sign-in-link open --tenant <name>
      (--email <email> [--directory-user <user name>] | --all) [--days <days>]
      For 7 days, or the days given (at most 90), the user's next sign-in through the provider, with
      a verified email equal to theirs, ties that account to them for good. --all opens it for every
      enabled user with no link yet. --directory-user looks that person up in the directory and
      lets their account alone be linked: use it where people may change their own mail. To tie a user to another account, remove their link first.
  erpcraft-admin sign-in-link remove --tenant <name> --email <email>
      The account no longer signs the user in, and the sessions it started end.
  erpcraft-admin two-factor-sign-in require --tenant <name> --for nobody|administrators|everyone
      Whom the tenant requires two-factor sign-in of: nobody (the default), its administrators
      (users with the System Manager role) or everyone. A person it covers whose two-factor
      sign-in is off may sign in with their password and do nothing but turn it on, and can't
      turn it off. Someone who signs in only through an OpenID Connect provider is not covered.
      `sign-in-provider show` shows it.
  erpcraft-admin series list --tenant <name>
      The tenant's numbering series counters, one a line, tab-separated: the last number given
      out, the next number (none at the largest), the series pattern, the prefix.
  erpcraft-admin series set --tenant <name> --prefix <prefix> [--series <pattern>] --next <n>
      The next record named from the counter gets <n>; the numbers between are skipped for good.
      <n> can't be a number the counter gave out already: a counter never moves back. Only a
      counter `series list` shows can be set; --series is needed when two patterns share the
      prefix. Setting the next number it gives already changes nothing.
  erpcraft-admin --help
  erpcraft-admin --version

The database URL is read from ERPCRAFT_ADMIN_DATABASE_URL, never from an argument. Its role must
be the migration runner: a superuser, or a role that owns the database and its schema and holds
erpcraft_owner WITH SET TRUE (docs/setup.md). A URL to another machine must name its sslmode
(sslmode=verify-full, or a weaker mode on purpose).

No command takes a provider's client secret or a directory's password: they are files in the
server's ERPCRAFT_SECRETS_DIR, named by --secret-name.

The password of `user create` and `user reset-password` is asked for at the terminal, twice,
without echo; when standard input is not a terminal, it is its first line. Never an argument or an
environment variable.

Every tenant and user created or changed, every agent key made or revoked, every change to how a
tenant's users sign in, and every counter set leaves an audit row or a security event in the same
transaction, naming this program and the operating-system account that ran it (USER, LOGNAME or
USERNAME).

Exit codes:
  0  done, or nothing to do
  1  failed (standard error says why)
  2  the arguments could not be read
  3  migrations are pending (`migrate --status` only)
  4  the tenant or user already exists; nothing changed
";
