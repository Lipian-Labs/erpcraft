// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/geo/doctype/country/country.json,
// frappe/geo/doctype/country/country.py),
// Copyright (c) 2022, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Country (ISO 3166-1): the link target of Company's and the tenant settings' `country` (#74).
//! Every tenant has one record per officially assigned ISO 3166-1 code, made by the database from
//! [`crate::countries::COUNTRIES`] (`20261214090000_countries.sql`).
//!
//! The fields are those of Frappe's Country DocType, which ERPNext links to:
//!
//! - Named by `country_name`, as Frappe names a country, and filled with ISO's English short name.
//! - `code` is the ISO 3166-1 alpha-2 code, required and unique per tenant. Frappe's
//!   `Country.validate` refuses a code `pycountry` does not know; here the database fills the
//!   codes and the application role may not change them, and
//!   [`crate::tenant_settings::CountryCode`] checks a typed code against the same list.
//! - `date_format` and `time_format` are Select fields with the tenant settings' options
//!   ([`DateFormat`], [`TimeFormat`]), where Frappe has free Data fields. They start empty: ISO
//!   3166-1 gives no formats, and Frappe's own data gives a date format for few countries and
//!   `dd-mm-yyyy` for the rest, which is wrong for many.
//! - Frappe's `time_zones` (a Text of zone names, one per line) is left out: a list in one text
//!   column can't be checked as a [`crate::tenant_settings::TimeZone`] each, and nothing reads it
//!   yet.

use erpcraft_meta::{Field, FieldKind, NamingRule, RecordType};

use crate::countries::ALPHA_2_LENGTH;
use crate::tenant_settings::{DateFormat, SelectOption, TimeFormat};

/// The Country record type, named by its country name.
pub fn country() -> RecordType {
    let naming = NamingRule::Field { field: "country_name".to_owned() };
    RecordType::standalone("country", "Country", naming).plural("countries").section(
        None,
        vec![
            Field::data("country_name", "Country Name").required().unique().in_list_view(),
            Field::new("code", "Code", FieldKind::Data { max_length: ALPHA_2_LENGTH })
                .required()
                .unique()
                .in_list_view(),
            Field::select("date_format", "Date Format", &DateFormat::options()).in_list_view(),
            Field::select("time_format", "Time Format", &TimeFormat::options()).in_list_view(),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(field: &str) -> FieldKind {
        match country().field(field) {
            Some(field) => field.kind.clone(),
            None => panic!("country has no field {field}"),
        }
    }

    #[test]
    fn should_hold_a_two_letter_code() {
        assert_eq!(kind("code"), FieldKind::Data { max_length: ALPHA_2_LENGTH });
    }

    #[test]
    fn should_take_its_format_options_from_the_tenant_settings_enums() {
        let options = |values: Vec<&str>| FieldKind::Select {
            options: values.into_iter().map(str::to_owned).collect(),
        };
        assert_eq!(kind("date_format"), options(DateFormat::options()));
        assert_eq!(kind("time_format"), options(TimeFormat::options()));
    }
}
