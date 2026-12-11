// SPDX-License-Identifier: AGPL-3.0-only
//! The ISO currencies the database gives every tenant (`20261211100000_currencies.sql`) are
//! exactly the ledger kernel's `CURRENCIES` that hold amounts: one source of truth.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helper too.
#![cfg(test)]

use erpcraft_ledger_kernel::CURRENCIES;

const MIGRATION: &str = include_str!("../../erpcraft-db/migrations/20261211100000_currencies.sql");
const BEGIN: &str = "-- BEGIN generated from erpcraft_ledger_kernel::CURRENCIES\n";
const END: &str = "-- END generated\n";

/// The `(numeric, code, minor units)` of each `VALUES` row between the markers.
fn migration_rows() -> Vec<(u16, String, u8)> {
    let (_, rest) = MIGRATION.split_once(BEGIN).expect("the begin marker");
    let (generated, _) = rest.split_once(END).expect("the end marker");
    generated
        .lines()
        .filter_map(|line| line.trim().strip_prefix('('))
        .map(|row| {
            let fields: Vec<&str> = row.split(", ").collect();
            let numeric = fields[0].parse().expect("a numeric code");
            let code = fields[1].trim_matches('\'').to_owned();
            let minor =
                fields.last().unwrap().trim_end_matches([')', ',', ';']).parse().expect("minor");
            (numeric, code, minor)
        })
        .collect()
}

#[test]
fn migration_holds_every_kernel_currency_with_minor_units() {
    let kernel: Vec<(u16, String, u8)> = CURRENCIES
        .iter()
        .filter_map(|c| c.minor_units.map(|minor| (c.numeric, c.alpha.to_owned(), minor)))
        .collect();
    assert_eq!(migration_rows(), kernel);
}
