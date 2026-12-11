// SPDX-License-Identifier: AGPL-3.0-only
// The top bar's brand and links on every docs page. A site put together without the blueprint
// (cargo xtask docs --reports-only) has no Blueprint or Dependency graph link.
import { withBase } from "lipian-labs-website/src/data/base.ts";

/** The docs page a header link stands for. */
export type NavItem = "home" | "blueprint" | "graph" | "report";

interface Link {
  item: NavItem | null;
  href: string;
  label: string;
  short?: string;
  needsBlueprint: boolean;
}

const LIPIAN_LABS = "https://lipian-labs.github.io/";

const LINKS: Link[] = [
  { item: "home", href: withBase(""), label: "Home", needsBlueprint: false },
  { item: "blueprint", href: withBase("blueprint/index.html"), label: "Blueprint", needsBlueprint: true },
  {
    item: "graph",
    href: withBase("blueprint/dep_graph_document.html"),
    label: "Dependency graph",
    short: "Graph",
    needsBlueprint: true,
  },
  {
    item: "report",
    href: withBase("report/run-report.html"),
    label: "Proof run report",
    short: "Report",
    needsBlueprint: false,
  },
  { item: null, href: LIPIAN_LABS, label: "Lipian Labs", short: "LL", needsBlueprint: false },
];

export const brand = { href: withBase(""), label: "ERPCraft", ariaLabel: "ERPCraft docs, home" };

/** The header's links, `current` marked, for a site with or without the blueprint. */
export function headerLinks(current: NavItem | null, hasBlueprint: boolean) {
  return LINKS.filter((link) => hasBlueprint || !link.needsBlueprint).map(({ item, href, label, short }) => ({
    href,
    label,
    short,
    current: item !== null && item === current,
  }));
}
