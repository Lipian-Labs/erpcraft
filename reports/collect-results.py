#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Turn the proof tools' output into results.json, which the run report renders.

Reads the logs of one run (any may be missing; that layer is then "not run"):

  --lean-log        output of `lake build` in erpcraft-spec
  --checkdecls-log  output of `lake exe checkdecls lean_decls` in docs/blueprint
  --verus-log       output of `cargo verus verify` in crates/erpcraft-ledger-kernel
  --test-log        output of `cargo test -p erpcraft-ledger-kernel`
  --kani-log        output of `cargo kani -p <crate>`; give it once for each log when the
                    harnesses ran in several jobs
  --kani-expected   how many Kani logs the run should have produced; fewer is a failure

The theorems come from the blueprint (docs/blueprint/src/content.tex): every theorem
environment with its \\lean{...} names and its \\kernel{...} function. A theorem counts as
proven by Lean only when the build passed, the model has no `sorry` or `axiom`, the declaration
is in the model's source and checkdecls found it. A kernel function counts as verified only when
Verus reported no errors for the kernel crate and the function's source names the theorem.

Kani checks money as text in erpcraft-core and numbering series in erpcraft-meta, not the
blueprint's theorems, so it is a layer here and
"not run yet" in the theorem rows. proptest has no properties yet and is reported as "not run
yet". Neither is ever filled in by hand. Standard library only, so CI needs nothing beyond
Python 3.
"""

from __future__ import annotations

import argparse
import datetime
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SPEC_DIR = ROOT / "erpcraft-spec"
KERNEL_SRC = ROOT / "crates" / "erpcraft-ledger-kernel" / "src"
BLUEPRINT = ROOT / "docs" / "blueprint" / "src" / "content.tex"
KERNEL_CRATE = "erpcraft-ledger-kernel"
SCHEMA_VERSION = 1

PASSED = "passed"
FAILED = "failed"
NOT_RUN = "not run"
NOT_RUN_YET = "not run yet"

THEOREM_ENV = re.compile(
    r"\\begin\{theorem\}(?:\[(?P<title>[^\]]*)\])?(?P<body>.*?)\\end\{theorem\}", re.S
)
VERUS_RESULT = re.compile(r"verification results:: (\d+) verified, (\d+) errors")
# Terminal colour codes (CI sets CARGO_TERM_COLOR=always): removed before any log is parsed.
ANSI_ESCAPE = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")
KANI_RESULT = re.compile(
    r"Complete - (\d+) successfully verified harnesses, (\d+) failures, (\d+) total"
)
TEST_RESULT = re.compile(r"test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored")


def read_log(path: str | None) -> str | None:
    if path is None:
        return None
    log = Path(path)
    if not log.exists():
        return None
    return ANSI_ESCAPE.sub("", log.read_text(encoding="utf-8", errors="replace"))


def git(*args: str) -> str | None:
    try:
        out = subprocess.run(
            ["git", *args], cwd=ROOT, capture_output=True, text=True, check=True, timeout=30
        )
    except (OSError, subprocess.SubprocessError):
        return None
    return out.stdout.strip() or None


def tool_version(*cmd: str) -> str | None:
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, check=True, timeout=60)
    except (OSError, subprocess.SubprocessError):
        return None
    return out.stdout.strip().splitlines()[0] if out.stdout.strip() else None


def blueprint_theorems() -> list[dict]:
    text = BLUEPRINT.read_text(encoding="utf-8")
    theorems = []
    for match in THEOREM_ENV.finditer(text):
        body = match.group("body")
        lean = re.search(r"\\lean\{([^}]*)\}", body)
        label = re.search(r"\\label\{([^}]*)\}", body)
        kernel = re.findall(r"\\kernel\{([A-Za-z0-9_]+)\}", body)
        theorems.append(
            {
                "title": (match.group("title") or "").strip(),
                "label": label.group(1) if label else None,
                "lean": [n.strip() for n in lean.group(1).split(",")] if lean else [],
                "lean_ok_marked": "\\leanok" in body,
                "kernel": sorted(set(kernel)),
            }
        )
    return theorems


def lean_sources() -> dict[str, str]:
    return {
        str(p.relative_to(ROOT).as_posix()): p.read_text(encoding="utf-8")
        for p in sorted(SPEC_DIR.rglob("*.lean"))
        if ".lake" not in p.parts
    }


def find_lean_decl(name: str, sources: dict[str, str]) -> str | None:
    short = name.removeprefix("ERPCraft.")
    pattern = re.compile(rf"^\s*(theorem|def|abbrev|structure|lemma)\s+{re.escape(short)}\b", re.M)
    for path, text in sources.items():
        if "namespace ERPCraft" in text and pattern.search(text):
            return path
    return None


def checkdecls_summary(checkdecls: str | None, found, missing: list[str]) -> str:
    """Why the name check passed or failed, in a few words."""
    if checkdecls is None:
        return "checkdecls log missing"
    if found and not missing:
        return f"checkdecls: {found.group(1)} of {found.group(2)} blueprint names found"
    if missing:
        return f"checkdecls: {len(missing)} blueprint names missing"
    return "checkdecls gave no result (did the blueprint build fail?)"


def lean_layer(log: str | None, checkdecls: str | None, sources: dict[str, str]) -> dict:
    sorry = [p for p, t in sources.items() if re.search(r"\bsorry\b", t)]
    axioms = [p for p, t in sources.items() if re.search(r"^\s*axiom\s", t, re.M)]
    missing = re.findall(r"^(\S+) is missing\.$", checkdecls or "", re.M)
    found = re.search(r"checkdecls: (\d+) of (\d+) declarations found", checkdecls or "")
    if log is None:
        status = NOT_RUN
    elif "Build completed successfully" in log and not sorry and not axioms:
        status = PASSED
    else:
        status = FAILED
    # The blueprint's name check is part of this layer: no result from it is a failure.
    if status == PASSED and (checkdecls is None or missing or not found):
        status = FAILED
    summary = []
    if log is not None:
        summary.append("build ok" if "Build completed successfully" in log else "build failed")
    summary.append(f"{len(sorry)} files with sorry, {len(axioms)} with axiom")
    summary.append(checkdecls_summary(checkdecls, found, missing))
    return {
        "layer": "Lean model",
        "status": status,
        "summary": "; ".join(summary),
        "missing": missing,
        "command": "cd erpcraft-spec && lake build; "
        "cd docs/blueprint && lake build && lake exe checkdecls lean_decls",
    }


def verus_layer(log: str | None) -> dict:
    command = "cd crates/erpcraft-ledger-kernel && cargo verus verify"
    if log is None:
        return {"layer": "Verus", "status": NOT_RUN, "summary": "no log", "command": command}
    # cargo verus verifies vstd first, then the kernel: take the result after the kernel starts.
    start = log.find(f"Checking {KERNEL_CRATE}")
    results = VERUS_RESULT.findall(log[start:] if start >= 0 else "")
    if not results:
        return {
            "layer": "Verus",
            "status": FAILED,
            "summary": f"no verification result for {KERNEL_CRATE}",
            "command": command,
        }
    verified, errors = (int(x) for x in results[-1])
    return {
        "layer": "Verus",
        "status": PASSED if errors == 0 else FAILED,
        "summary": f"{verified} verified, {errors} errors ({KERNEL_CRATE})",
        "verified": verified,
        "errors": errors,
        "command": command,
    }


def test_layer(log: str | None) -> dict:
    command = "cargo test -p erpcraft-ledger-kernel"
    if log is None:
        return {"layer": "Unit tests", "status": NOT_RUN, "summary": "no log", "command": command}
    results = TEST_RESULT.findall(log)
    passed = sum(int(r[1]) for r in results)
    failed = sum(int(r[2]) for r in results)
    ok = bool(results) and all(r[0] == "ok" for r in results) and failed == 0
    return {
        "layer": "Unit tests",
        "status": PASSED if ok else FAILED,
        "summary": f"{passed} passed, {failed} failed",
        "passed": passed,
        "failed": failed,
        "command": command,
    }


def kani_layer(logs: list[str | None], expected: int = 0) -> dict:
    """One layer from every Kani log: a log without a result line counts as a failure, and so
    does a log that `expected` says should be there and is not."""
    command = "cargo kani -p erpcraft-core, cargo kani -p erpcraft-meta"
    present = [log for log in logs if log is not None]
    missing = max(expected, len(logs)) - len(present)
    if not present and not expected:
        return {"layer": "Kani", "status": NOT_RUN, "summary": "no log", "command": command}
    results = [KANI_RESULT.findall(log) for log in present]
    verified = sum(int(r[-1][0]) for r in results if r)
    failed = sum(int(r[-1][1]) for r in results if r)
    unfinished = sum(1 for r in results if not r)
    summary = f"{verified} harnesses verified, {failed} failed (erpcraft-core, erpcraft-meta)"
    if unfinished:
        summary += f"; {unfinished} of {len(present)} logs have no result"
    if missing:
        summary += f"; {missing} of {len(present) + missing} logs are missing"
    complete = unfinished == 0 and missing == 0
    return {
        "layer": "Kani",
        "status": PASSED if verified > 0 and failed == 0 and complete else FAILED,
        "summary": summary,
        "verified": verified,
        "failed": failed,
        "command": command,
    }


def not_yet(layer: str, why: str) -> dict:
    return {"layer": layer, "status": NOT_RUN_YET, "summary": why, "command": None}


def kernel_fn_source(name: str) -> tuple[str | None, str]:
    pattern = re.compile(rf"pub fn {re.escape(name)}\b")
    for path in sorted(KERNEL_SRC.glob("*.rs")):
        text = path.read_text(encoding="utf-8")
        if pattern.search(text):
            return path.relative_to(ROOT).as_posix(), text
    return None, ""


def kernel_status(name: str, fn: str | None, verus_layer_status: str) -> tuple[str | None, str]:
    """The kernel function's source file, and whether Verus verified it carries `name`."""
    if fn is None:
        return None, "no kernel function"
    kernel_file, kernel_text = kernel_fn_source(fn)
    if kernel_file is None:
        return None, "function missing"
    if name not in kernel_text:
        return kernel_file, "theorem not named in kernel"
    if verus_layer_status == PASSED:
        return kernel_file, "verified"
    if verus_layer_status == NOT_RUN:
        return kernel_file, NOT_RUN
    return kernel_file, "not verified"


def theorem_rows(theorems, sources, lean: dict, verus: dict) -> list[dict]:
    rows = []
    for thm in theorems:
        for name in thm["lean"]:
            lean_file = find_lean_decl(name, sources)
            if lean["status"] == PASSED and lean_file and name not in lean["missing"]:
                lean_status = "proven"
            elif lean["status"] == NOT_RUN:
                lean_status = NOT_RUN
            else:
                lean_status = "not proven"
            for fn in thm["kernel"] or [None]:
                kernel_file, verus_status = kernel_status(name, fn, verus["status"])
                rows.append(
                    {
                        "theorem": thm["title"],
                        "label": thm["label"],
                        "lean_name": name,
                        "lean_source": lean_file,
                        "lean": lean_status,
                        "kernel_function": f"erpcraft_ledger_kernel::{fn}" if fn else None,
                        "kernel_source": kernel_file,
                        "verus": verus_status,
                        "kani": NOT_RUN_YET,
                        "proptest": NOT_RUN_YET,
                    }
                )
    return rows


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--lean-log")
    parser.add_argument("--checkdecls-log")
    parser.add_argument("--verus-log")
    parser.add_argument("--test-log")
    parser.add_argument("--kani-log", action="append", default=[])
    parser.add_argument("--kani-expected", type=int, default=0)
    parser.add_argument("--verus-version", help="the Verus release the log came from")
    parser.add_argument("--where", default="local", help="where the run happened, e.g. CI")
    parser.add_argument("--out", default=str(Path(__file__).resolve().parent / "results.json"))
    return parser.parse_args(argv)


def main(argv: list[str]) -> int:
    args = parse_args(argv)
    sources = lean_sources()
    lean = lean_layer(read_log(args.lean_log), read_log(args.checkdecls_log), sources)
    verus = verus_layer(read_log(args.verus_log))
    tests = test_layer(read_log(args.test_log))
    layers = [
        lean,
        verus,
        tests,
        kani_layer([read_log(path) for path in args.kani_log], args.kani_expected),
        not_yet("proptest", "no proptest properties exist yet"),
    ]
    results = {
        "schema": SCHEMA_VERSION,
        "run": {
            "date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "commit": git("rev-parse", "HEAD"),
            # True when the run's working tree had changes not yet in that commit.
            "uncommitted_changes": bool(git("status", "--porcelain")),
            "where": args.where,
            "lean_toolchain": (SPEC_DIR / "lean-toolchain").read_text(encoding="utf-8").strip(),
            "verus": args.verus_version,
            "rustc": tool_version("rustc", "--version"),
        },
        "layers": layers,
        "theorems": theorem_rows(blueprint_theorems(), sources, lean, verus),
    }
    out = Path(args.out)
    out.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8", newline="\n")
    print(f"wrote {out}")
    for layer in layers:
        print(f"  {layer['layer']}: {layer['status']} ({layer['summary']})")
    return 1 if any(layer["status"] == FAILED for layer in layers) else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
