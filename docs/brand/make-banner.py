# SPDX-License-Identifier: AGPL-3.0-only
"""Draws the README banner: ERPCRAFT in pixel blocks with BY LIPIAN LABS under it.

    python docs/brand/make-banner.py

writes erpcraft-banner-dark.svg and erpcraft-banner-light.svg next to this file. The blocks
drop into place once and then hold still; a reader who asked for reduced motion gets them still
from the start. Standard library only.
"""
from pathlib import Path

# Every letter on a 5 by 7 grid.
GLYPHS = {
    "A": [".###.", "#...#", "#...#", "#####", "#...#", "#...#", "#...#"],
    "B": ["####.", "#...#", "#...#", "####.", "#...#", "#...#", "####."],
    "C": [".####", "#....", "#....", "#....", "#....", "#....", ".####"],
    "E": ["#####", "#....", "#....", "####.", "#....", "#....", "#####"],
    "F": ["#####", "#....", "#....", "####.", "#....", "#....", "#...."],
    "I": ["#####", "..#..", "..#..", "..#..", "..#..", "..#..", "#####"],
    "L": ["#....", "#....", "#....", "#....", "#....", "#....", "#####"],
    "N": ["#...#", "##..#", "#.#.#", "#.#.#", "#..##", "#...#", "#...#"],
    "P": ["####.", "#...#", "#...#", "####.", "#....", "#....", "#...."],
    "R": ["####.", "#...#", "#...#", "####.", "#.#..", "#..#.", "#...#"],
    "S": [".####", "#....", "#....", ".###.", "....#", "....#", "####."],
    "T": ["#####", "..#..", "..#..", "..#..", "..#..", "..#..", "..#.."],
    "Y": ["#...#", "#...#", ".#.#.", "..#..", "..#..", "..#..", "..#.."],
    " ": ["..", "..", "..", "..", "..", "..", ".."],
}
ROWS = 7
TITLE, TITLE_CELL = "ERPCRAFT", 20
MAKER, MAKER_CELL = "BY LIPIAN LABS", 6
PAD = 80  # around the lettering
GAP = 44  # between the two lines
DROP_SECONDS = 0.45
COLUMN_DELAY, ROW_DELAY = 0.022, 0.035
THEMES = {"dark": ("#141414", "#B8F135"), "light": ("#B8F135", "#16210A")}


def cells(text):
    """The filled cells of `text` as (column, row), and its width in cells."""
    out, x = [], 0
    for ch in text:
        glyph = GLYPHS[ch]
        out += [(x + c, r) for r, row in enumerate(glyph) for c, v in enumerate(row) if v == "#"]
        x += len(glyph[0]) + 1
    return out, x - 1


def banner(background, ink):
    title, title_w = cells(TITLE)
    maker, maker_w = cells(MAKER)
    width = title_w * TITLE_CELL + 2 * PAD
    maker_y = PAD + ROWS * TITLE_CELL + GAP
    height = maker_y + ROWS * MAKER_CELL + PAD
    title_end = title_w * COLUMN_DELAY + ROWS * ROW_DELAY + DROP_SECONDS
    blocks = "".join(
        f'<rect class="b" x="{PAD + c * TITLE_CELL}" y="{PAD + r * TITLE_CELL}" '
        f'width="{TITLE_CELL}" height="{TITLE_CELL}" '
        f'style="animation-delay:{c * COLUMN_DELAY + (ROWS - 1 - r) * ROW_DELAY:.3f}s"/>'
        for c, r in title
    )
    maker_x = (width - maker_w * MAKER_CELL) // 2
    small = "".join(
        f'<rect x="{maker_x + c * MAKER_CELL}" y="{maker_y + r * MAKER_CELL}" '
        f'width="{MAKER_CELL}" height="{MAKER_CELL}"/>'
        for c, r in maker
    )
    style = (
        f".b{{animation:drop {DROP_SECONDS}s cubic-bezier(.2,.9,.3,1) both}}"
        f".m{{animation:show .6s ease-out {title_end:.2f}s both}}"
        "@keyframes drop{from{opacity:0;transform:translateY(-28px)}to{opacity:1;transform:none}}"
        "@keyframes show{from{opacity:0}to{opacity:.8}}"
        "@media (prefers-reduced-motion:reduce){.b,.m{animation:none}}"
    )
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" '
        f'role="img" aria-label="ERPCraft, by Lipian Labs" shape-rendering="crispEdges">'
        f"<title>ERPCraft, by Lipian Labs</title><style>{style}</style>"
        f'<rect width="100%" height="100%" fill="{background}"/>'
        f'<g fill="{ink}">{blocks}<g class="m" opacity=".8">{small}</g></g></svg>\n'
    )


def main():
    here = Path(__file__).parent
    for name, (background, ink) in THEMES.items():
        (here / f"erpcraft-banner-{name}.svg").write_text(
            banner(background, ink), encoding="utf-8", newline="\n"
        )


if __name__ == "__main__":
    main()
