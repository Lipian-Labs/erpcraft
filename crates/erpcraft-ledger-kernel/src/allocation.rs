// SPDX-License-Identifier: AGPL-3.0-only
//! Allocation by weights: freight across lines, tax across items, cost across jobs.
//!
//! Cumulative rounding: part `i` is `⌊total·Cᵢ₊₁/W⌋ − ⌊total·Cᵢ/W⌋`, where `Cᵢ` is the sum of the
//! first `i` weights and `W` the sum of all of them. Carries the Lean theorems
//! `ERPCraft.allocate_sum` and `ERPCraft.allocate_within_one_unit`
//! (`erpcraft-spec/ERPCraftSpec/Allocation.lean`).

use alloc::vec::Vec;
// Proof-only lemmas: they exist while Verus verifies and are erased from a normal build.
#[cfg(verus_only)]
use vstd::arithmetic::div_mod::{
    lemma_div_multiples_vanish, lemma_fundamental_div_mod, lemma_fundamental_div_mod_converse,
    lemma_mod_bound,
};
use vstd::prelude::*;

use crate::journal::MAX_AMOUNT;

verus! {

/// The most parts one allocation may make.
pub const MAX_PARTS: usize = 1_000_000;

/// The largest sum of weights one allocation may use (10^12).
pub const MAX_WEIGHT_TOTAL: u64 = 1_000_000_000_000;

/// The largest `total · cumulative weight` the arithmetic meets (used only by the proofs): `MAX_AMOUNT · MAX_WEIGHT_TOTAL`.
#[allow(dead_code)]
const MAX_PRODUCT: i128 = 1_000_000_000_000_000_000_000_000_000_000_000_000;

/// Why `allocate` refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocateError {
    /// The weights add up to zero, so there is nothing to split by.
    NoWeight,
    /// More than `MAX_PARTS` weights.
    TooManyParts,
    /// The total is larger than `MAX_AMOUNT` either way.
    TotalTooLarge,
    /// The weights add up to more than `MAX_WEIGHT_TOTAL`.
    WeightsTooLarge,
}

/// The sum of the first `n` weights.
pub open spec fn cumulative(ws: Seq<u64>, n: int) -> int
    decreases n,
{
    if n <= 0 {
        0
    } else {
        cumulative(ws, n - 1) + ws[n - 1] as int
    }
}

/// The sum of all the weights.
pub open spec fn weight_total(ws: Seq<u64>) -> int {
    cumulative(ws, ws.len() as int)
}

/// Part `i` of `total` split by `ws`: the difference of two cumulative floors.
pub open spec fn part(total: int, ws: Seq<u64>, i: int) -> int {
    total * cumulative(ws, i + 1) / weight_total(ws) - total * cumulative(ws, i) / weight_total(ws)
}

/// The sum of the first `n` parts.
pub open spec fn part_sum(s: Seq<i128>, n: int) -> int
    decreases n,
{
    if n <= 0 {
        0
    } else {
        part_sum(s, n - 1) + s[n - 1] as int
    }
}

/// The inputs are small enough for the kernel's arithmetic.
pub open spec fn allocation_within_limits(total: i128, ws: Seq<u64>) -> bool {
    &&& ws.len() <= MAX_PARTS
    &&& -MAX_AMOUNT <= total <= MAX_AMOUNT
    &&& weight_total(ws) <= MAX_WEIGHT_TOTAL
}

proof fn lemma_cumulative_nonneg(ws: Seq<u64>, n: int)
    requires
        0 <= n <= ws.len(),
    ensures
        0 <= cumulative(ws, n),
    decreases n,
{
    if n > 0 {
        lemma_cumulative_nonneg(ws, n - 1);
    }
}

proof fn lemma_cumulative_monotone(ws: Seq<u64>, i: int, j: int)
    requires
        0 <= i <= j <= ws.len(),
    ensures
        0 <= cumulative(ws, i) <= cumulative(ws, j),
    decreases j - i,
{
    lemma_cumulative_nonneg(ws, i);
    if i < j {
        lemma_cumulative_monotone(ws, i, j - 1);
    }
}

proof fn lemma_part_sum_push(s: Seq<i128>, x: i128, n: int)
    requires
        0 <= n <= s.len(),
    ensures
        part_sum(s.push(x), n) == part_sum(s, n),
    decreases n,
{
    if n > 0 {
        lemma_part_sum_push(s, x, n - 1);
    }
}

/// The difference of two floors, times `w`, is within `w` of the exact difference.
proof fn lemma_floor_diff_within(a: int, b: int, w: int)
    requires
        w > 0,
    ensures
        -w < (a / w - b / w) * w - (a - b) < w,
{
    lemma_fundamental_div_mod(a, w);
    lemma_fundamental_div_mod(b, w);
    lemma_mod_bound(a, w);
    lemma_mod_bound(b, w);
    assert((a / w - b / w) * w == w * (a / w) - w * (b / w)) by (nonlinear_arith);
}

/// `⌊a / b⌋` for a positive `b`, through unsigned division so it matches the mathematical floor.
fn floor_div(a: i128, b: i128) -> (q: i128)
    requires
        b > 0,
        -MAX_PRODUCT <= a <= MAX_PRODUCT,
    ensures
        q == a as int / b as int,
        -MAX_PRODUCT <= q <= MAX_PRODUCT,
{
    let bu = b as u128;
    if a >= 0 {
        let au = a as u128;
        let qu = au / bu;
        proof {
            lemma_fundamental_div_mod(au as int, bu as int);
            lemma_mod_bound(au as int, bu as int);
            assert(qu as int <= au as int) by (nonlinear_arith)
                requires
                    au as int == bu as int * qu as int + au as int % bu as int,
                    0 <= au as int % bu as int,
                    bu >= 1,
                    qu >= 0,
            ;
        }
        qu as i128
    } else {
        let nu = (-a) as u128;
        let qu = nu / bu;
        let ru = nu % bu;
        proof {
            lemma_fundamental_div_mod(nu as int, bu as int);
            lemma_mod_bound(nu as int, bu as int);
            assert(qu as int <= nu as int) by (nonlinear_arith)
                requires
                    nu as int == bu as int * qu as int + ru as int,
                    0 <= ru,
                    bu >= 1,
                    qu >= 0,
            ;
        }
        let q = -(qu as i128);
        if ru == 0 {
            proof {
                assert(a as int == q as int * b as int + 0) by (nonlinear_arith)
                    requires
                        nu as int == bu as int * qu as int + ru as int,
                        ru == 0,
                        a as int == -(nu as int),
                        q as int == -(qu as int),
                        bu as int == b as int,
                ;
                lemma_fundamental_div_mod_converse(a as int, b as int, q as int, 0);
            }
            q
        } else {
            proof {
                assert(qu as int + 1 <= nu as int) by (nonlinear_arith)
                    requires
                        nu as int == bu as int * qu as int + ru as int,
                        ru >= 1,
                        bu >= 1,
                        qu >= 0,
                ;
                assert(a as int == (q as int - 1) * b as int + (b as int - ru as int))
                    by (nonlinear_arith)
                    requires
                        nu as int == bu as int * qu as int + ru as int,
                        a as int == -(nu as int),
                        q as int == -(qu as int),
                        bu as int == b as int,
                ;
                lemma_fundamental_div_mod_converse(
                    a as int,
                    b as int,
                    q as int - 1,
                    b as int - ru as int,
                );
            }
            q - 1
        }
    }
}

/// Split `total` (minor units) by `weights`.
///
/// **Allocation** (`ERPCraft.allocate_sum`, `ERPCraft.allocate_within_one_unit`): the parts add up
/// to exactly `total`, and each part `p` for weight `w` satisfies `|p·W − total·w| < W`, i.e. it
/// is within one smallest unit of its exact share. Inputs within limits with a positive weight
/// total are always accepted.
pub fn allocate(total: i128, weights: &[u64]) -> (r: Result<Vec<i128>, AllocateError>)
    ensures
        r is Ok ==> {
            let parts = r->Ok_0@;
            let w = weight_total(weights@);
            &&& w > 0
            &&& parts.len() == weights@.len()
            &&& part_sum(parts, parts.len() as int) == total
            &&& forall|i: int|
                0 <= i < parts.len() ==> -w < #[trigger] parts[i] as int * w - total * weights@[i] < w
            &&& forall|i: int| 0 <= i < parts.len() ==> #[trigger] parts[i] == part(total as int, weights@, i)
        },
        allocation_within_limits(total, weights@) && weight_total(weights@) > 0 ==> r is Ok,
        r matches Err(AllocateError::NoWeight) ==> weight_total(weights@) == 0,
{
    if weights.len() > MAX_PARTS {
        return Err(AllocateError::TooManyParts);
    }
    if total < -MAX_AMOUNT || total > MAX_AMOUNT {
        return Err(AllocateError::TotalTooLarge);
    }
    let mut w: u64 = 0;
    let mut i: usize = 0;
    while i < weights.len()
        invariant
            i <= weights.len(),
            w == cumulative(weights@, i as int),
            w <= MAX_WEIGHT_TOTAL,
        decreases weights.len() - i,
    {
        if weights[i] > MAX_WEIGHT_TOTAL - w {
            proof {
                lemma_cumulative_monotone(weights@, i as int + 1, weights@.len() as int);
            }
            return Err(AllocateError::WeightsTooLarge);
        }
        w = w + weights[i];
        i = i + 1;
    }
    if w == 0 {
        return Err(AllocateError::NoWeight);
    }
    let wi = w as i128;
    let mut parts: Vec<i128> = Vec::new();
    let mut c: u64 = 0;
    let mut prev: i128 = 0;
    let mut i: usize = 0;
    proof {
        assert(total as int * 0 / wi as int == 0) by (nonlinear_arith)
            requires
                wi > 0,
        ;
    }
    while i < weights.len()
        invariant
            i <= weights.len(),
            weights@.len() <= MAX_PARTS,
            -MAX_AMOUNT <= total <= MAX_AMOUNT,
            wi as int == weight_total(weights@),
            0 < wi <= MAX_WEIGHT_TOTAL,
            c == cumulative(weights@, i as int),
            prev as int == total as int * cumulative(weights@, i as int) / wi as int,
            -MAX_PRODUCT <= prev <= MAX_PRODUCT,
            parts@.len() == i,
            part_sum(parts@, i as int) == prev,
            forall|k: int|
                0 <= k < i ==> -(wi as int) < #[trigger] parts@[k] as int * wi - total * weights@[k] < wi,
            forall|k: int| 0 <= k < i ==> #[trigger] parts@[k] == part(total as int, weights@, k),
        decreases weights.len() - i,
    {
        proof {
            lemma_cumulative_monotone(weights@, i as int + 1, weights@.len() as int);
        }
        let next_c = c + weights[i];
        proof {
            assert(-MAX_PRODUCT <= total as int * next_c as int <= MAX_PRODUCT) by (nonlinear_arith)
                requires
                    -MAX_AMOUNT <= total <= MAX_AMOUNT,
                    0 <= next_c <= MAX_WEIGHT_TOTAL,
            ;
        }
        let a = total * (next_c as i128);
        let next = floor_div(a, wi);
        let p = next - prev;
        proof {
            let big_a = total as int * next_c as int;
            let big_b = total as int * c as int;
            lemma_floor_diff_within(big_a, big_b, wi as int);
            assert(big_a - big_b == total as int * weights@[i as int] as int) by (nonlinear_arith)
                requires
                    next_c as int == c as int + weights@[i as int] as int,
                    big_a == total as int * next_c as int,
                    big_b == total as int * c as int,
            ;
            lemma_part_sum_push(parts@, p, i as int);
        }
        parts.push(p);
        c = next_c;
        prev = next;
        i = i + 1;
    }
    proof {
        lemma_div_multiples_vanish(total as int, wi as int);
        assert(total as int * wi as int == wi as int * total as int) by (nonlinear_arith);
    }
    Ok(parts)
}

} // verus!
