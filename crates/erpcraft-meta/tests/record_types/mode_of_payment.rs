// SPDX-License-Identifier: GPL-3.0-only
// Ported from ERPNext (erpnext/accounts/doctype/mode_of_payment/mode_of_payment.json,
// erpnext/accounts/doctype/mode_of_payment_account/mode_of_payment_account.json),
// Copyright (c) Frappe Technologies Pvt. Ltd. and contributors, GPL-3.0.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-09.
//! Mode of Payment and its child rows (the default account per company): ERPNext's two DocTypes,
//! all fields.

use erpcraft_meta::{Field, NamingRule, RecordType};

pub fn mode_of_payment() -> RecordType {
    let naming = NamingRule::Field { field: "mode_of_payment".to_owned() };
    RecordType::standalone("mode_of_payment", "Mode of Payment", naming)
        .plural("modes_of_payment")
        .section(
            None,
            vec![
                Field::data("mode_of_payment", "Mode of Payment")
                    .required()
                    .unique()
                    .in_list_view(),
                Field::check("enabled", "Enabled", true),
                Field::select("type", "Type", &["Cash", "Bank", "General", "Phone"]),
                Field::table("accounts", "Accounts", "mode_of_payment_account"),
            ],
        )
}

pub fn mode_of_payment_account() -> RecordType {
    RecordType::child("mode_of_payment_account", "Mode of Payment Account").section(
        None,
        vec![
            Field::link("company", "Company", "company").in_list_view(),
            Field::link("default_account", "Default Account", "account").in_list_view(),
        ],
    )
}
