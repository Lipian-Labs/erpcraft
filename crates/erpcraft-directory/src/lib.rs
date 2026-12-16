// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through an organisation's LDAP directory (#103): Active Directory first, then
//! OpenLDAP, FreeIPA and 389 Directory Server. The protocol and nothing else: no database, no
//! routes and no session. `erpcraft-server` calls this crate between `erpcraft-auth`'s record of
//! a sign-in begun and the session it makes, and `erpcraft-admin` calls [`DirectoryClient::check`].
//!
//! - [`DirectoryClient::sign_in`] finds the person with a read-only service account, checks the
//!   password by binding as their entry on a connection of its own, and gives the entry's stable
//!   id and email ([`DirectoryAccount`]).
//! - [`DirectoryClient::account_state`] says, at a refresh, whether the account was closed since.
//!
//! Encrypted only: LDAPS, or StartTLS before anything else is sent. There is no setting for a
//! plain connection or for skipping the certificate check. Referrals are never followed. Errors
//! never hold a password, the name typed, a person's DN or an id ([`DirectoryError`]).
//!
//! The rules are pure and apart from the network, each in a small module: the filters and their
//! escaping (`filter`), the stable id (`id`), the account's state (`state`), what a result code
//! means (`code`), the servers' addresses (`server`) and the times (`time`).

mod account;
mod attempt;
mod check;
mod client;
mod code;
mod connection;
mod entry;
mod error;
mod filter;
mod id;
mod kind;
mod rights;
mod server;
mod settings;
mod state;
mod time;
mod tls;

pub use account::{AccountState, DirectoryAccount, Ended};
pub use check::{CheckReport, ServerCheck, UserCheck, UserLookup};
pub use client::{DirectoryClient, Limits, is_user_name};
pub use error::{DirectoryError, Failures, Problem, Refusal, ServerFailure, Step};
pub use kind::{DirectoryKind, Security};
pub use settings::{Access, Credentials, Directory};
pub use state::StateAnswer;
pub use time::{Clock, UnixTime};
