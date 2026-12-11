// SPDX-License-Identifier: AGPL-3.0-only
// licences.txt: the licence of everything the built site carries that ERPCraft did not write,
// read at build time from where it came from: the Lipian Labs website's shell and its fonts
// (lipian-labs-website), Motion, and the docs' own code fonts (docs/style/fonts/). The build
// runs in docs/site (cargo xtask docs runs npm there), which the paths start from.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

const MODULES = join(process.cwd(), "node_modules");
const WEBSITE = join(MODULES, "lipian-labs-website");
const DOCS_FONTS = join(process.cwd(), "..", "style", "fonts");
const RULE = "=".repeat(78);

/** The text of the first of `names` in `folder`. */
function firstOf(folder: string, names: string[]): string {
  const found = names.map((name) => join(folder, name)).find((path) => existsSync(path));
  if (!found) {
    throw new Error(`No licence (${names.join(", ")}) in ${folder}: run npm ci in docs/site.`);
  }
  return readFileSync(found, "utf8");
}

function part(title: string, text: string): string {
  return `${RULE}\n${title}\n${RULE}\n\n${text.trim()}\n\n`;
}

function websiteFonts(): string[] {
  const fonts = join(WEBSITE, "src", "fonts");
  return readdirSync(fonts)
    .sort()
    .map((name) => part(`Font in ${name}/ (from the Lipian Labs website)`, firstOf(join(fonts, name), ["OFL.txt"])));
}

function docsFonts(): string[] {
  return readdirSync(DOCS_FONTS)
    .filter((name) => name.startsWith("OFL"))
    .sort()
    .map((name) => part(`Code font (${name})`, readFileSync(join(DOCS_FONTS, name), "utf8")));
}

export function GET(): Response {
  const text = [
    "The ERPCraft docs site is licensed under the GNU Affero General Public License, version 3 only:\n" +
      "https://github.com/lipian-labs/erpcraft/blob/develop/LICENSE\n" +
      "It is built with these, under their own licences.\n\n",
    part(
      "The page shell: layout, top bar, settings, styles and scripts (the Lipian Labs website)",
      firstOf(WEBSITE, ["LICENSE", "LICENSE.md"]),
    ),
    part("Motion (motion.dev), the animations", firstOf(join(MODULES, "motion"), ["LICENSE.md", "LICENSE"])),
    ...websiteFonts(),
    ...docsFonts(),
  ].join("");
  return new Response(text, { headers: { "Content-Type": "text/plain; charset=utf-8" } });
}
