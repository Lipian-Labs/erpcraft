// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's core: the platform's record types, and later the validation, numbering and
//! permission logic built on the ledger kernel (`docs/plan.md`, "Architecture").
//!
//! - [`platform_schema`] is the checked set of platform record types. `erpcraft-db` holds the
//!   migrations generated from it, and its `schema_drift` test checks in Postgres's catalogue
//!   that they end in the tables generated from the current definitions.
//! - [`money`] writes and reads amounts as text, with bounded Kani proofs whose limits its
//!   module documentation states.
//! - [`permissions`] decides whether a user may do something to a record, and which rows of a
//!   list they may read (#61).
//! - [`audit`] works out what an operation changed in a record, for the audit log (#62).
//! - [`tenant_settings`](mod@tenant_settings) validates a tenant's settings (time zone, locale,
//!   formats, country and currency) before they reach the `tenant_settings` record type.
//! - [`countries`] holds the ISO 3166-1 countries every tenant's `country` rows are filled from.
//! - [`naming`] is numbering series (`SINV-.YYYY.-.#####`): the pattern, writing a name and
//!   reading it back. It lives in `erpcraft-meta`, which checks every series pattern when a record
//!   type is defined and cannot depend on this crate, and is re-exported here for the modules.

pub mod audit;
pub mod countries;
pub mod money;
pub mod permissions;
mod record_types;
pub mod tenant_settings;

pub use erpcraft_meta::naming;
pub use record_types::{
    USER_TYPES, attachment, company, country, currency, default_company_abbr, has_role,
    permission_rule, platform_schema, role, tenant_settings, user, user_permission,
};
