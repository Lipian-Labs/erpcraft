// SPDX-License-Identifier: AGPL-3.0-only
//! Rebuilds the crate when a migration is added: `sqlx::migrate!` tracks the files it embedded
//! but not the folder, so a new file would otherwise be missed until the next unrelated change.

// Cargo reads build-script instructions from stdout; this is the one place printing is the API.
#[allow(clippy::print_stdout)]
fn main() {
    println!("cargo::rerun-if-changed=migrations");
}
