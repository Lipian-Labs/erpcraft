#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Builds the blueprint: the PDF (print/print.pdf), the HTML site (web/), then checks that every
# Lean name (checkdecls) and kernel function (check-kernel-names.sh) it mentions exists.
# Needs latexmk and pdflatex, leanblueprint (pip) with graphviz, and elan/lake.
#
#   build.sh         both halves
#   build.sh tex     the PDF and the HTML only: needs TeX and leanblueprint
#   build.sh check   the name checks only, on what `tex` wrote: needs elan/lake
#
# The halves exist for a machine that has them in different places: on Windows `cargo xtask
# docs` runs `tex` in WSL when TeX is only installed there, and `check` on Windows.
set -euo pipefail
cd "$(dirname "$0")"
part="${1:-all}"
case "$part" in
  all | tex | check) ;;
  *) echo "usage: build.sh [tex|check]" >&2; exit 2 ;;
esac

if [ "$part" != check ]; then
  mkdir -p print
  (cd src && latexmk -output-directory=../print)
  # plasTeX's own HTML; `cargo xtask docs` adds ERPCraft's header, sidebar and styles.
  (cd src && plastex -c plastex.cfg web.tex)
fi
if [ "$part" != tex ]; then
  # plasTeX writes every \lean{...} name to lean_decls, next to src/.
  lake build
  lake exe checkdecls lean_decls
  ./check-kernel-names.sh
fi
echo "blueprint built ($part): print/print.pdf and web/ (cargo xtask docs makes the styled site)"
