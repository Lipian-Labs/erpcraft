// SPDX-License-Identifier: AGPL-3.0-only
//! The ISO countries the database gives every tenant (`20261214090000_countries.sql`) are
//! exactly erpcraft-core's `COUNTRIES`: one source of truth.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helper too.
#![cfg(test)]

use erpcraft_core::countries::COUNTRIES;

const MIGRATION: &str = include_str!("../../erpcraft-db/migrations/20261214090000_countries.sql");
const BEGIN: &str = "-- BEGIN generated from erpcraft_core::countries::COUNTRIES\n";
const END: &str = "-- END generated\n";

/// The `(code, name)` of each `VALUES` row between the markers, quotes undone.
fn migration_rows() -> Vec<(String, String)> {
    let (_, rest) = MIGRATION.split_once(BEGIN).expect("the begin marker");
    let (generated, _) = rest.split_once(END).expect("the end marker");
    generated
        .lines()
        .filter_map(|line| line.trim().strip_prefix("('"))
        .map(|row| {
            let (code, name) = row.split_once("', '").expect("a code and a name");
            let name = name.strip_suffix("'),").or_else(|| name.strip_suffix("');"));
            (code.to_owned(), name.expect("a row's end").replace("''", "'"))
        })
        .collect()
}

#[test]
fn migration_holds_every_iso_country() {
    let rust: Vec<(String, String)> = COUNTRIES
        .iter()
        .map(|country| (country.alpha_2.to_owned(), country.name.to_owned()))
        .collect();
    assert_eq!(migration_rows(), rust);
}
