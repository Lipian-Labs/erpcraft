// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's own currency record type (ISO 4217), written new: the link target for every money
//! field's currency. Its `minor_units` is the scale of every amount stored in that currency.

use erpcraft_meta::{Field, FieldKind, NamingRule, RecordType};

/// ISO 4217 alphabetic codes are three letters.
const ISO_4217_CODE_LENGTH: u16 = 3;

pub fn currency() -> RecordType {
    RecordType::standalone("currency", "Currency", NamingRule::Field { field: "code".to_owned() })
        .section(
            None,
            vec![
                Field::new("code", "Code", FieldKind::Data { max_length: ISO_4217_CODE_LENGTH })
                    .required()
                    .unique()
                    .in_list_view(),
                Field::data("currency_name", "Currency Name").required().in_list_view(),
                Field::int("minor_units", "Minor Units").required(),
                Field::data("symbol", "Symbol"),
                Field::check("enabled", "Enabled", true).in_list_view(),
            ],
        )
}
