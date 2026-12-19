// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's record-type engine (prototype).
//!
//! A record type (a company, an account, a mode of payment) is described once as data: its fields,
//! their types and flags, and how its records are named. [`Schema::new`] checks a set of record
//! types against each other, and the generators turn a checked schema into:
//!
//! - Postgres DDL ([`create_tables`]): one table per record type, one table per child-table field,
//!   with keys, checks, foreign keys, each table's row-level security policy and, on a table
//!   whose records take attachments, the trigger that deletes them with the record, and the
//!   migration from one version of a schema to the next ([`alter_tables`]);
//! - a description of the REST routes ([`routes`]) the server will expose;
//! - generic list and form view descriptions ([`list_view`], [`form_view`]) for the desktop UI;
//! - the default permission rules each record type declares ([`default_permissions`]), which the
//!   platform seeds for every tenant.
//!
//! [`naming`] parses numbering series patterns, writes names with them and reads names back.
//!
//! Every generator is a pure function. See `docs/plan.md`, "Architecture".

mod alter;
mod attachments;
mod ddl;
mod definition;
mod error;
mod ident;
pub mod naming;
mod permissions;
mod record_idents;
mod routes;
mod schema;
mod single;
mod views;

pub use alter::{AlterOptions, DataLoss, Fill, FillValue, Literal, Rename, alter_tables};
pub use attachments::{ATTACHMENT_DELETE_TRIGGER, ATTACHMENT_RECORD_TYPE};
pub use ddl::{CURRENT_TENANT_FUNCTION, ISOLATION_POLICY, TENANTS_TABLE, create_tables};
pub use definition::{
    DEFAULT_DATA_LENGTH, Field, FieldKind, NamingRule, RecordKind, RecordType, Section,
};
pub use error::MetaError;
pub use ident::{MAX_IDENTIFIER_LENGTH, SqlIdent};
pub use permissions::{
    DefaultPermission, LinkColumn, PermissionRule, PermissionSet, PermissionType,
    default_permissions, default_roles, permission_rule_problem,
};
pub use routes::{API_PREFIX, HttpMethod, ItemKey, LinkField, Operation, Route, RouteSet, routes};
pub use schema::Schema;
pub use views::{FormField, FormSection, FormView, ListColumn, ListView, form_view, list_view};
