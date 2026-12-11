#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Fails when a tracked file names a company or the project's old working name. The repository
# names no company: the copyright is "the ERPCraft contributors" (docs/plan.md, NOTICE).
# The words are put together from pieces so that this file passes its own check; licence texts
# are left out, since they name the foundation that wrote them.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

company="F""SF"
old_name="keel""son"
found=0
if git grep -n -I -w -e "$company" -- . ':!:LICENSE*' ':!:LICENSES/*' ':!:COPYING*'; then
  echo "a company is named above; write \"the ERPCraft contributors\" or leave it out"
  found=1
fi
if git grep -n -I -i -e "$old_name" -- . ':!:docs/plan.md'; then
  echo "the old working name is used above; the project is ERPCraft"
  found=1
fi
if git ls-files | grep -i -e "$old_name"; then
  echo "a path above carries the old working name"
  found=1
fi
[ "$found" -eq 0 ] || exit 1
echo "no company and no old name in the repository"
