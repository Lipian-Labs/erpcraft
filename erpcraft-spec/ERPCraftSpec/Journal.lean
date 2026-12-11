-- SPDX-License-Identifier: AGPL-3.0-only
/-!
# Journals and the journal-balance theorem

A posting is an amount in minor units on an account, in one currency: debits are positive,
credits negative. A journal is a list of postings. It is balanced when, in every currency, its
amounts add up to zero. `post` accepts exactly the balanced journals.

Plan: `docs/plan.md`, "How we prove the books are right", theorem "Journal balance".
-/

namespace ERPCraft

/-- An amount in minor units on an account, in a currency. Debits are positive. -/
structure Posting (Account Currency : Type) where
  account : Account
  currency : Currency
  amount : Int

variable {Account Currency : Type} [DecidableEq Currency]

/-- The sum of the journal's amounts in currency `c`. -/
def currencyTotal (c : Currency) : List (Posting Account Currency) → Int
  | [] => 0
  | p :: ps => (if p.currency = c then p.amount else 0) + currencyTotal c ps

/-- A journal is balanced when its amounts add up to zero in every currency. -/
def Balanced (j : List (Posting Account Currency)) : Prop :=
  ∀ c, currencyTotal c j = 0

/-- Why `post` refused a journal: a currency whose amounts do not add up to zero. -/
structure Unbalanced (Currency : Type) where
  currency : Currency
  total : Int

/-- The first posting of `rest` whose currency does not balance in the whole journal `j`. -/
def firstUnbalanced (j : List (Posting Account Currency)) :
    List (Posting Account Currency) → Option (Unbalanced Currency)
  | [] => none
  | p :: ps =>
    if currencyTotal p.currency j = 0 then firstUnbalanced j ps
    else some ⟨p.currency, currencyTotal p.currency j⟩

theorem firstUnbalanced_eq_none (j : List (Posting Account Currency)) :
    ∀ rest, firstUnbalanced j rest = none ↔ ∀ p ∈ rest, currencyTotal p.currency j = 0 := by
  intro rest
  induction rest with
  | nil => simp [firstUnbalanced]
  | cons p ps ih =>
    by_cases h : currencyTotal p.currency j = 0 <;> simp [firstUnbalanced, h, ih]

/-- A currency no posting uses totals zero. -/
theorem currencyTotal_of_absent (c : Currency) :
    ∀ j : List (Posting Account Currency), (∀ p ∈ j, p.currency ≠ c) → currencyTotal c j = 0 := by
  intro j
  induction j with
  | nil => intro _; rfl
  | cons p ps ih =>
    intro h
    have hp : p.currency ≠ c := h p (by simp)
    have hps : ∀ q ∈ ps, q.currency ≠ c := fun q hq => h q (by simp [hq])
    simp [currencyTotal, hp, ih hps]

/-- A journal is balanced exactly when every currency it uses totals zero. -/
theorem balanced_iff_used_currencies (j : List (Posting Account Currency)) :
    Balanced j ↔ ∀ p ∈ j, currencyTotal p.currency j = 0 := by
  constructor
  · intro h p _
    exact h p.currency
  · intro h c
    by_cases hc : ∃ p ∈ j, p.currency = c
    · obtain ⟨p, hp, rfl⟩ := hc
      exact h p hp
    · apply currencyTotal_of_absent
      intro p hp hpc
      exact hc ⟨p, hp, hpc⟩

/-- A journal that has passed `post`: balanced by construction. -/
abbrev Posted (Account Currency : Type) [DecidableEq Currency] :=
  { j : List (Posting Account Currency) // Balanced j }

/-- Accept a journal if it balances in every currency, otherwise name a currency that does not. -/
def post (j : List (Posting Account Currency)) : Except (Unbalanced Currency) (Posted Account Currency) :=
  match h : firstUnbalanced j j with
  | none => .ok ⟨j, (balanced_iff_used_currencies j).mpr ((firstUnbalanced_eq_none j j).mp h)⟩
  | some u => .error u

/-- **Journal balance.** `post` accepts a journal exactly when its debits equal its credits in
every currency, and what it accepts is the journal it was given. -/
theorem journal_balance (j : List (Posting Account Currency)) :
    (∃ p, post j = .ok p) ↔ Balanced j := by
  constructor
  · rintro ⟨p, hp⟩
    unfold post at hp
    split at hp
    · cases hp
      exact (balanced_iff_used_currencies j).mpr ((firstUnbalanced_eq_none j j).mp ‹_›)
    · cases hp
  · intro hb
    have hnone : firstUnbalanced j j = none :=
      (firstUnbalanced_eq_none j j).mpr ((balanced_iff_used_currencies j).mp hb)
    unfold post
    split
    · exact ⟨_, rfl⟩
    · simp_all

/-- What `post` accepts is unchanged: the posted journal is the one given. -/
theorem post_keeps_journal (j : List (Posting Account Currency)) (p : Posted Account Currency)
    (h : post j = .ok p) : p.val = j := by
  unfold post at h
  split at h
  · cases h; rfl
  · cases h

end ERPCraft
