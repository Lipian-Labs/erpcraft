// SPDX-License-Identifier: GPL-3.0-only
// Ported from ERPNext (erpnext/setup/doctype/company/company.json,
// erpnext/setup/doctype/company/company.py),
// Copyright (c) Frappe Technologies Pvt. Ltd. and contributors, GPL-3.0.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-09.
//! Company: the core fields of ERPNext's Company DocType.
//!
//! - Named by `company_name`, as ERPNext names a company by its title.
//! - `abbr` is required and unique per tenant because `company.py` (`validate_abbr`) refuses an
//!   empty or repeated abbreviation; account and warehouse names carry it. ERPNext's default (the
//!   company name's initials) is the server's job, with the API.
//! - `abbr` is at most [`ABBR_FIELD_LENGTH`] (10) characters, the most a numbering series takes
//!   from it (`erpcraft_meta::naming`), so every company can be named by an `ABBR` series.
//!   ERPNext sets no limit; its abbreviations are a company's initials.
//! - `country` links to Country, as ERPNext's links to its Country DocType (#74).
//! - Left out until the phases that add what they point at: default accounts, warehouses,
//!   departments, the chart-of-accounts template, and the buying and selling settings.
//! - Permission rules (#61), from `company.json`: the System Manager and the Accounts Manager
//!   manage companies, the Accounts User reads them. The read-only rules of the other modules'
//!   roles (Sales, Purchase, Stock, Projects, HR) come with those modules.

use erpcraft_meta::PermissionType::{Create, Delete, Export, Read, Report, Write};
use erpcraft_meta::naming::ABBR_FIELD_LENGTH;
use erpcraft_meta::{Field, FieldKind, NamingRule, PermissionRule, RecordType};

use crate::permissions::SYSTEM_MANAGER_ROLE;

/// The Company record type, named by its company name.
pub fn company() -> RecordType {
    let naming = NamingRule::Field { field: "company_name".to_owned() };
    RecordType::standalone("company", "Company", naming)
        .plural("companies")
        .section(
            None,
            vec![
                Field::data("company_name", "Company").required().unique().in_list_view(),
                Field::new("abbr", "Abbr", FieldKind::Data { max_length: ABBR_FIELD_LENGTH })
                    .required()
                    .unique()
                    .in_list_view(),
                Field::link("country", "Country", "country").required(),
                Field::link("default_currency", "Default Currency", "currency").required(),
                Field::check("is_group", "Is Group", false),
                Field::link("parent_company", "Parent Company", "company"),
                Field::data("tax_id", "Tax ID"),
                Field::date("date_of_establishment", "Date of Establishment"),
            ],
        )
        .permission(PermissionRule::new(
            SYSTEM_MANAGER_ROLE,
            &[Read, Write, Create, Delete, Report],
        ))
        .permission(PermissionRule::new(
            "Accounts Manager",
            &[Read, Write, Create, Delete, Report, Export],
        ))
        .permission(PermissionRule::new("Accounts User", &[Read]))
}
