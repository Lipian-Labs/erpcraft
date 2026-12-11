// SPDX-License-Identifier: AGPL-3.0-only
//! Worked cases, the same as `erpcraft-spec/ERPCraftSpec/Examples.lean`, run as ordinary tests.

use alloc::vec;
use alloc::vec::Vec;

use crate::{
    AllocateError, CURRENCIES, CurrencyError, MAX_AMOUNT, PostError, Posting, allocate, currency,
    minor_units, post,
};

const USD: u16 = 840;
const EUR: u16 = 978;

fn posting(account: i64, currency: u16, amount: i128) -> Posting {
    Posting { account, currency, amount }
}

#[test]
fn freight_over_three_equal_lines_gives_the_last_line_the_extra_cent() {
    assert_eq!(allocate(10_000, &[1, 1, 1]), Ok(vec![3_333, 3_333, 3_334]));
}

#[test]
fn weights_one_two_seven_split_ten_dollars_exactly() {
    assert_eq!(allocate(1_000, &[1, 2, 7]), Ok(vec![100, 200, 700]));
}

#[test]
fn a_credit_is_split_by_the_same_floors_and_still_sums_to_the_credit() {
    assert_eq!(allocate(-100, &[1, 1, 1]), Ok(vec![-34, -33, -33]));
}

#[test]
fn a_zero_weight_gets_nothing() {
    assert_eq!(allocate(500, &[0, 1, 1]), Ok(vec![0, 250, 250]));
}

#[test]
fn weights_that_add_up_to_zero_are_refused() {
    assert_eq!(allocate(500, &[0, 0]), Err(AllocateError::NoWeight));
    assert_eq!(allocate(500, &[]), Err(AllocateError::NoWeight));
}

#[test]
fn a_total_beyond_the_limit_is_refused() {
    assert_eq!(allocate(MAX_AMOUNT + 1, &[1]), Err(AllocateError::TotalTooLarge));
}

#[test]
fn weights_beyond_the_limit_are_refused() {
    assert_eq!(allocate(1, &[u64::MAX, 1]), Err(AllocateError::WeightsTooLarge));
}

#[test]
fn a_balanced_sale_is_posted_unchanged() {
    let sale = vec![posting(1, USD, 10_000), posting(2, USD, -10_000)];
    let posted = post(sale.clone()).expect("a balanced sale posts");
    assert_eq!(posted.postings(), &sale);
}

#[test]
fn account_ids_at_both_ends_of_i64_are_posted_and_kept() {
    let journal = vec![posting(i64::MIN, USD, 700), posting(i64::MAX, USD, -700)];
    let posted = post(journal.clone()).expect("extreme account ids post");
    assert_eq!(posted.postings(), &journal);
}

#[test]
fn a_journal_a_dollar_short_is_refused_naming_the_currency() {
    let lopsided = vec![posting(1, USD, 10_100), posting(2, USD, -10_000)];
    assert_eq!(post(lopsided), Err(PostError::Unbalanced { currency: USD, total: 100 }));
}

#[test]
fn two_currencies_each_balanced_on_their_own_are_posted() {
    let journal = vec![
        posting(1, USD, 500),
        posting(2, USD, -500),
        posting(3, EUR, 300),
        posting(2, EUR, -300),
    ];
    assert!(post(journal).is_ok());
}

#[test]
fn currencies_do_not_offset_each_other() {
    let journal = vec![posting(1, USD, 500), posting(2, EUR, -500)];
    assert_eq!(post(journal), Err(PostError::Unbalanced { currency: USD, total: 500 }));
}

#[test]
fn an_amount_beyond_the_limit_is_refused_with_its_index() {
    let journal = vec![posting(1, USD, 1), posting(2, USD, i128::MIN)];
    assert_eq!(post(journal), Err(PostError::AmountTooLarge { index: 1 }));
}

#[test]
fn an_empty_journal_is_balanced() {
    assert!(post(Vec::new()).is_ok());
}

#[test]
fn a_million_alternating_postings_post_in_one_pass() {
    let journal: Vec<Posting> = (0..crate::MAX_POSTINGS)
        .map(|i| posting(1, USD, if i % 2 == 0 { 1 } else { -1 }))
        .collect();
    assert!(post(journal).is_ok());
}

#[test]
fn the_first_unbalanced_currency_in_posting_order_is_named() {
    let journal = vec![posting(1, EUR, 7), posting(2, USD, 3), posting(3, USD, -1)];
    assert_eq!(post(journal), Err(PostError::Unbalanced { currency: EUR, total: 7 }));
}

#[test]
fn the_currency_table_is_sorted_with_one_row_per_code() {
    assert!(CURRENCIES.windows(2).all(|w| w[0].numeric < w[1].numeric));
    assert!(
        CURRENCIES
            .iter()
            .all(|c| c.alpha.len() == 3 && c.alpha.bytes().all(|b| b.is_ascii_uppercase()))
    );
    assert_eq!(CURRENCIES.len(), 178);
}

#[test]
fn minor_units_follow_iso_4217() {
    // USD cents, JPY whole yen, BHD fils (1/1000), CLF four places.
    assert_eq!(minor_units(840), Ok(2));
    assert_eq!(minor_units(392), Ok(0));
    assert_eq!(minor_units(48), Ok(3));
    assert_eq!(minor_units(990), Ok(4));
    assert_eq!(currency(978).map(|c| c.alpha), Ok("EUR"));
}

#[test]
fn a_code_without_minor_units_or_unknown_is_refused() {
    // XAU (gold) has no minor units in ISO 4217; 0 and 1000 are no currency at all.
    assert_eq!(minor_units(959), Err(CurrencyError::NoMinorUnits { numeric: 959 }));
    assert_eq!(minor_units(0), Err(CurrencyError::Unknown { numeric: 0 }));
    assert_eq!(currency(1000), Err(CurrencyError::Unknown { numeric: 1000 }));
}
