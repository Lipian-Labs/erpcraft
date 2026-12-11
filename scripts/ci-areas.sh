#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Decides whether a pull request needs CI's heavy checks (tests, Postgres, Lean, Verus, Kani, the
# blueprint), from the paths it changes. Reads one path per line on stdin and prints `heavy=true`
# or `heavy=false`.
#
# The rule leans towards running: a pull request is light only when every path it changes is on
# the short list below of files that no heavy check reads. Anything else, an empty list, or a path
# this script does not know makes it heavy. develop always runs everything, whatever was skipped
# on the pull request.
set -euo pipefail

heavy=false
count=0
while IFS= read -r path; do
  [ -n "$path" ] || continue
  count=$((count + 1))
  case "$path" in
    # The blueprint's and the reports' own sources are checked by the blueprint job, also when
    # they are Markdown.
    docs/blueprint/* | reports/*) heavy=true ;;
    # Prose, and the files GitHub and the review tools read.
    *.md | LICENSE* | NOTICE*) ;;
    docs/brand/*) ;;
    .claude/*) ;;
    .coderabbit.yaml) ;;
    .github/ISSUE_TEMPLATE/* | .github/PULL_REQUEST_TEMPLATE* | .github/FUNDING.yml) ;;
    *) heavy=true ;;
  esac
done

# No path at all means the list could not be read: run everything.
[ "$count" -gt 0 ] || heavy=true
echo "heavy=$heavy"
