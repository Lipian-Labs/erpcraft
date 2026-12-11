// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/system_settings/system_settings.json),
// Copyright (c) 2016-2021 Frappe Technologies Pvt. Ltd., MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Tenant Settings: a tenant's time zone, locale, date and time formats, first day of the week,
//! default country and default currency. One record per tenant (a single record type), as Frappe
//! keeps one System Settings per site.
//!
//! Which settings exist, their option lists and their defaults come from System Settings'
//! localization and date-format fields; its storage (Frappe's `tabSingles`, one row per field) does
//! not. Changed on the way:
//!
//! - `locale` replaces Frappe's `language` (a link to its Language DocType): a BCP 47 tag
//!   ([`crate::tenant_settings::Locale`]), from which the number format is derived. So Frappe's
//!   `number_format`, `float_precision`, `currency_precision` and
//!   `use_number_format_from_currency` are left out: the locale gives the separators, and every
//!   currency's own minor units give the precision of money.
//! - `time_zone` is an IANA name checked against the IANA database
//!   ([`crate::tenant_settings::TimeZone`]); Frappe fills a select from `pytz` at run time.
//! - The option lists are written once, as the enums in [`crate::tenant_settings`], and the Select
//!   options are built from them.
//! - `date_format`, `time_format` and `first_day_of_the_week` are required with defaults (Frappe
//!   leaves `first_day_of_the_week` optional with a default, and gives `date_format` no default
//!   but asks for it in the setup wizard); the defaults are the database's column defaults
//!   (`20261212090000_tenant_settings.sql`), since a new tenant's record is made for it.
//! - `country` links to one of the tenant's own countries (#74), as on Company, and Frappe's
//!   `currency` is `default_currency` here, a link to one of the tenant's own currencies.
//! - A System Manager reads and changes it, as System Settings' own rule allows. Every signed-in
//!   user reads it (the All role), because every screen formats dates, times and numbers with it;
//!   Frappe sends those values to every client when it starts instead.
//! - Everything else in System Settings (security, login, backups, email, the application name)
//!   is left out: it is not a tenant's localization.

use erpcraft_meta::PermissionType::{Read, Write};
use erpcraft_meta::{Field, FieldKind, PermissionRule, RecordType};

use crate::permissions::{ALL_ROLE, SYSTEM_MANAGER_ROLE};

use crate::tenant_settings::{
    DateFormat, FirstDayOfWeek, MAX_LOCALE_LENGTH, SelectOption, TimeFormat,
};

/// The Tenant Settings record type: one record per tenant.
pub fn tenant_settings() -> RecordType {
    RecordType::single("tenant_settings", "Tenant Settings")
        .section(
            Some("Localization"),
            vec![
                Field::link("country", "Country", "country"),
                Field::new("locale", "Locale", FieldKind::Data { max_length: MAX_LOCALE_LENGTH })
                    .required(),
                Field::data("time_zone", "Time Zone").required(),
                Field::link("default_currency", "Default Currency", "currency"),
            ],
        )
        .section(
            Some("Date and Time Format"),
            vec![
                Field::select("date_format", "Date Format", &DateFormat::options()).required(),
                Field::select("time_format", "Time Format", &TimeFormat::options()).required(),
                Field::select(
                    "first_day_of_the_week",
                    "First Day of the Week",
                    &FirstDayOfWeek::options(),
                )
                .required(),
            ],
        )
        .permission(PermissionRule::new(SYSTEM_MANAGER_ROLE, &[Read, Write]))
        .permission(PermissionRule::new(ALL_ROLE, &[Read]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(field: &str) -> Vec<String> {
        match tenant_settings().field(field).map(|field| &field.kind) {
            Some(FieldKind::Select { options }) => options.clone(),
            other => panic!("{field} is not a select field: {other:?}"),
        }
    }

    #[test]
    fn should_take_its_select_options_from_the_enums() {
        assert_eq!(options("date_format"), DateFormat::options());
        assert_eq!(options("time_format"), TimeFormat::options());
        assert_eq!(options("first_day_of_the_week"), FirstDayOfWeek::options());
    }

    #[test]
    fn should_be_a_single_record_type() {
        assert!(tenant_settings().is_single());
    }

    #[test]
    fn should_size_the_columns_for_their_values() {
        let width = |name: &str| match tenant_settings().field(name).map(|field| &field.kind) {
            Some(FieldKind::Data { max_length }) => *max_length,
            other => panic!("{name} is not a data field: {other:?}"),
        };
        assert_eq!(width("locale"), MAX_LOCALE_LENGTH);
    }

    #[test]
    fn should_link_the_default_country_and_currency_within_the_tenant() {
        for (field, target) in [("country", "country"), ("default_currency", "currency")] {
            let kind = tenant_settings().field(field).map(|field| field.kind.clone());
            assert_eq!(kind, Some(FieldKind::Link { target: target.to_owned() }), "{field}");
        }
    }
}
