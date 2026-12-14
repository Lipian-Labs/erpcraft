// SPDX-License-Identifier: AGPL-3.0-only
//! `tenant create` and `tenant list`.

mod name;
mod store;

pub use name::{MAX_TENANT_NAME_CHARS, check_tenant_name};
pub(crate) use store::find_tenant;
pub use store::{Tenant, create_tenant, list_tenants};
