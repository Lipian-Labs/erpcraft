// SPDX-License-Identifier: GPL-3.0-only
// Ported from ERPNext (erpnext/setup/doctype/company/company.json,
// erpnext/setup/doctype/company/company.py),
// Copyright (c) Frappe Technologies Pvt. Ltd. and contributors, GPL-3.0.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-09.
//! Company: a subset of ERPNext's Company DocType (its first section and the sales settings).
//! Left out for now: country (no country record type yet) and the default accounts.
//! `abbr` is unique here because `company.py` (`validate_abbr`) refuses a repeated abbreviation.

use erpcraft_meta::{Field, NamingRule, RecordType};

pub fn company() -> RecordType {
    let naming = NamingRule::Field { field: "company_name".to_owned() };
    RecordType::standalone("company", "Company", naming)
        .section(
            None,
            vec![
                Field::data("company_name", "Company").required().unique(),
                Field::data("abbr", "Abbr").required().unique(),
                Field::link("default_currency", "Default Currency", "currency")
                    .required()
                    .in_list_view(),
                Field::check("is_group", "Is Group", false).in_list_view(),
                Field::data("tax_id", "Tax ID"),
                Field::data("domain", "Domain"),
                Field::date("date_of_establishment", "Date of Establishment"),
                Field::link("parent_company", "Parent Company", "company"),
            ],
        )
        .section(
            Some("Buying & Selling Settings"),
            vec![
                Field::currency("monthly_sales_target", "Monthly Sales Target", "default_currency"),
                Field::currency("total_monthly_sales", "Total Monthly Sales", "default_currency")
                    .read_only(),
                Field::currency("credit_limit", "Credit Limit", "default_currency"),
            ],
        )
}
