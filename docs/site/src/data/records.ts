// SPDX-License-Identifier: AGPL-3.0-only
// The pages cargo xtask docs wrote into generated/ (xtask/src/docs/wrap/): for each blueprint
// page and report, its content (pages/<route>.html) and a record of what goes around it
// (pages/<route>.json); and site.json, the facts the landing page needs. The shapes here are the
// ones xtask's record.rs writes; change the two together.
import type { NavItem } from "./nav";

/** An entry of a page's contents menu. */
export interface Entry {
  href: string;
  /** The chapter's or theorem's number, if it has one. */
  number: string | null;
  label: string;
  /** Whether it is the page being read. */
  current: boolean;
  children: Entry[];
}

/** A file the page's own generator needs in its head, its address relative to the page. */
export type HeadItem = { stylesheet: string } | { script: string };

export interface PageRecord {
  title: string;
  /** Where the page is, without ".html": "blueprint/sect0001", "report/run-report". */
  route: string;
  kind: "blueprint" | "report";
  nav: Exclude<NavItem, "home">;
  contents: { title: string; entries: Entry[] };
  head: HeadItem[];
  /** The page needs the full width (the dependency graph). */
  wide: boolean;
  /** The page shows the run facts band. */
  facts: boolean;
}

export interface SiteFacts {
  /** Whether this build has the blueprint (not with --reports-only). */
  blueprint: boolean;
  /** The last proof run's facts, from reports/results.json. */
  facts: string[];
}

const RECORDS = import.meta.glob<PageRecord>("../../generated/pages/**/*.json", { eager: true, import: "default" });
const CONTENT = import.meta.glob<string>("../../generated/pages/**/*.html", {
  eager: true,
  query: "?raw",
  import: "default",
});
const SITE = import.meta.glob<SiteFacts>("../../generated/site.json", { eager: true, import: "default" });

const MISSING = "run cargo xtask docs, which writes docs/site/generated/ and then builds this site";

/** Every generated page: its record and its content. */
/** How the route of a folder's index page ends (blueprint/index). */
export const INDEX_SUFFIX = "/index";

/** Whether `route` is a folder's index page, which has a page route of its own. */
export function isIndexRoute(route: string): boolean {
  return route.endsWith(INDEX_SUFFIX);
}

export function pages(): { record: PageRecord; content: string }[] {
  return Object.entries(RECORDS).map(([path, record]) => {
    const content = CONTENT[path.replace(/\.json$/, ".html")];
    if (content === undefined) {
      throw new Error(`${path} has no content beside it: ${MISSING}`);
    }
    return { record, content };
  });
}

/** What the landing page and the facts band need. */
export function siteFacts(): SiteFacts {
  const facts = Object.values(SITE)[0];
  if (!facts) {
    throw new Error(`docs/site/generated/site.json is missing: ${MISSING}`);
  }
  return facts;
}
