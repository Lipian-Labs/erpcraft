# Motion (vendored)

[Motion](https://motion.dev) 15.0.2, the animation library, as its npm package ships it for a plain `<script>` tag: `dist/motion.js` from `motion-15.0.2.tgz` (https://registry.npmjs.org/motion/-/motion-15.0.2.tgz), unchanged but for two comment lines put before it: its SPDX tag (MIT) and copyright. It defines one global, `Motion`. MIT licence, Copyright (c) 2024 Motion B.V.: see `LICENSE.md`, which is copied into the site with it.

| File | What it holds |
|---|---|
| `motion.js` | The library, 207 KB (71 KB gzipped). SHA-256 `5cbd7c2684f855b92b53de792aec7f69962a950e8b36a65753a94c703950cdbf`; without its first two lines, `e336d2b1d398ebd0255fe3ec26eb2fceac9bae15bd3dd4b9193801e1bd2145a3`, the package's own |
| `LICENSE.md` | Motion's MIT licence |

Only `../../erpcraft-motion.js` uses it. To update: `npm pack motion@<version>`, copy `package/dist/motion.js` and `package/LICENSE.md` here, put the two header lines back before the library, and change the version, size and hashes above.

This is a stopgap: when the docs move into the Rust app built to WebAssembly, the animations move with them and this folder goes.
