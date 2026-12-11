-- SPDX-License-Identifier: AGPL-3.0-only
/-!
# Allocation by weights

Splits a total (freight across lines, tax across items, cost across jobs) into parts by
non-negative whole-number weights, by cumulative rounding: part `i` is
`⌊total · Cᵢ / W⌋ - ⌊total · Cᵢ₋₁ / W⌋`, where `Cᵢ` is the sum of the first `i` weights and `W`
the sum of all of them. The parts add up to exactly the total, and each is within one smallest
unit of its exact share `total · wᵢ / W`.

Plan: `docs/plan.md`, "How we prove the books are right", theorem "Allocation".
-/

namespace ERPCraft

/-- The sum of the weights. -/
def weightSum : List Nat → Int
  | [] => 0
  | w :: ws => (w : Int) + weightSum ws

/-- The parts for `weights`, given the sum `before` of the weights already allocated. -/
def allocateFrom (total W : Int) : Int → List Nat → List Int
  | _, [] => []
  | before, w :: ws =>
    (total * (before + w) / W - total * before / W) :: allocateFrom total W (before + w) ws

/-- Split `total` by `weights` (cumulative rounding). -/
def allocate (total : Int) (weights : List Nat) : List Int :=
  allocateFrom total (weightSum weights) 0 weights

/-- The sum of a list of parts. -/
def partSum : List Int → Int
  | [] => 0
  | p :: ps => p + partSum ps

/-- The parts telescope: they add up to the last cumulative floor minus the first. -/
theorem partSum_allocateFrom (total W : Int) :
    ∀ (ws : List Nat) (before : Int),
      partSum (allocateFrom total W before ws)
        = total * (before + weightSum ws) / W - total * before / W := by
  intro ws
  induction ws with
  | nil => intro before; simp [allocateFrom, partSum, weightSum]
  | cons w ws ih =>
    intro before
    simp only [allocateFrom, partSum, weightSum, ih]
    have : before + w + weightSum ws = before + (w + weightSum ws) := by omega
    rw [this]
    omega

/-- **Allocation, exact sum.** With a positive total weight, the parts add up to exactly the
total: no cent is lost or created. -/
theorem allocate_sum (total : Int) (weights : List Nat) (h : 0 < weightSum weights) :
    partSum (allocate total weights) = total := by
  unfold allocate
  rw [partSum_allocateFrom]
  simp only [Int.zero_add, Int.mul_zero, Int.zero_ediv, Int.sub_zero]
  exact Int.mul_ediv_cancel total (by omega)

/-- Each part is within one smallest unit of its exact share: `|p · W - total · w| < W`. -/
def WithinOneUnit (total W : Int) : List Int → List Nat → Prop
  | [], [] => True
  | p :: ps, w :: ws => -W < p * W - total * w ∧ p * W - total * w < W ∧ WithinOneUnit total W ps ws
  | _, _ => False

/-- The difference of two floors, times `W`, is within `W` of the exact difference. -/
theorem floor_diff_within (A B W : Int) (hW : 0 < W) :
    -W < (A / W - B / W) * W - (A - B) ∧ (A / W - B / W) * W - (A - B) < W := by
  have hA := Int.mul_ediv_add_emod A W
  have hB := Int.mul_ediv_add_emod B W
  have hA0 := Int.emod_nonneg A (Int.ne_of_gt hW)
  have hB0 := Int.emod_nonneg B (Int.ne_of_gt hW)
  have hA1 := Int.emod_lt_of_pos A hW
  have hB1 := Int.emod_lt_of_pos B hW
  rw [Int.sub_mul, Int.mul_comm (A / W) W, Int.mul_comm (B / W) W]
  generalize W * (A / W) = qa at *
  generalize W * (B / W) = qb at *
  omega

theorem withinOneUnit_allocateFrom (total W : Int) (hW : 0 < W) :
    ∀ (ws : List Nat) (before : Int), WithinOneUnit total W (allocateFrom total W before ws) ws := by
  intro ws
  induction ws with
  | nil => intro before; simp [allocateFrom, WithinOneUnit]
  | cons w ws ih =>
    intro before
    have key := floor_diff_within (total * (before + w)) (total * before) W hW
    have split : total * (before + w) - total * before = total * w := by
      rw [Int.mul_add]; omega
    rw [split] at key
    exact ⟨key.1, key.2, ih (before + w)⟩

/-- **Allocation, within one unit.** With a positive total weight, each part is within one
smallest unit of its exact share `total · w / W`. -/
theorem allocate_within_one_unit (total : Int) (weights : List Nat) (h : 0 < weightSum weights) :
    WithinOneUnit total (weightSum weights) (allocate total weights) weights :=
  withinOneUnit_allocateFrom total (weightSum weights) h weights 0

end ERPCraft
