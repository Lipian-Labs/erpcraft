// SPDX-License-Identifier: AGPL-3.0-only
//! Currency (ISO 4217), written new: the link target of every money field's currency. Its
//! `minor_units` is the scale of every amount stored in that currency, and its `numeric_code` is
//! what the ledger's postings carry (`Posting::currency`, 840 for USD). Filling the table from the
//! ledger kernel's ISO 4217 list, and parsing and formatting money, come with #59.
//!
//! Permission rules (#61): every signed-in user reads currencies (`All`), and the System
//! Manager may also change, report on and export them. Nobody is given create or delete: the
//! currencies are ISO's, and the application role may not insert or delete them.

use erpcraft_meta::PermissionType::{Export, Read, Report, Write};
use erpcraft_meta::{Field, FieldKind, NamingRule, PermissionRule, RecordType};

use crate::permissions::{ALL_ROLE, SYSTEM_MANAGER_ROLE};

/// ISO 4217 alphabetic codes are three letters.
const ISO_4217_CODE_LENGTH: u16 = 3;

/// The Currency record type, named by its ISO 4217 code.
pub fn currency() -> RecordType {
    RecordType::standalone("currency", "Currency", NamingRule::Field { field: "code".to_owned() })
        .plural("currencies")
        .section(
            None,
            vec![
                Field::new("code", "Code", FieldKind::Data { max_length: ISO_4217_CODE_LENGTH })
                    .required()
                    .unique()
                    .in_list_view(),
                Field::int("numeric_code", "Numeric Code").required().unique(),
                Field::data("currency_name", "Currency Name").required().in_list_view(),
                Field::int("minor_units", "Minor Units").required(),
                Field::data("symbol", "Symbol"),
                Field::check("enabled", "Enabled", true).in_list_view(),
            ],
        )
        .permission(PermissionRule::new(SYSTEM_MANAGER_ROLE, &[Read, Write, Report, Export]))
        .permission(PermissionRule::new(ALL_ROLE, &[Read]))
}
