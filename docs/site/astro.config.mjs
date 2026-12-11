// SPDX-License-Identifier: AGPL-3.0-only
// The docs site: static pages under https://lipian-labs.github.io/erpcraft/, in the Lipian Labs
// website's shell, which comes from the lipian-labs-website package (package.json). cargo xtask
// docs writes the pages' content into generated/ and runs this build (README.md).
import { defineConfig } from "astro/config";

export default defineConfig({
  output: "static",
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
