// SPDX-License-Identifier: AGPL-3.0-only
//! Journals and `post`, which accepts exactly the journals that balance in every currency.
//!
//! Carries the Lean theorems `ERPCraft.journal_balance` and `ERPCraft.post_keeps_journal`
//! (`erpcraft-spec/ERPCraftSpec/Journal.lean`).

use alloc::vec::Vec;
use vstd::prelude::*;

verus! {

/// The most postings one journal may hold.
pub const MAX_POSTINGS: usize = 1_000_000;

/// The largest amount one posting may carry, in minor units, either sign (10^24).
pub const MAX_AMOUNT: i128 = 1_000_000_000_000_000_000_000_000;

/// An amount in minor units on an account, in a currency. Debits are positive, credits negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Posting {
    /// The id of the account the amount is posted to: an `i64`, the same as the `bigint` record ids
    /// Postgres stores (`ledger_postings.account_id`).
    pub account: i64,
    /// The ISO 4217 numeric currency code (840 is USD).
    pub currency: u16,
    /// The amount in the currency's minor units.
    pub amount: i128,
}

/// Why `post` refused a journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostError {
    /// The amounts in this currency do not add up to zero.
    Unbalanced {
        /// The currency that does not balance.
        currency: u16,
        /// What its amounts add up to.
        total: i128,
    },
    /// The journal holds more than `MAX_POSTINGS` postings.
    TooManyPostings,
    /// The posting at this index carries more than `MAX_AMOUNT` either way.
    AmountTooLarge {
        /// The index of the posting.
        index: usize,
    },
}

/// The sum of the first `n` postings' amounts in currency `c`.
pub open spec fn currency_total_upto(s: Seq<Posting>, c: u16, n: int) -> int
    decreases n,
{
    if n <= 0 {
        0
    } else {
        currency_total_upto(s, c, n - 1) + if s[n - 1].currency == c {
            s[n - 1].amount as int
        } else {
            0
        }
    }
}

/// The sum of the journal's amounts in currency `c`.
pub open spec fn currency_total(s: Seq<Posting>, c: u16) -> int {
    currency_total_upto(s, c, s.len() as int)
}

/// A journal is balanced when its amounts add up to zero in every currency.
pub open spec fn balanced(s: Seq<Posting>) -> bool {
    forall|c: u16| currency_total(s, c) == 0
}

/// The journal is small enough for the kernel's arithmetic: `MAX_POSTINGS`, `MAX_AMOUNT`.
pub open spec fn within_limits(s: Seq<Posting>) -> bool {
    &&& s.len() <= MAX_POSTINGS
    &&& forall|i: int| 0 <= i < s.len() ==> -MAX_AMOUNT <= #[trigger] s[i].amount <= MAX_AMOUNT
}

/// A currency that none of the first `n` postings uses totals zero over them.
proof fn lemma_absent_currency(s: Seq<Posting>, c: u16, n: int)
    requires
        0 <= n <= s.len(),
        forall|i: int| 0 <= i < n ==> #[trigger] s[i].currency != c,
    ensures
        currency_total_upto(s, c, n) == 0,
    decreases n,
{
    if n > 0 {
        lemma_absent_currency(s, c, n - 1);
    }
}

/// A journal is balanced when every currency it uses totals zero.
proof fn lemma_balanced_from_used(s: Seq<Posting>)
    requires
        forall|i: int| 0 <= i < s.len() ==> currency_total(s, #[trigger] s[i].currency) == 0,
    ensures
        balanced(s),
{
    assert forall|c: u16| currency_total(s, c) == 0 by {
        if exists|i: int| 0 <= i < s.len() && s[i].currency == c {
            let i = choose|i: int| 0 <= i < s.len() && s[i].currency == c;
            assert(currency_total(s, s[i].currency) == 0);
        } else {
            lemma_absent_currency(s, c, s.len() as int);
        }
    }
}

/// One slot per possible currency code (`u16`), so `post` totals every currency in one pass.
const CURRENCY_SLOTS: usize = 65_536;

/// Every currency's total over a journal within limits, indexed by currency code, in one pass
/// over the postings (and one over the slots), whatever the journal holds.
fn totals_by_currency(postings: &[Posting]) -> (totals: Vec<i128>)
    requires
        within_limits(postings@),
    ensures
        totals@.len() == CURRENCY_SLOTS,
        forall|c: u16| #[trigger] totals@[c as int] == currency_total(postings@, c),
{
    let mut totals: Vec<i128> = Vec::with_capacity(CURRENCY_SLOTS);
    let mut k: usize = 0;
    while k < CURRENCY_SLOTS
        invariant
            k <= CURRENCY_SLOTS,
            totals@.len() == k,
            forall|j: int| 0 <= j < k ==> totals@[j] == 0,
        decreases CURRENCY_SLOTS - k,
    {
        totals.push(0);
        k = k + 1;
    }
    let mut i: usize = 0;
    while i < postings.len()
        invariant
            within_limits(postings@),
            i <= postings.len(),
            totals@.len() == CURRENCY_SLOTS,
            forall|c: u16| #[trigger] totals@[c as int] == currency_total_upto(postings@, c, i as int),
            forall|c: u16|
                -(i as int) * MAX_AMOUNT <= #[trigger] totals@[c as int] <= (i as int) * MAX_AMOUNT,
        decreases postings.len() - i,
    {
        let p = postings[i];
        assert(-MAX_AMOUNT <= postings@[i as int].amount <= MAX_AMOUNT);
        let slot = p.currency as usize;
        let before = totals[slot];
        assert(before == currency_total_upto(postings@, p.currency, i as int));
        totals[slot] = before + p.amount;
        proof {
            assert forall|c: u16| #[trigger] totals@[c as int] == currency_total_upto(
                postings@,
                c,
                i as int + 1,
            ) by {
                assert(postings@[i as int] == p);
            }
        }
        i = i + 1;
    }
    totals
}

/// A journal that has passed `post`: balanced in every currency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Posted {
    postings: Vec<Posting>,
}

impl Posted {
    /// The postings, as `post` was given them.
    pub closed spec fn spec_postings(&self) -> Seq<Posting> {
        self.postings@
    }

    /// The postings, as `post` was given them.
    pub fn postings(&self) -> (r: &Vec<Posting>)
        ensures
            r@ == self.spec_postings(),
    {
        &self.postings
    }
}

/// Accept a journal if its amounts add up to zero in every currency.
///
/// **Journal balance** (`ERPCraft.journal_balance`): a journal within limits is accepted exactly
/// when it is balanced, and the accepted journal is the one given
/// (`ERPCraft.post_keeps_journal`).
pub fn post(postings: Vec<Posting>) -> (r: Result<Posted, PostError>)
    ensures
        r is Ok ==> balanced(postings@) && within_limits(postings@)
            && r->Ok_0.spec_postings() == postings@,
        within_limits(postings@) && balanced(postings@) ==> r is Ok,
        r matches Err(PostError::Unbalanced { .. }) ==> !balanced(postings@),
        r matches Err(PostError::TooManyPostings) ==> postings@.len() > MAX_POSTINGS,
        r matches Err(PostError::AmountTooLarge { .. }) ==> !within_limits(postings@),
{
    if postings.len() > MAX_POSTINGS {
        return Err(PostError::TooManyPostings);
    }
    let mut i: usize = 0;
    while i < postings.len()
        invariant
            postings@.len() <= MAX_POSTINGS,
            i <= postings.len(),
            forall|k: int| 0 <= k < i ==> -MAX_AMOUNT <= #[trigger] postings@[k].amount <= MAX_AMOUNT,
        decreases postings.len() - i,
    {
        let amount = postings[i].amount;
        if amount < -MAX_AMOUNT || amount > MAX_AMOUNT {
            return Err(PostError::AmountTooLarge { index: i });
        }
        i = i + 1;
    }
    assert(within_limits(postings@));
    let totals = totals_by_currency(&postings);
    // Check the currencies in posting order, so the error names the first unbalanced one.
    let mut i: usize = 0;
    while i < postings.len()
        invariant
            within_limits(postings@),
            i <= postings.len(),
            totals@.len() == CURRENCY_SLOTS,
            forall|c: u16| #[trigger] totals@[c as int] == currency_total(postings@, c),
            forall|k: int| 0 <= k < i ==> currency_total(postings@, #[trigger] postings@[k].currency) == 0,
        decreases postings.len() - i,
    {
        let c = postings[i].currency;
        let t = totals[c as usize];
        assert(t == currency_total(postings@, c));
        if t != 0 {
            return Err(PostError::Unbalanced { currency: c, total: t });
        }
        i = i + 1;
    }
    proof {
        lemma_balanced_from_used(postings@);
    }
    Ok(Posted { postings })
}

} // verus!
