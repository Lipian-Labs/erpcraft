#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Fails when a tracked source file has no SPDX header in its first three lines.
# Ported files must say GPL-3.0-only; new files AGPL-3.0-only (CONTRIBUTING.md).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

missing=0
while IFS= read -r file; do
  if ! head -n 3 "$file" | grep -Eq 'SPDX-License-Identifier: (AGPL-3\.0-only|GPL-3\.0-only)'; then
    echo "missing or unknown SPDX header: $file"
    missing=1
  fi
done < <(git ls-files -- '*.rs' '*.toml' '*.yml' '*.yaml' '*.sh' '*.py' '*.sql' '*.lean' \
  '*.tex' '*.qmd' ':!:Cargo.lock')

if [ "$missing" -ne 0 ]; then
  echo "Add the header described in CONTRIBUTING.md."
  exit 1
fi
echo "every source file has an SPDX header"
