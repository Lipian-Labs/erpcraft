// SPDX-License-Identifier: AGPL-3.0-only
//! Wraps one page: its head, and its body inside the shared header and the scroll region with
//! the contents menu, the article column and, on the landing page and the reports, the run
//! facts band. The markup around the article is the same on every page; only the menu's
//! entries change.

use super::blueprint::{Blueprint, blueprint_body};
use super::chrome::header;
use super::error::WrapError;
use super::facts::ticker;
use super::head::with_head;
use super::report::report_sidebar;
use super::scan::Cursor;
use super::site_pages::{site_sidebar, without_blueprint};

const WRAPPED_MARK: &str = "class=\"k-header\"";
const GRAPH_PAGE: &str = "dep_graph_document.html";
const BODY_START: &str = "<body";
const BODY_END: &str = "</body>";

/// What the pages of one site share.
pub(super) struct Site {
    /// The blueprint's chapters and Lean names; none for a site put together without it.
    pub(super) blueprint: Option<Blueprint>,
    /// The run facts, as list items.
    pub(super) chips: String,
}

/// Which generator wrote a page.
#[derive(Debug, PartialEq)]
enum Kind {
    /// plasTeX: a page of `blueprint/`.
    Blueprint,
    /// Quarto: a page of `report/`.
    Report,
    /// Neither: the landing page or settings.
    Site,
}

impl Kind {
    fn stylesheet(&self) -> &'static str {
        match self {
            Self::Blueprint => "erpcraft-blueprint.css",
            Self::Report => "erpcraft-report.css",
            Self::Site => "erpcraft-site.css",
        }
    }
}

/// Where a page is in the site.
#[derive(Debug, PartialEq)]
struct Place<'a> {
    /// `../` once for each folder the page is under: what its links to the site start with.
    root: String,
    /// The header link that is current on it (`home`, `blueprint`, `graph`, `report`,
    /// `settings`).
    route: String,
    kind: Kind,
    /// The page's file name.
    name: &'a str,
}

/// The place of the page at `path`, its path in the site with `/` between the parts.
fn place(path: &str) -> Place<'_> {
    let parts: Vec<&str> = path.split('/').collect();
    let root = "../".repeat(parts.len().saturating_sub(1));
    let name = parts.last().copied().unwrap_or(path);
    let (route, kind) = match parts.first().copied() {
        Some("blueprint") if name == GRAPH_PAGE => ("graph".to_owned(), Kind::Blueprint),
        Some("blueprint") => ("blueprint".to_owned(), Kind::Blueprint),
        Some("report") => ("report".to_owned(), Kind::Report),
        _ => (path.strip_suffix(".html").unwrap_or(path).replace("index", "home"), Kind::Site),
    };
    Place { root, route, kind, name }
}

/// A page cut at its body: what is before it, its opening tag, its content, and what follows
/// its closing tag.
struct Cut<'a> {
    before: &'a str,
    open: &'a str,
    body: &'a str,
    after: &'a str,
}

/// Cuts `page` at its first `<body ...>` and its last `</body>`.
fn cut(page: &str) -> Option<Cut<'_>> {
    let start = page.find(BODY_START)?;
    let mut cursor = Cursor::at(page, start)?;
    cursor.word(BODY_START)?;
    cursor.run(|character| character != '>');
    cursor.word(">")?;
    let (body, after) = cursor.rest().rsplit_once(BODY_END)?;
    Some(Cut { before: page.get(..start)?, open: page.get(start..cursor.position())?, body, after })
}

/// The contents menu and the body of a page, each kind made its own way.
fn menu_and_body(
    place: &Place<'_>,
    body: &str,
    site: &Site,
) -> Result<(String, String), WrapError> {
    match place.kind {
        Kind::Blueprint => {
            let blueprint = site.blueprint.as_ref().ok_or(WrapError::Missing("blueprint"))?;
            blueprint_body(place.name, body, blueprint)
        }
        Kind::Report => Ok((report_sidebar(body)?, body.to_owned())),
        Kind::Site if place.route == "home" && site.blueprint.is_none() => {
            site_sidebar(&without_blueprint(body)?)
        }
        Kind::Site => site_sidebar(body),
    }
}

/// The wrapped form of `page`, the page at `path` in the site (`/` between the parts).
pub(super) fn wrap_page(page: &str, path: &str, site: &Site) -> Result<String, WrapError> {
    if page.contains(WRAPPED_MARK) {
        return Err(WrapError::AlreadyWrapped);
    }
    let place = place(path);
    let page = with_head(page, &place.root, place.kind.stylesheet())?;
    let Cut { before, open, body, after } = cut(&page).ok_or(WrapError::Missing("<body>"))?;
    let (side, body) = menu_and_body(&place, body, site)?;
    let (root, route) = (place.root.as_str(), place.route.as_str());
    let wide = if route == "graph" { " k-article--wide" } else { "" };
    let band =
        if matches!(route, "home" | "report") { ticker(&site.chips, root) } else { String::new() };
    // tabindex="-1": erpcraft-theme.js gives the region the focus when a scrolling key is pressed.
    Ok([
        before,
        open,
        "\n",
        &header(root, route, site.blueprint.is_some()),
        "<div class=\"k-scroll\" id=\"k-scroll\" tabindex=\"-1\">\n<div class=\"k-layout\">\n",
        &side,
        "<div class=\"k-main\" id=\"k-main\" tabindex=\"-1\">",
        &format!("<div class=\"k-article{wide}\">"),
        &body,
        "</div></div>\n</div>\n",
        &band,
        "</div>\n",
        BODY_END,
        after,
    ]
    .concat())
}

#[cfg(test)]
mod tests {
    use super::super::blueprint::chapters;
    use super::super::facts::chips;
    use super::super::lean_names::LeanSources;
    use super::*;

    /// A page in `fixtures/pages/`, with its path in the site, and its wrapped form in the
    /// folder named: what the Python wrapper this module replaced wrote for it.
    macro_rules! page {
        ($wrapped:literal, $path:literal) => {
            (
                $path,
                include_str!(concat!("fixtures/pages/", $path)),
                include_str!(concat!("fixtures/", $wrapped, "/", $path)),
            )
        };
    }

    const WITH_BLUEPRINT: [(&str, &str, &str); 6] = [
        page!("wrapped", "index.html"),
        page!("wrapped", "settings.html"),
        page!("wrapped", "blueprint/index.html"),
        page!("wrapped", "blueprint/sect0001.html"),
        page!("wrapped", "blueprint/dep_graph_document.html"),
        page!("wrapped", "report/run-report.html"),
    ];
    const REPORTS_ONLY: [(&str, &str, &str); 3] = [
        page!("wrapped-reports-only", "index.html"),
        page!("wrapped-reports-only", "settings.html"),
        page!("wrapped-reports-only", "report/run-report.html"),
    ];
    const POSTING: &str = "https://github.com/lipian-labs/erpcraft/blob/develop/erpcraft-spec/ERPCraftSpec/Journal.lean#L12";

    fn site(has_blueprint: bool) -> Site {
        let blueprint = has_blueprint.then(|| Blueprint {
            chapters: chapters(include_str!("fixtures/pages/blueprint/index.html")).unwrap(),
            sources: LeanSources::from([("ERPCraft.Posting".to_owned(), POSTING.to_owned())]),
        });
        Site { blueprint, chips: chips(include_str!("fixtures/results.json")).unwrap() }
    }

    #[test]
    fn every_kind_of_page_is_wrapped_as_the_python_wrapper_wrapped_it() {
        let site = site(true);
        for (path, page, wrapped) in WITH_BLUEPRINT {
            assert_eq!(wrap_page(page, path, &site).unwrap(), wrapped, "{path}");
        }
    }

    #[test]
    fn a_site_without_the_blueprint_is_wrapped_as_the_python_wrapper_wrapped_it() {
        let site = site(false);
        for (path, page, wrapped) in REPORTS_ONLY {
            assert_eq!(wrap_page(page, path, &site).unwrap(), wrapped, "{path}");
        }
        let landing = wrap_page(REPORTS_ONLY[0].1, "index.html", &site).unwrap();
        assert!(landing.contains("The blueprint is not in this copy of the site"));
        assert!(!landing.contains("Dependency graph") && !landing.contains("blueprint/"));
    }

    #[test]
    fn the_wrapped_pages_have_the_parts_in_their_places() {
        let site = site(true);
        let wrap = |index: usize| {
            let (path, page, _) = WITH_BLUEPRINT[index];
            wrap_page(page, path, &site).unwrap()
        };
        let (landing, settings, graph, report) = (wrap(0), wrap(1), wrap(4), wrap(5));
        assert!(landing.contains("<head>\n<script src=\"style/erpcraft-theme.js\"></script>"));
        assert!(
            landing.contains("<script defer src=\"style/erpcraft-backdrop.js\"></script>\n</head>")
        );
        assert!(landing.contains("<div class=\"k-scroll\" id=\"k-scroll\" tabindex=\"-1\">"));
        assert!(landing.contains("k-ticker") && report.contains("k-ticker"));
        assert!(!settings.contains("k-ticker") && !graph.contains("k-ticker"));
        assert!(graph.contains("<div class=\"k-article k-article--wide\">"));
        assert!(graph.contains("href=\"../style/erpcraft-blueprint.css\""));
        assert!(report.contains("<body class=\"fullcontent quarto-light\">\n<a class=\"k-skip\""));
        assert!(report.ends_with("</div>\n</body></html>\n"));
    }

    #[test]
    fn a_page_has_its_place_by_its_path() {
        let place_of = |path| {
            let Place { root, route, kind, name } = place(path);
            (root, route, kind, name)
        };
        let text = |root: &str, route: &str| (root.to_owned(), route.to_owned());
        let (root, route) = text("", "home");
        assert_eq!(place_of("index.html"), (root, route, Kind::Site, "index.html"));
        let (root, route) = text("", "settings");
        assert_eq!(place_of("settings.html"), (root, route, Kind::Site, "settings.html"));
        let (root, route) = text("../", "blueprint");
        assert_eq!(
            place_of("blueprint/sect0001.html"),
            (root, route, Kind::Blueprint, "sect0001.html")
        );
        let (root, route) = text("../", "graph");
        assert_eq!(
            place_of("blueprint/dep_graph_document.html"),
            (root, route, Kind::Blueprint, GRAPH_PAGE)
        );
        let (root, route) = text("../../", "report");
        assert_eq!(place_of("report/deep/x.html"), (root, route, Kind::Report, "x.html"));
    }

    #[test]
    fn a_page_is_wrapped_once_only() {
        let site = site(true);
        let (path, page, _) = WITH_BLUEPRINT[1];
        let wrapped = wrap_page(page, path, &site).unwrap();
        let error = wrap_page(&wrapped, path, &site).unwrap_err();
        assert!(matches!(error, WrapError::AlreadyWrapped), "{error}");
    }

    #[test]
    fn a_page_of_another_shape_is_refused() {
        let site = site(false);
        let refused = |page: &str, path: &str| match wrap_page(page, path, &site).unwrap_err() {
            WrapError::Missing(part) => part,
            other => panic!("{other}"),
        };
        assert_eq!(refused("<html><body></body></html>", "index.html"), "<head>");
        assert_eq!(refused("<html><head></head><p>no body</p></html>", "index.html"), "<body>");
        assert_eq!(refused("<head></head><body><p>open", "settings.html"), "<body>");
        assert_eq!(refused("<head></head><body></body>", "settings.html"), "page sections");
        assert_eq!(refused("<head></head><body></body>", "report/r.html"), "sections");
        assert_eq!(refused("<head></head><body></body>", "blueprint/index.html"), "blueprint");
    }

    #[test]
    fn the_body_runs_from_the_first_opening_tag_to_the_last_closing_one() {
        let page = "<head></head><body id=\"b\"><nav class=\"k-page-sections\"><ul></ul></nav>\
                    <code>&lt;/body&gt;</code> </body> <!-- </body> -->";
        let wrapped = wrap_page(page, "settings.html", &site(true)).unwrap();
        assert!(wrapped.contains(
            "<div class=\"k-article\"><code>&lt;/body&gt;</code> </body> <!-- </div></div>"
        ));
        assert!(wrapped.ends_with("</div>\n</body> -->"));
    }
}
