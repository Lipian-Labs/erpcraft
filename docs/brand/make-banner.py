# SPDX-License-Identifier: AGPL-3.0-only
"""Draws the README banners: ERPCRAFT with BY LIPIAN LABS under it, in two designs.

    python docs/brand/make-banner.py

writes, next to this file, erpcraft-banner-ace-{dark,light}.svg (the lettering of the Bruno Ace
typeface as outlines; the README shows this one) and erpcraft-banner-blocks-{dark,light}.svg
(pixel blocks). Each animates once and then holds still; a reader who asked for reduced motion
gets it still from the start. Standard library only.
"""
import json
import os
import tempfile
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
REDUCED = "@media (prefers-reduced-motion:reduce){.b,.l,.m,.u{animation:none}}"
THEMES = {"dark": ("#141414", "#B8F135"), "light": ("#B8F135", "#16210A")}


def cells(text):
    """The filled cells of `text` as (column, row), and its width in cells."""
    out, x = [], 0
    for ch in text:
        glyph = GLYPHS[ch]
        out += [(x + c, r) for r, row in enumerate(glyph) for c, v in enumerate(row) if v == "#"]
        x += len(glyph[0]) + 1
    return out, x - 1


def frame(width, height, background, ink, style, content):
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:g} {height:g}" '
        f'role="img" aria-label="ERPCraft, by Lipian Labs">'
        f"<title>ERPCraft, by Lipian Labs</title><style>{style}{REDUCED}</style>"
        f'<rect width="100%" height="100%" fill="{background}"/>'
        f'<g fill="{ink}">{content}</g></svg>\n'
    )


def blocks_banner(background, ink):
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
    )
    content = f'<g shape-rendering="crispEdges">{blocks}<g class="m" opacity=".8">{small}</g></g>'
    return frame(width, height, background, ink, style, content)


# The Bruno Ace lettering: sizes in pixels, and the space left between one letter's ink and the
# next letter's.
ACE_TITLE_SIZE, ACE_TITLE_SPACE = 190, 34
ACE_MAKER_SIZE, ACE_MAKER_SPACE = 34, 13
# The C is open on the right, which leaves a hole before the next letter and made the title read
# as ERPC RAFT. Font units taken off the space after a letter; the F gets a little more, so
# that its arm does not run into the bar of the T.
ACE_TIGHTEN = {"C": 170, "F": -110}
ACE_GAP = 46
LETTER_DELAY = 0.09
RULE_DROP, RULE_HEIGHT = 18, 4


def outlined(font, text, size, space):
    """Each letter of `text` as (x, path), the line's width, and the scale from font units.
    Letters are set by their ink, not their advance, so the gaps between them look even."""
    scale = size / font["unitsPerEm"]
    x, out = 0.0, []
    for ch in text:
        if ch == " ":
            x += font["space"] * scale
            continue
        glyph = font["glyphs"][ch]
        out.append((x - glyph["left"] * scale, glyph["path"]))
        ink = glyph["right"] - glyph["left"] - ACE_TIGHTEN.get(ch, 0)
        x += ink * scale + space
    return out, x - space, scale


def ace_banner(font, background, ink):
    title, title_w, title_s = outlined(font, TITLE, ACE_TITLE_SIZE, ACE_TITLE_SPACE)
    maker, maker_w, maker_s = outlined(font, MAKER, ACE_MAKER_SIZE, ACE_MAKER_SPACE)
    width = round(title_w + 2 * PAD)
    title_y = PAD + font["capHeight"] * title_s
    maker_y = title_y + ACE_GAP + font["capHeight"] * maker_s
    height = round(maker_y + PAD)
    title_end = len(title) * LETTER_DELAY + 0.5
    letters = "".join(
        f'<g transform="translate({PAD + x:.1f} {title_y:.1f})"><path class="l" '
        f'style="animation-delay:{i * LETTER_DELAY:.2f}s" '
        f'transform="scale({title_s:.5f} {-title_s:.5f})" d="{path}"/></g>'
        for i, (x, path) in enumerate(title)
    )
    maker_x = (width - maker_w) / 2
    small = "".join(
        f'<path transform="translate({maker_x + x:.1f} {maker_y:.1f}) '
        f'scale({maker_s:.5f} {-maker_s:.5f})" d="{path}"/>'
        for x, path in maker
    )
    rule = (
        f'<rect class="u" x="{PAD}" y="{title_y + RULE_DROP:.1f}" width="{title_w:.1f}" '
        f'height="{RULE_HEIGHT}" opacity=".5"/>'
    )
    style = (
        ".l{animation:rise .6s cubic-bezier(.2,.9,.3,1) both;transform-box:fill-box}"
        f".m{{animation:show .7s ease-out {title_end:.2f}s both}}"
        f".u{{animation:grow .7s cubic-bezier(.2,.9,.3,1) {title_end - 0.2:.2f}s both;"
        "transform-origin:left}"
        "@keyframes rise{from{opacity:0;translate:0 60px}to{opacity:1;translate:0 0}}"
        "@keyframes show{from{opacity:0}to{opacity:.8}}"
        "@keyframes grow{from{scale:0 1}to{scale:1 1}}"
    )
    content = f'{letters}{rule}<g class="m" opacity=".8">{small}</g>'
    return frame(width, height, background, ink, style, content)


def write_whole(path, text):
    """Writes to a temporary file beside `path` and renames it over, so a failed write never
    leaves half a banner."""
    handle, temporary = tempfile.mkstemp(dir=path.parent, suffix=".tmp")
    try:
        with os.fdopen(handle, "w", encoding="utf-8", newline="\n") as file:
            file.write(text)
            file.flush()
            os.fsync(file.fileno())
        os.replace(temporary, path)
    except BaseException:
        os.unlink(temporary)
        raise


def main():
    here = Path(__file__).parent
    font = json.loads((here / "bruno-ace-outlines.json").read_text(encoding="utf-8"))
    for name, (background, ink) in THEMES.items():
        write_whole(here / f"erpcraft-banner-ace-{name}.svg", ace_banner(font, background, ink))
        write_whole(here / f"erpcraft-banner-blocks-{name}.svg", blocks_banner(background, ink))


if __name__ == "__main__":
    main()
