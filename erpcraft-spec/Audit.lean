-- SPDX-License-Identifier: AGPL-3.0-only
import Lean
import ERPCraftSpec

/-!
# Axiom audit

CI runs `lake env lean Audit.lean` after the build. It fails when:

* any module of `ERPCraftSpec` declares an axiom, whatever its modifiers (`private axiom` included);
* a headline theorem depends on an axiom other than Lean's three standard ones.
-/

open Lean Elab Command

/-- The axioms a proof may use: Lean's standard three. -/
def allowedAxioms : List Name := [``propext, ``Quot.sound, ``Classical.choice]

/-- The theorems the ledger kernel and the blueprint rely on. -/
def headlineTheorems : List Name :=
  [``ERPCraft.journal_balance, ``ERPCraft.post_keeps_journal,
   ``ERPCraft.allocate_sum, ``ERPCraft.allocate_within_one_unit]

#eval show CommandElabM Unit from do
  let env ← getEnv
  let mut declared : Array Name := #[]
  for (name, info) in env.constants.toList do
    if info matches .axiomInfo _ then
      if let some idx := env.getModuleIdxFor? name then
        if let some mod := env.header.moduleNames[idx.toNat]? then
          if (`ERPCraftSpec).isPrefixOf mod then
            declared := declared.push name
  unless declared.isEmpty do
    throwError m!"erpcraft-spec declares axioms: {declared}"
  for thm in headlineTheorems do
    unless env.contains thm do
      throwError m!"headline theorem {thm} is missing"
    let used ← liftCoreM (collectAxioms thm)
    for ax in used do
      unless allowedAxioms.contains ax do
        throwError m!"{thm} depends on axiom {ax}"
  logInfo m!"axiom audit passed: no axioms declared, {headlineTheorems.length} theorems checked"
