#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Decides from the changed paths which parts of CI are needed. Reads one path per line on stdin and
# prints three lines:
# - `heavy=true` or `heavy=false`: the heavy checks (tests, Postgres, Lean, Verus, Kani, the
#   blueprint).
# - `ui=true` or `ui=false`: the pictures of the screens.
# - `site=true` or `site=false`: publishing the docs site again. Only a run on develop reads it, with
#   the paths that changed since the commit the site was last published from.
#
# The heavy rule leans towards running: a pull request is light only when every path it changes is on
# the short list below of files that no heavy check reads. Anything else, an empty list, or a path
# this script does not know makes it heavy. develop always runs everything, whatever was skipped
# on the pull request.
#
# The pictures are needed when a path can change what the screens look like, or how the target that
# draws them builds and runs. Prose in the UI crates' folders does not count, the same as for the
# heavy checks: no code reads it, so the pictures would come out the same.
#
# The site changes when a proof, the blueprint, a report or the site's own code does. A new version of
# a proof tool (ci.yml) or a crate (Cargo.lock) is not on that list: start CI by hand on develop with
# `publish` ticked to have the run report name it.
set -euo pipefail

heavy=false
ui=false
site=false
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
  case "$path" in
    *.md) ;;
    # The views, the screen model they draw, and the field kinds that pick each field's input.
    crates/erpcraft-ui/* | crates/erpcraft-ui-model/* | crates/erpcraft-api/*) ui=true ;;
    # What the target is built with. clippy.toml too: only the pictures job lints that target.
    Cargo.toml | Cargo.lock | rust-toolchain.toml | clippy.toml | .cargo/*) ui=true ;;
    .github/workflows/ci.yml | scripts/ci-areas.sh) ui=true ;;
  esac
  case "$path" in
    docs/blueprint/* | reports/*) site=true ;;
    *.md) ;;
    # The proofs: the Lean model, the Verus kernel, and the code the Kani harnesses check.
    erpcraft-spec/* | crates/erpcraft-ledger-kernel/*) site=true ;;
    crates/erpcraft-core/src/money/* | crates/erpcraft-meta/src/naming/*) site=true ;;
    # What turns them into pages.
    docs/site/* | docs/style/* | xtask/*) site=true ;;
  esac
done

# No path at all means the list could not be read: run everything.
if [ "$count" -eq 0 ]; then
  heavy=true
  ui=true
  site=true
fi
echo "heavy=$heavy"
echo "ui=$ui"
echo "site=$site"
