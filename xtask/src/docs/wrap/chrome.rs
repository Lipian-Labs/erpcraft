// SPDX-License-Identifier: AGPL-3.0-only
//! The markup every page shares: the header band, and the contents menu with its entries. It
//! is the same on every page, so the header and the menu never move between pages.

/// A link in the header: the route it is current on, where it goes from the site's root, its
/// label, and a short label for narrow screens.
struct NavLink {
    route: &'static str,
    href: &'static str,
    label: &'static str,
    short: Option<&'static str>,
}

const NAV_LINKS: [NavLink; 4] = [
    NavLink { route: "home", href: "index.html", label: "Home", short: None },
    NavLink { route: "blueprint", href: "blueprint/index.html", label: "Blueprint", short: None },
    NavLink {
        route: "graph",
        href: "blueprint/dep_graph_document.html",
        label: "Dependency graph",
        short: Some("Graph"),
    },
    NavLink {
        route: "report",
        href: "report/run-report.html",
        label: "Proof run report",
        short: Some("Report"),
    },
];
/// The routes a site without the blueprint has no link to.
const BLUEPRINT_ROUTES: [&str; 2] = ["blueprint", "graph"];
const SETTINGS_LINK: NavLink =
    NavLink { route: "settings", href: "settings.html", label: "Settings", short: None };

/// The contents button: three bars drawn in CSS, and a label shown on wide screens. Hidden
/// without JavaScript, when the contents sit in the page above the article instead.
const CONTENTS_BUTTON: &str = concat!(
    r#"<button type="button" class="k-contents-button" aria-controls="k-sidebar" "#,
    r#"aria-expanded="false" aria-label="Contents">"#,
    r#"<span class="k-bars" aria-hidden="true"></span>"#,
    r#"<span class="k-contents-label" aria-hidden="true">Contents</span></button>"#,
);
const CURRENT: &str = r#" aria-current="page""#;

/// The attribute that marks a link to the page being read.
fn current(is_current: bool) -> &'static str {
    if is_current { CURRENT } else { "" }
}

impl NavLink {
    fn label(&self) -> String {
        let Some(short) = self.short else {
            return self.label.to_owned();
        };
        let full = self.label;
        format!(r#"<span class="k-nav-full">{full}</span><span class="k-nav-short">{short}</span>"#)
    }

    fn item(&self, root: &str, route: &str) -> String {
        let (href, current, label) = (self.href, current(self.route == route), self.label());
        format!(r#"<li><a href="{root}{href}"{current}>{label}</a></li>"#)
    }
}

/// The header of a page on `route`, its links starting with `root` (`../` once per folder the
/// page is under).
pub(super) fn header(root: &str, route: &str, has_blueprint: bool) -> String {
    let items: String = NAV_LINKS
        .iter()
        .filter(|link| has_blueprint || !BLUEPRINT_ROUTES.contains(&link.route))
        .map(|link| link.item(root, route))
        .collect();
    let NavLink { href, label, .. } = SETTINGS_LINK;
    let current = current(SETTINGS_LINK.route == route);
    [
        "<a class=\"k-skip\" href=\"#k-main\">Skip to content</a>\n",
        "<header class=\"k-header\">",
        CONTENTS_BUTTON,
        &format!(r#"<a class="k-wordmark" href="{root}index.html">ERPCraft</a>"#),
        &format!(r#"<nav class="k-nav" aria-label="ERPCraft docs"><ul>{items}</ul></nav>"#),
        &format!(r#"<a class="k-action" href="{root}{href}"{current}>{label}</a>"#),
        "</header>\n",
    ]
    .concat()
}

/// The contents menu, titled `title`, around the list items `entries`.
pub(super) fn sidebar(title: &str, entries: &str) -> String {
    [
        &format!(r#"<aside id="k-sidebar" class="k-sidebar" aria-label="{title}">"#),
        &format!(r#"<div class="k-sidebar-head"><p class="k-sidebar-title">{title}</p>"#),
        r#"<button type="button" class="k-sidebar-close" aria-label="Close the contents menu">"#,
        "Close</button></div>",
        &format!("<ul class=\"k-toc\">{entries}</ul></aside>\n"),
    ]
    .concat()
}

/// One entry of the contents menu.
#[derive(Default)]
pub(super) struct TocEntry<'a> {
    /// Where the entry goes.
    pub(super) href: &'a str,
    /// Its label, as HTML.
    pub(super) label: &'a str,
    /// Whether it goes to the page being read.
    pub(super) is_current: bool,
    /// The list items under it, as HTML; empty for none.
    pub(super) children: &'a str,
}

impl<'a> TocEntry<'a> {
    /// An entry with no entries under it, not the current page.
    pub(super) fn link(href: &'a str, label: &'a str) -> Self {
        Self { href, label, ..Self::default() }
    }

    /// The entry as a list item.
    pub(super) fn html(&self) -> String {
        let Self { href, label, is_current, children } = *self;
        let current = current(is_current);
        let sub = if children.is_empty() {
            String::new()
        } else {
            format!(r#"<ul class="k-toc-sub">{children}</ul>"#)
        };
        format!(r#"<li><a href="{href}"{current}>{label}</a>{sub}</li>"#)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_marks_the_current_route_and_starts_links_at_the_root() {
        let header = header("../", "graph", true);
        assert!(header.starts_with("<a class=\"k-skip\" href=\"#k-main\">Skip to content</a>\n"));
        assert!(header.contains(r#"<a class="k-wordmark" href="../index.html">ERPCraft</a>"#));
        assert!(header.contains(concat!(
            r#"<li><a href="../blueprint/dep_graph_document.html" aria-current="page">"#,
            r#"<span class="k-nav-full">Dependency graph</span>"#,
            r#"<span class="k-nav-short">Graph</span></a></li>"#,
        )));
        assert_eq!(header.matches("aria-current").count(), 1);
        assert!(
            header.ends_with(
                "<a class=\"k-action\" href=\"../settings.html\">Settings</a></header>\n"
            )
        );
    }

    #[test]
    fn settings_is_marked_on_the_settings_page() {
        let header = header("", "settings", true);
        assert!(
            header.contains(r#"<a class="k-action" href="settings.html" aria-current="page">"#)
        );
    }

    #[test]
    fn a_site_without_the_blueprint_has_no_link_to_it() {
        let header = header("", "home", false);
        assert!(!header.contains("blueprint/"));
        assert!(header.contains(r#"<li><a href="index.html" aria-current="page">Home</a></li>"#));
        assert!(header.contains("report/run-report.html"));
    }

    #[test]
    fn the_sidebar_holds_its_title_twice_and_its_entries() {
        let sidebar = sidebar("On this page", "<li>one</li>");
        assert!(
            sidebar.starts_with(
                r#"<aside id="k-sidebar" class="k-sidebar" aria-label="On this page">"#
            )
        );
        assert!(sidebar.contains(r#"<p class="k-sidebar-title">On this page</p>"#));
        assert!(sidebar.ends_with("<ul class=\"k-toc\"><li>one</li></ul></aside>\n"));
    }

    #[test]
    fn an_entry_shows_its_children_only_when_it_has_some() {
        assert_eq!(TocEntry::link("#a", "A").html(), "<li><a href=\"#a\">A</a></li>");
        let entry =
            TocEntry { href: "s.html", label: "S", is_current: true, children: "<li>x</li>" };
        assert_eq!(
            entry.html(),
            r#"<li><a href="s.html" aria-current="page">S</a><ul class="k-toc-sub"><li>x</li></ul></li>"#
        );
    }
}
