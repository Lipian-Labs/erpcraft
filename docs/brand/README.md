# Brand

The banner at the top of the repository's README: ERPCRAFT in pixel blocks on a 5 by 7 grid, with BY LIPIAN LABS under it.

| File | What it holds |
|---|---|
| `make-banner.py` | Draws both banners; standard library only. Run `python docs/brand/make-banner.py` after changing it |
| `erpcraft-banner-dark.svg` | Ink background, lime blocks: shown to a reader on GitHub's dark theme |
| `erpcraft-banner-light.svg` | Lime background, dark green blocks: shown on the light theme |

## How it works

GitHub removes scripts and styles from a README, so the movement is inside the image: each block is a rectangle with a CSS animation in the SVG's own `<style>`. The blocks drop into place once, left to right and bottom row first, then the second line fades in and everything holds still. A reader who asked for reduced motion gets the finished picture with no movement. The README picks the dark or light file with a `<picture>` tag.

The generated files are committed, because GitHub can only show a file that is in the repository. Change the script, not the SVGs.
