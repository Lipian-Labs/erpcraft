// SPDX-License-Identifier: AGPL-3.0-only
//! A small single record type, written new: one record of settings per tenant, with a required
//! data field, a select and a link. `tests/single.rs` checks it on its own with the sample
//! currency, so the snapshots of the other samples stay as they are.

use erpcraft_meta::{Field, RecordType};

pub fn sample_settings() -> RecordType {
    RecordType::single("sample_settings", "Sample Settings").section(
        Some("Localization"),
        vec![
            Field::data("time_zone", "Time Zone").required(),
            Field::select("week_start", "Week Starts On", &["Sunday", "Monday"]).required(),
            Field::link("default_currency", "Default Currency", "currency"),
        ],
    )
}
