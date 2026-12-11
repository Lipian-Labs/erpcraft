// SPDX-License-Identifier: AGPL-3.0-only
// The docs site: static pages under https://lipian-labs.github.io/erpcraft/, in the Lipian Labs
// website's shell, which comes from the lipian-labs-website package (package.json). cargo xtask
// docs writes the pages' content into generated/ and runs this build (README.md).
import { existsSync, readdirSync, renameSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { defineConfig } from "astro/config";

const PAGE = ".html";

// With build.format "file" Astro writes a folder's index page beside the folder (blueprint.html),
// but the pages in the folder link to it as index.html, as plasTeX wrote them. After the build,
// every such page moves into its folder (blueprint/index.html).
function moveFolderIndexes(folder) {
  for (const name of readdirSync(folder)) {
    const path = join(folder, name);
    if (statSync(path).isDirectory()) {
      moveFolderIndexes(path);
      continue;
    }
    const twin = path.slice(0, -PAGE.length);
    const isFolderIndex = name.endsWith(PAGE) && existsSync(twin) && statSync(twin).isDirectory();
    if (isFolderIndex && !existsSync(join(twin, "index.html"))) {
      renameSync(path, join(twin, "index.html"));
    }
  }
}

const folderIndexes = {
  name: "erpcraft-folder-indexes",
  hooks: {
    "astro:build:done": ({ dir }) => moveFolderIndexes(fileURLToPath(dir)),
  },
};

export default defineConfig({
  output: "static",
  integrations: [folderIndexes],
  site: "https://lipian-labs.github.io",
  // The site is served under /erpcraft/, on GitHub Pages and by cargo xtask docs --serve alike.
  base: "/erpcraft/",
  // The blueprint's own files (its scripts, the graph's WebAssembly, the PDF), copied by xtask.
  publicDir: "./generated/public",
  build: {
    // blueprint/sect0001.html, as plasTeX names its pages, so their relative links keep working.
    format: "file",
    // As on the website: styles in files, so no page needs an inline style.
    inlineStylesheets: "never",
  },
  vite: {
    // The shell is TypeScript and Astro source: compile it with the site.
    ssr: {
      noExternal: ["lipian-labs-website"],
    },
    build: {
      // As on the website: never inline a script, a font or an image into a page.
      assetsInlineLimit: 0,
    },
  },
});
