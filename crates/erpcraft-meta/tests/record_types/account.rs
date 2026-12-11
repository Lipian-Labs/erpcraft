// SPDX-License-Identifier: GPL-3.0-only
// Ported from ERPNext (erpnext/accounts/doctype/account/account.json,
// erpnext/accounts/doctype/account/account.py),
// Copyright (c) Frappe Technologies Pvt. Ltd. and contributors, GPL-3.0.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-09.
//! Account: a subset of ERPNext's Account DocType. Named by the module's code, as `account.py`
//! (`autoname`) builds the name from the number, the account name and the company's abbreviation.
//! Left out for now: report type, tax rate, account category and the nested-set columns.
//! `parent_account` is optional here: ERPNext marks it required but lets root accounts skip it.

use erpcraft_meta::{Field, NamingRule, RecordType};

const ACCOUNT_TYPES: [&str; 32] = [
    "Accumulated Depreciation",
    "Asset Received But Not Billed",
    "Bank",
    "Cash",
    "Chargeable",
    "Capital Work in Progress",
    "Cost of Goods Sold",
    "Current Asset",
    "Current Liability",
    "Depreciation",
    "Direct Expense",
    "Direct Income",
    "Equity",
    "Expense Account",
    "Expenses Included In Asset Valuation",
    "Expenses Included In Valuation",
    "Fixed Asset",
    "Income Account",
    "Indirect Expense",
    "Indirect Income",
    "Liability",
    "Payable",
    "Receivable",
    "Round Off",
    "Round Off for Opening",
    "Stock",
    "Stock Adjustment",
    "Stock Received But Not Billed",
    "Stock Delivered But Not Billed",
    "Service Received But Not Billed",
    "Tax",
    "Temporary",
];

pub fn account() -> RecordType {
    RecordType::standalone("account", "Account", NamingRule::Custom).section(
        None,
        vec![
            Field::check("disabled", "Disable", false),
            Field::data("account_name", "Account Name").required().in_list_view(),
            Field::data("account_number", "Account Number").in_list_view(),
            Field::check("is_group", "Is Group", false),
            Field::link("company", "Company", "company").required(),
            Field::select(
                "root_type",
                "Root Type",
                &["Asset", "Liability", "Income", "Expense", "Equity"],
            )
            .read_only(),
            Field::link("account_currency", "Currency", "currency"),
            Field::link("parent_account", "Parent Account", "account"),
            Field::select("account_type", "Account Type", &ACCOUNT_TYPES),
            Field::select("freeze_account", "Frozen", &["No", "Yes"]),
            Field::select("balance_must_be", "Balance must be", &["Debit", "Credit"]),
        ],
    )
}
