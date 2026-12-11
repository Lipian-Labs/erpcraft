-- SPDX-License-Identifier: AGPL-3.0-only
import ERPCraftSpec.Journal
import ERPCraftSpec.Allocation

/-!
# Worked examples, checked by Lean

Small cases the theorems cover, evaluated by the kernel of Lean itself, so the blueprint and the
reports can quote them.
-/
namespace ERPCraft.Examples

/-- $100.00 of freight over three equal lines: 33.33, 33.33, 33.34 (in cents). -/
example : allocate 10000 [1, 1, 1] = [3333, 3333, 3334] := by decide

/-- $10.00 by weights 1 : 2 : 7. -/
example : allocate 1000 [1, 2, 7] = [100, 200, 700] := by decide

/-- A credit of -$1.00 over three equal lines still sums to -$1.00. -/
example : allocate (-100) [1, 1, 1] = [-34, -33, -33] := by decide

/-- A zero weight gets nothing. -/
example : allocate 500 [0, 1, 1] = [0, 250, 250] := by decide

/-- A sale: debit receivables 100.00, credit income 100.00, both USD (840). -/
def sale : List (Posting String Nat) :=
  [⟨"receivables", 840, 10000⟩, ⟨"income", 840, -10000⟩]

example : (post sale).isOk = true := by decide

/-- A journal with 1.00 more in debits than credits is refused, naming the currency. -/
def lopsided : List (Posting String Nat) :=
  [⟨"receivables", 840, 10100⟩, ⟨"income", 840, -10000⟩]

example : (post lopsided).isOk = false := by decide

/-- Two currencies, each balanced on its own: accepted. -/
def twoCurrencies : List (Posting String Nat) :=
  [⟨"bank-usd", 840, 500⟩, ⟨"income", 840, -500⟩, ⟨"bank-eur", 978, 300⟩, ⟨"income", 978, -300⟩]

example : (post twoCurrencies).isOk = true := by decide

end ERPCraft.Examples
