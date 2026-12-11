#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Fails when the blueprint names a kernel function (\kernel{name}) that is not a `pub fn` of
# crates/erpcraft-ledger-kernel. checkdecls does the same for Lean names.
set -euo pipefail
cd "$(dirname "$0")"

kernel_src=../../crates/erpcraft-ledger-kernel/src
names=$(grep -rhoE '[\]kernel[{][A-Za-z_][A-Za-z0-9_]*[}]' src | sed -E 's/^.kernel[{](.*)[}]$/\1/' | sort -u)

if [ -z "$names" ]; then
  echo "check-kernel-names: the blueprint names no kernel function"
  exit 1
fi

missing=0
count=0
for name in $names; do
  count=$((count + 1))
  if ! grep -rqE "pub fn ${name}\b" "$kernel_src"; then
    echo "erpcraft_ledger_kernel::${name} is missing."
    missing=1
  fi
done

if [ "$missing" -ne 0 ]; then
  exit 1
fi
echo "check-kernel-names: all ${count} kernel functions found"
