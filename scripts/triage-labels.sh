#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Print the labels a pull request should carry, one per line, from the changed file paths read on
# stdin. .github/workflows/triage.yml adds them one by one, so labels already on the pull request
# (the owner's, CodeRabbit's) are never replaced. Add a module:* rule when that module's crate appears.
set -euo pipefail

declare -A labels=()
while IFS= read -r f; do
  case "$f" in
    crates/erpcraft-ledger-kernel/*) labels[module:ledger]=1; labels[proof]=1 ;;
    crates/erpcraft-db/migrations/*ledger*) labels[module:ledger]=1; labels[module:platform]=1 ;;
    crates/erpcraft-meta/* | crates/erpcraft-db/*) labels[module:platform]=1 ;;
  esac
  case "$f" in
    erpcraft-spec/* | docs/blueprint/*) labels[proof]=1 ;;
    reports/*) labels[proof]=1; labels[documentation]=1 ;;
  esac
  # One case per label so overlapping paths (a .md under .github/) get every label they match.
  case "$f" in
    docs/* | *.md) labels[documentation]=1 ;;
  esac
  case "$f" in
    LICENSE | LICENSES/* | NOTICE | deny.toml | scripts/check-spdx.sh) labels[licence]=1 ;;
  esac
  case "$f" in
    .github/* | .coderabbit.yaml | .coderabbit/*) labels[area:ci]=1 ;;
  esac
done

for label in "${!labels[@]}"; do
  printf '%s\n' "$label"
done | sort
