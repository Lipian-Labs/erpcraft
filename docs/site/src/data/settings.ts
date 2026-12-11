// SPDX-License-Identifier: AGPL-3.0-only
// The docs site's settings: the website's, with the backgrounds the docs offer, and one of the
// docs' own, Code font. The website's keep their storage keys, so a choice made on the website
// applies here and the other way round (both are on lipian-labs.github.io).
import { shellSettings } from "lipian-labs-website/src/data/settings.ts";
import type { Setting } from "lipian-labs-website/src/data/settings.ts";

const codeFont: Setting = {
  name: "codeFont",
  key: "erpcraft-docs-code-font",
  attribute: "data-code-font",
  legend: "Code font",
  choices: [
    { value: "plex", label: "IBM Plex Mono", note: "Open letters, made for reading" },
    { value: "jetbrains", label: "JetBrains Mono", note: "Tall letters, made for code" },
    { value: "system", label: "System", note: "This device's own monospace face" },
  ],
  fallback: "plex",
  sample: "plain",
  withoutScripts: true,
};

// The 3D backgrounds and the Image are drawn in the website's hero, which a docs page has not.
export const docsSettings: Setting[] = shellSettings({
  choose: { backdrop: { values: ["grid", "shimmer", "off"], fallback: "grid" } },
  extra: [codeFont],
});
