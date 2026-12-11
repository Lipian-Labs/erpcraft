// SPDX-License-Identifier: AGPL-3.0-only
//! One page's record: what the docs site needs to show a page plasTeX or Quarto wrote inside the
//! shared layout (`docs/site/src/data/records.ts`, `PageRecord`), and the page's content, the
//! body without the generator's own navigation. The layout around it is the site's.

use serde_json::{Value, json};

use super::blueprint::{Blueprint, blueprint_body};
use super::contents::Contents;
use super::error::WrapError;
use super::head::{Head, HeadItem, head};
use super::html_text::plain_text;
use super::report::{report_contents, without_scripts};
use super::scan::Cursor;

const GRAPH_PAGE: &str = "dep_graph_document.html";
const BODY_START: &str = "<body";
const BODY_END: &str = "</body>";

/// Which generator wrote a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// plasTeX: a page of `blueprint/`.
    Blueprint,
    /// Quarto: a page of `report/`.
    Report,
}

/// A page as the docs site shows it.
#[derive(Debug)]
pub(super) struct Record {
    /// Where the page is, its path without `.html`.
    pub(super) route: String,
    pub(super) title: String,
    pub(super) kind: Kind,
    /// The header link that is current on it: `blueprint`, `graph` or `report`.
    pub(super) nav: &'static str,
    pub(super) contents: Contents,
    pub(super) head: Head,
    /// The page's content, the HTML put in the layout's article.
    pub(super) body: String,
}

impl Record {
    /// The record as the docs site reads it, without the content (saved beside it).
    pub(super) fn to_json(&self) -> Value {
        let head: Vec<Value> = self.head.items.iter().map(HeadItem::to_json).collect();
        let kind = match self.kind {
            Kind::Blueprint => "blueprint",
            Kind::Report => "report",
        };
        json!({
            "title": self.title,
            "route": self.route,
            "kind": kind,
            "nav": self.nav,
            "contents": self.contents.to_json(),
            "head": head,
            // The dependency graph takes the full width; the reports show the run facts band.
            "wide": self.nav == "graph",
            "facts": self.kind == Kind::Report,
        })
    }
}

/// The kind of the page at `path` and its current header link, or none for a page the docs site
/// does not show.
fn place(path: &str) -> Option<(Kind, &'static str)> {
    let (folder, name) = path.split_once('/')?;
    match folder {
        "blueprint" if name == GRAPH_PAGE => Some((Kind::Blueprint, "graph")),
        "blueprint" => Some((Kind::Blueprint, "blueprint")),
        "report" => Some((Kind::Report, "report")),
        _ => None,
    }
}

/// The content of `page` between its first `<body ...>` and its last `</body>`.
fn body(page: &str) -> Option<&str> {
    let start = page.find(BODY_START)?;
    let mut cursor = Cursor::at(page, start)?;
    cursor.word(BODY_START)?;
    cursor.run(|character| character != '>');
    cursor.word(">")?;
    cursor.rest().rsplit_once(BODY_END).map(|(body, _)| body)
}

/// The plain text of the first `<title>` of `page`.
fn title(page: &str) -> Result<String, WrapError> {
    let (_, from) = page.split_once("<title>").ok_or(WrapError::Missing("<title>"))?;
    let (title, _) = from.split_once("</title>").ok_or(WrapError::Missing("<title>"))?;
    plain_text(title)
}

/// The record of `page`, the page at `path` in the generated site (`/` between the parts), on a
/// site whose blueprint is `blueprint`, if it has one.
pub(super) fn record(
    page: &str,
    path: &str,
    blueprint: Option<&Blueprint>,
) -> Result<Record, WrapError> {
    let (kind, nav) = place(path).ok_or(WrapError::Missing("place in the site"))?;
    let route = path.strip_suffix(".html").ok_or(WrapError::Missing(".html ending"))?.to_owned();
    let title = title(page)?;
    let html = body(page).ok_or(WrapError::Missing("<body>"))?;
    let (contents, body, head) = match kind {
        Kind::Blueprint => {
            let blueprint = blueprint.ok_or(WrapError::Missing("blueprint"))?;
            let name = path.rsplit('/').next().unwrap_or(path);
            let (contents, body) = blueprint_body(name, html, blueprint)?;
            (contents, body, head(page, &route)?)
        }
        Kind::Report => (report_contents(html)?, without_scripts(html)?, Head::default()),
    };
    Ok(Record { route, title, kind, nav, contents, head, body })
}

#[cfg(test)]
mod tests {
    use super::super::blueprint::chapters;
    use super::super::lean_names::LeanSources;
    use super::*;

    const OVERVIEW: &str = include_str!("fixtures/pages/blueprint/index.html");
    const CHAPTER: &str = include_str!("fixtures/pages/blueprint/sect0001.html");
    const GRAPH: &str = include_str!("fixtures/pages/blueprint/dep_graph_document.html");
    const REPORT: &str = include_str!("fixtures/pages/report/run-report.html");
    const POSTING: &str = concat!(
        "https://github.com/lipian-labs/erpcraft/blob/develop/",
        "erpcraft-spec/ERPCraftSpec/Journal.lean#L12",
    );

    fn blueprint() -> Blueprint {
        Blueprint {
            chapters: chapters(OVERVIEW).unwrap(),
            sources: LeanSources::from([("ERPCraft.Posting".to_owned(), POSTING.to_owned())]),
        }
    }

    /// The labels of `entries`, a JSON list of contents entries.
    fn labels(entries: &Value) -> Vec<&str> {
        entries.as_array().unwrap().iter().map(|entry| entry["label"].as_str().unwrap()).collect()
    }

    #[test]
    fn a_chapter_becomes_a_record_and_a_body_without_plastex_navigation() {
        let record = record(CHAPTER, "blueprint/sect0001.html", Some(&blueprint())).unwrap();
        let json = record.to_json();
        assert_eq!(json["title"], "Journal balance");
        assert_eq!(json["route"], "blueprint/sect0001");
        assert_eq!((&json["kind"], &json["nav"]), (&json!("blueprint"), &json!("blueprint")));
        assert_eq!(json["head"], json!([{"stylesheet": "styles/blueprint.css"}]));
        assert_eq!((&json["wide"], &json["facts"]), (&json!(false), &json!(false)));
        let entries = &json["contents"]["entries"];
        let expected =
            ["Overview", "Journal balance", "Rounding & allocation", "Print version (PDF)"];
        assert_eq!(labels(entries), expected);
        let chapter = &entries[1];
        assert_eq!((&chapter["number"], &chapter["current"]), (&json!("1"), &json!(true)));
        assert_eq!(labels(&chapter["children"]), ["Posting & journal", "Theorem"]);
        let body = &record.body;
        // plasTeX's page header goes; the header inside a Lean pop-up stays.
        assert!(!body.contains("doc_title") && !body.contains("prev_up_next"), "{body}");
        assert!(body.contains(&format!("<a href=\"{POSTING}\" class=\"lean_decl\">")), "{body}");
        assert!(body.contains("<script type=\"text/javascript\" src=\"js/plastex.js\"></script>"));
    }

    #[test]
    fn the_graph_takes_the_full_width_and_loses_its_own_stylesheet() {
        let path = "blueprint/dep_graph_document.html";
        let record = record(GRAPH, path, Some(&blueprint())).unwrap();
        let json = record.to_json();
        assert_eq!((&json["nav"], &json["wide"]), (&json!("graph"), &json!(true)));
        assert_eq!(json["head"], json!([]));
        assert!(record.body.contains("<div id=\"graph\"></div>"));
    }

    #[test]
    fn a_report_has_its_sections_as_contents_the_facts_band_and_no_scripts() {
        let record = record(REPORT, "report/run-report.html", None).unwrap();
        let json = record.to_json();
        assert_eq!(json["title"], "Proof run report");
        assert_eq!((&json["kind"], &json["facts"]), (&json!("report"), &json!(true)));
        assert_eq!(json["contents"]["title"], "On this page");
        let entries = &json["contents"]["entries"];
        assert_eq!(labels(entries), ["The run", "Layers"]);
        let layers = labels(&entries[1]["children"]);
        assert_eq!(layers, ["Lean model: lake build & the name check", "Verus"]);
        assert!(!record.body.contains("<script"));
        assert!(record.body.contains("id=\"title-block-header\""));
    }

    #[test]
    fn a_page_of_another_shape_or_place_is_refused() {
        let refused = |page: &str, path: &str| match record(page, path, None).unwrap_err() {
            WrapError::Missing(part) => part,
            other => panic!("{other}"),
        };
        let page = "<head><title>T</title></head><body></body>";
        assert_eq!(refused(page, "index.html"), "place in the site");
        assert_eq!(refused(page, "style/x.html"), "place in the site");
        assert_eq!(refused(page, "report/x.htm"), ".html ending");
        assert_eq!(refused("<head></head><body></body>", "report/r.html"), "<title>");
        assert_eq!(refused("<head><title>T</title></head><p>open", "report/r.html"), "<body>");
        assert_eq!(refused(page, "report/r.html"), "sections");
        assert_eq!(refused(page, "blueprint/index.html"), "blueprint");
    }

    #[test]
    fn the_body_runs_from_the_first_opening_tag_to_the_last_closing_one() {
        let page = "<body id=\"b\"><code>&lt;/body&gt;</code> </body> <!-- </body> -->";
        assert_eq!(body(page), Some("<code>&lt;/body&gt;</code> </body> <!-- "));
    }
}
