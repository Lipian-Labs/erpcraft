# Brand

The banner at the top of the repository's README: ERPCRAFT with BY LIPIAN LABS under it, in two designs. The README shows the Bruno Ace one; the pixel-block one is kept beside it.

| File | What it holds |
|---|---|
| `make-banner.py` | Draws all four banners; standard library only. Run `python docs/brand/make-banner.py` after changing it |
| `bruno-ace-outlines.json` | The outlines, widths and ink edges of the letters the banner uses, taken from the Bruno Ace typeface |
| `bruno-ace-OFL.txt` | The SIL Open Font License 1.1 as Bruno Ace ships it, which covers the outline data |
| `erpcraft-banner-ace-dark.svg`, `erpcraft-banner-ace-light.svg` | The Bruno Ace lettering as outlines: lime on ink for GitHub's dark theme, dark green on lime for the light theme |
| `erpcraft-banner-blocks-dark.svg`, `erpcraft-banner-blocks-light.svg` | The same words in pixel blocks on a 5 by 7 grid, in the same two colour pairs |

## How it works

GitHub removes scripts and styles from a README, so the movement is inside the image: every letter or block is a shape with a CSS animation in the SVG's own `<style>`. In the Bruno Ace banner the letters rise into place one by one, a rule draws under them and the second line fades in. In the block banner the blocks drop into place, left to right and bottom row first. Each plays once and then holds still. A reader who asked for reduced motion gets the finished picture with no movement. The README picks the dark or light file with a `<picture>` tag.

The banners hold shapes only, no font file. The script sets the letters by their ink, so the gaps look even, and adjusts two by hand: less after the C, which is open on the right, and more after the F, whose arm would run into the bar of the T.

The generated files are committed, because GitHub can only show a file that is in the repository. Change the script, not the SVGs.

## Credit

Bruno Ace: Copyright 2023 The Bruno Ace Project Authors (https://github.com/googlefonts/Bruno-ace), licensed under the SIL Open Font License, Version 1.1. `bruno-ace-outlines.json` holds outlines of thirteen of its letters and names that licence and copyright in its own `license` and `copyright` fields; the licence text is `bruno-ace-OFL.txt`.
