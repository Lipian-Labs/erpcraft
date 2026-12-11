-- SPDX-License-Identifier: AGPL-3.0-only
import Lean

/-!
# checkdecls

Reads the list of Lean names the blueprint mentions (`lean_decls`, written by plasTeX from every
`\lean{...}`) and fails if any of them is not a declaration of the model.

leanblueprint's own `checkdecls` package loads the Lake workspace in-process; on Lean 4.36 that
stops with "invalid environment extension 'Lake.packageAttr' has already been used". This does
the same check without Lake: `lake exe checkdecls` puts the model's build on `LEAN_PATH`, and the
module imported is fixed to `ERPCraftBlueprint`, which imports the whole model.

Usage, from `docs/blueprint` after `lake build`: `lake exe checkdecls src/lean_decls`.
-/

open Lean

def main (args : List String) : IO UInt32 := do
  let [path] := args
    | IO.eprintln "usage: checkdecls <file with one Lean name per line>"
      return 2
  let file : System.FilePath := path
  unless ← file.pathExists do
    IO.eprintln s!"checkdecls: no declaration list at {file}; build the web blueprint first"
    return 2
  initSearchPath (← findSysroot)
  let env ← importModules #[{ module := `ERPCraftBlueprint }] {}
  let names := (← IO.FS.lines file).filter (fun line : String => !line.isEmpty)
  if names.isEmpty then
    IO.eprintln "checkdecls: the declaration list is empty"
    return 1
  let missing := names.filter (fun name => !env.contains name.toName)
  for name in missing do
    IO.println s!"{name} is missing."
  IO.println s!"checkdecls: {names.size - missing.size} of {names.size} declarations found"
  return if missing.isEmpty then 0 else 1
