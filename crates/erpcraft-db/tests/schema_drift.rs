// SPDX-License-Identifier: AGPL-3.0-only
//! Every migration applied in order ends in the tables `erpcraft-meta` generates from the current
//! record-type definitions (#75), compared in Postgres's catalogue rather than as text, so the
//! check keeps holding once a definition changes and its change arrives as an `ALTER` migration
//! (`erpcraft_meta::alter_tables`). Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod catalogue;
mod common;

use erpcraft_meta::create_tables;

use catalogue::{Catalogue, MINIMAL_TENANTS, assert_same, record_tables, run};
use common::TestDb;

/// What the migrations add by hand to the generated tables, as `(table, constraint)`: expected
/// differences, each of which must still be there (a stale entry fails the test). Privileges are
/// not compared at all (see the `catalogue` module).
const HAND_WRITTEN: [(&str, &str); 28] = [
    // 20261211090000_tenants_and_companies.sql: checks the generator can't express yet (its
    // company_country_iso went in 20261214090000_countries.sql, when country became a link).
    ("company", "company_abbr_trimmed"),
    // 20261211100000_currencies.sql: an ISO 4217 numeric code is 1 to 999.
    ("currency", "currency_numeric_code_iso"),
    // 20261213100000_users_and_sign_in.sql: the email as erpcraft-auth stores it, and the name the
    // naming rule gives.
    ("user", "user_email_lower"),
    ("user", "user_email_shape"),
    ("user", "user_name_is_email"),
    // 20261214100000_roles_and_permissions.sql: names and shapes, one row per role, user
    // permission and rule, and the contradictions a rule may not grant.
    ("role", "role_name_is_role_name"),
    ("role", "role_role_name_trimmed"),
    ("role", "role_standard_enabled"),
    ("user__roles", "user__roles_once"),
    ("user_permission", "user_permission_allow_shape"),
    ("user_permission", "user_permission_applicable_for_shape"),
    ("user_permission", "user_permission_applicability"),
    ("user_permission", "user_permission_once"),
    ("permission_rule", "permission_rule_record_type_shape"),
    ("permission_rule", "permission_rule_once"),
    ("permission_rule", "permission_rule_basic"),
    ("permission_rule", "permission_rule_cancel_needs_submit"),
    ("permission_rule", "permission_rule_submit_needs_write"),
    ("permission_rule", "permission_rule_write_needs_read"),
    // 20261215100000_attachments.sql: sizes, digests, storage keys, names, types and record
    // types, and two unique keys kept for their indexes.
    ("attachment", "attachment_file_size_not_negative"),
    ("attachment", "attachment_sha256_hex"),
    ("attachment", "attachment_storage_key_from_digest"),
    ("attachment", "attachment_file_name_safe"),
    ("attachment", "attachment_content_type_shape"),
    ("attachment", "attachment_record_type_shape"),
    ("attachment", "attachment_by_record"),
    ("attachment", "attachment_by_content"),
    // 20261212090000_tenant_settings.sql: the shape of a locale (its tenant_settings_country_iso
    // went in 20261214090000_countries.sql).
    ("tenant_settings", "tenant_settings_locale_bcp47"),
];

/// Column defaults the migrations set by hand, as `(table, column)`: the generator writes a
/// default only for a check field, so a new tenant's settings row gets its values from these.
/// Each must still be there, as for [`HAND_WRITTEN`].
const HAND_WRITTEN_DEFAULTS: [(&str, &str); 5] = [
    // 20261212090000_tenant_settings.sql
    ("tenant_settings", "time_zone"),
    ("tenant_settings", "locale"),
    ("tenant_settings", "date_format"),
    ("tenant_settings", "time_format"),
    ("tenant_settings", "first_day_of_the_week"),
];

#[tokio::test]
async fn migrations_end_in_the_tables_generated_from_the_definitions() {
    let schema = erpcraft_core::platform_schema().expect("the platform schema is accepted");
    let ddl = create_tables(&schema).expect("generate the platform tables");
    let generated_db = TestDb::empty().await;
    run(&generated_db.pool, format!("{MINIMAL_TENANTS}\n{ddl}")).await;
    let tables = record_tables(&generated_db.pool).await;
    let mut sorted = tables.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        [
            "attachment",
            "company",
            "country",
            "currency",
            "permission_rule",
            "role",
            "tenant_settings",
            "user",
            "user__roles",
            "user_permission"
        ]
    );
    let generated = Catalogue::read(&generated_db.pool, &tables).await;

    let migrated_db = TestDb::new().await;
    let mut migrated = Catalogue::read(&migrated_db.pool, &tables).await;
    for (table, constraint) in HAND_WRITTEN {
        assert!(
            migrated.remove_constraint(table, constraint),
            "the migrations no longer add {table}.{constraint}: take it off HAND_WRITTEN"
        );
    }
    for (table, column) in HAND_WRITTEN_DEFAULTS {
        assert!(
            migrated.remove_default(table, column),
            "the migrations no longer default {table}.{column}: take it off HAND_WRITTEN_DEFAULTS"
        );
    }
    assert_same(("after every migration", &migrated), ("from create_tables", &generated));

    generated_db.drop_db().await;
    migrated_db.drop_db().await;
}
