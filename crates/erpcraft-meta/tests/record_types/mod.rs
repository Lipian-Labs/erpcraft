// SPDX-License-Identifier: AGPL-3.0-only
//! Record types the generators are tried on: an ERPCraft currency and three ported from ERPNext.

mod account;
mod company;
mod currency;
mod mode_of_payment;

use erpcraft_meta::{MetaError, RecordType, Schema};

/// Every sample record type, in the order the DDL creates them.
pub fn all() -> Vec<RecordType> {
    vec![
        currency::currency(),
        company::company(),
        account::account(),
        mode_of_payment::mode_of_payment(),
        mode_of_payment::mode_of_payment_account(),
    ]
}

/// The sample record types, checked.
pub fn schema() -> Result<Schema, MetaError> {
    Schema::new(all())
}
