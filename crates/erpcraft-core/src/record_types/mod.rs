// SPDX-License-Identifier: AGPL-3.0-only
//! The platform's record types, one file each, and the schema they form together.

mod attachment;
mod company;
mod company_abbr;
mod country;
mod currency;
mod permission_rule;
mod role;
mod tenant_settings;
mod user;
mod user_permission;

use erpcraft_meta::{MetaError, Schema};

pub use attachment::attachment;
pub use company::company;
pub use company_abbr::default_company_abbr;
pub use country::country;
pub use currency::currency;
pub use permission_rule::permission_rule;
pub use role::{has_role, role};
pub use tenant_settings::tenant_settings;
pub use user::{USER_TYPES, user};
pub use user_permission::user_permission;

/// Every platform record type, checked against each other, in the order the DDL creates them.
///
/// # Errors
/// [`MetaError`] if a definition is refused; a test keeps that from reaching `develop`.
pub fn platform_schema() -> Result<Schema, MetaError> {
    Schema::new(vec![
        currency(),
        country(),
        company(),
        tenant_settings(),
        role(),
        has_role(),
        user(),
        user_permission(),
        permission_rule(),
        attachment(),
    ])
}
