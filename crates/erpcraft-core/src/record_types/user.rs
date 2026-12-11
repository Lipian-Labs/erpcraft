// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/user/user.json,
// frappe/core/doctype/user/user.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! User: the core fields of Frappe's User DocType, one record per person who signs in to a tenant.
//!
//! - Named by `email`, as Frappe names a user by the email address (`autoname`), stored trimmed
//!   and lower-cased (`user.py` strips and lower-cases it before naming). The database refuses an
//!   email that is not lower-case or not shaped like an address
//!   (`20261213100000_users_and_sign_in.sql`); `erpcraft-auth` normalises what is typed.
//! - `full_name` is required: Frappe requires `first_name` and builds `full_name` from the first,
//!   middle and last names; ERPCraft keeps the one field people see.
//! - `enabled` defaults to true, as in Frappe. Disabling a user revokes their sessions
//!   (`erpcraft-auth`, as Frappe's `check_enable_disable` clears them).
//! - `language` and `time_zone` are optional, as in Frappe, where an empty value means the
//!   site's setting; here it means the tenant's. Frappe links `language` to its Language DocType;
//!   until tenant settings bring their `Locale` and `TimeZone` types (#92), both are text whose
//!   shape `erpcraft-auth` checks.
//! - `user_type` replaces Frappe's link to User Type ("System User", "Website User") with a
//!   select of `Staff` and `Portal`; Frappe's default is "System User", so `erpcraft-auth` gives a
//!   new user `Staff`. Portal users come with Phase 10.
//! - Passwords are never a field: they live in a table of their own that a query on users cannot
//!   reach (`user_passwords`). Tokens and API keys likewise live in erpcraft-auth's own tables, so
//!   no field of User is marked `sensitive`.
//! - `email` and `full_name` are marked `personal`: they say who the person is, so the audit log
//!   records that they changed but never their values (#62). The name is the email, so the audit
//!   log keeps no record name for a user either.
//! - `roles` holds the user's roles, rows of the Has Role child record type, as Frappe's `roles`
//!   table field does (#61). Rules: the System Manager manages users, as Frappe's `user.json`
//!   gives it.

use erpcraft_meta::PermissionType::{Create, Delete, Export, Read, Report, Write};
use erpcraft_meta::{Field, NamingRule, PermissionRule, RecordType};

use crate::permissions::SYSTEM_MANAGER_ROLE;

/// The values of `user_type`, in display order.
pub const USER_TYPES: [&str; 2] = ["Staff", "Portal"];

/// The User record type, named by its email address.
pub fn user() -> RecordType {
    let naming = NamingRule::Field { field: "email".to_owned() };
    RecordType::standalone("user", "User", naming)
        .section(
            None,
            vec![
                Field::data("email", "Email").required().unique().in_list_view().personal(),
                Field::data("full_name", "Full Name").required().in_list_view().personal(),
                Field::check("enabled", "Enabled", true).in_list_view(),
                Field::data("language", "Language"),
                Field::data("time_zone", "Time Zone"),
                Field::select("user_type", "User Type", &USER_TYPES).required(),
            ],
        )
        .section(Some("Roles"), vec![Field::table("roles", "Roles", "has_role")])
        .permission(PermissionRule::new(
            SYSTEM_MANAGER_ROLE,
            &[Read, Write, Create, Delete, Report, Export],
        ))
}
