// SPDX-License-Identifier: AGPL-3.0-only
//! Blueprint pages, written by plasTeX: the chapter list read from the overview, plasTeX's own
//! navigation removed, and a contents menu of the chapters with the current chapter's theorems.

use super::chrome::{TocEntry, sidebar};
use super::error::WrapError;
use super::html_text::{escaped, plain_text};
use super::lean_links::with_source_links;
use super::lean_names::LeanSources;
use super::scan::{Cursor, first_between, is_space, matches, replaced};

const OVERVIEW: &str = "index.html";
const PRINT_VERSION: &str = "print.pdf";
const CHAPTER_LIST_START: &str = "<nav class=\"toc\">";
const NEIGHBOURS_START: &str = "<nav class=\"prev_up_next\">";
const NAV_END: &str = "</nav>";
/// What the class of a theorem's box ends with, after the kind (`theorem`, `definition`, ...).
const THEOREM_BOX: &str = "_thmwrapper";

/// What every blueprint page's menu and links are made from.
pub(super) struct Blueprint {
    /// The chapters, in the overview's order.
    pub(super) chapters: Vec<Chapter>,
    /// Where each Lean declaration is on GitHub.
    pub(super) sources: LeanSources,
}

/// A chapter of the blueprint.
#[derive(Debug, PartialEq)]
pub(super) struct Chapter {
    /// Its page, next to the overview.
    href: String,
    /// Its number, as plasTeX shows it.
    number: String,
    /// Its title, as plain text.
    title: String,
}

/// The chapters listed in the blueprint's overview page.
pub(super) fn chapters(overview: &str) -> Result<Vec<Chapter>, WrapError> {
    let list = overview.split_once(CHAPTER_LIST_START).map_or(overview, |(_, after)| after);
    let list = list.split_once(NAV_END).map_or(list, |(before, _)| before);
    let found = matches(list, "<a href=\"", chapter_link);
    if found.is_empty() {
        return Err(WrapError::Missing("chapter list"));
    }
    found.into_iter().map(|link| link.value).collect()
}

fn chapter_link(cursor: &mut Cursor<'_>) -> Option<Result<Chapter, WrapError>> {
    cursor.word("sect")?;
    let digits = cursor.run(|character| character.is_ascii_digit());
    if digits.is_empty() {
        return None;
    }
    cursor.word(".html\"><span class=\"toc_ref\">")?;
    let number = cursor.run(|character| character != '<');
    cursor.word("</span>")?;
    cursor.space();
    cursor.word("<span class=\"toc_entry\">")?;
    let title = cursor.until("</span></a>")?;
    Some(plain_text(title).map(|title| Chapter {
        href: format!("sect{digits}.html"),
        number: number.trim_matches(is_space).to_owned(),
        title,
    }))
}

/// A theorem, definition or the like on a chapter's page.
struct Theorem<'a> {
    anchor: &'a str,
    /// What it is: "Theorem", "Definition".
    caption: &'a str,
    /// Its number, if it has one.
    label: Option<&'a str>,
    /// Its own title, if it has one.
    title: Option<&'a str>,
}

/// A theorem's box, from after `<div class="`: every kind the class could name is tried, the
/// longest first.
fn theorem<'a>(cursor: &mut Cursor<'a>) -> Option<Theorem<'a>> {
    let mut ahead = *cursor;
    let class = ahead.run(|character| character.is_alphanumeric() || character == '_');
    for (end, _) in class.rmatch_indices(THEOREM_BOX) {
        let Some(kind) = class.get(..end).filter(|kind| !kind.is_empty()) else {
            continue;
        };
        let mut attempt = *cursor;
        attempt.word(kind)?;
        attempt.word(THEOREM_BOX)?;
        if let Some(found) = theorem_of_kind(&mut attempt, kind) {
            *cursor = attempt;
            return Some(found);
        }
    }
    None
}

fn theorem_of_kind<'a>(cursor: &mut Cursor<'a>, kind: &str) -> Option<Theorem<'a>> {
    cursor.run(|character| character != '"');
    cursor.word("\" id=\"")?;
    let anchor = cursor.run(|character| character != '"');
    if anchor.is_empty() {
        return None;
    }
    cursor.word("\">")?;
    cursor.space();
    cursor.word(&format!("<div class=\"{kind}_thmheading\">"))?;
    cursor.space();
    cursor.word(&format!("<span class=\"{kind}_thmcaption\">"))?;
    let caption = cursor.until("</span>")?;
    cursor.space();
    let label = cursor.between(&format!("<span class=\"{kind}_thmlabel\">"), "</span>");
    cursor.space();
    let title = cursor.between(&format!("<span class=\"{kind}_thmtitle\">"), "</span>");
    Some(Theorem { anchor, caption, label, title })
}

/// The menu entries for the theorems on `page`.
fn theorem_entries(page: &str) -> Result<String, WrapError> {
    let mut entries = String::new();
    for found in matches(page, "<div class=\"", theorem) {
        let Theorem { anchor, caption, label, title } = found.value;
        let mut name = plain_text(title.unwrap_or(""))?;
        if name.is_empty() {
            name = plain_text(caption)?;
        }
        let number = match label.filter(|label| !label.is_empty()) {
            Some(label) => format!("<span class=\"k-toc-num\">{}</span> ", plain_text(label)?),
            None => String::new(),
        };
        let (href, label) = (format!("#{anchor}"), format!("{number}{}", escaped(&name)));
        entries.push_str(&TocEntry::link(&href, &label).html());
    }
    Ok(entries)
}

/// The contents menu of the blueprint page `name`, whose body, cleaned, is `page`.
fn blueprint_sidebar(name: &str, page: &str, chapters: &[Chapter]) -> Result<String, WrapError> {
    let overview =
        TocEntry { href: OVERVIEW, label: "Overview", is_current: name == OVERVIEW, children: "" };
    let mut entries = overview.html();
    for Chapter { href, number, title } in chapters {
        let is_current = href == name;
        let children = if is_current { theorem_entries(page)? } else { String::new() };
        let label = format!("<span class=\"k-toc-num\">{number}</span> {}", escaped(title));
        entries.push_str(&TocEntry { href, label: &label, is_current, children: &children }.html());
    }
    entries.push_str(&TocEntry::link(PRINT_VERSION, "Print version (PDF)").html());
    Ok(sidebar("Blueprint", &entries))
}

/// The contents menu and the cleaned body of the blueprint page `name`.
pub(super) fn blueprint_body(
    name: &str,
    body: &str,
    blueprint: &Blueprint,
) -> Result<(String, String), WrapError> {
    let body = with_source_links(body, &blueprint.sources)?;
    let header = first_between(&body, "<header>", "</header>")
        .ok_or(WrapError::Missing("plasTeX header"))?;
    let mut body = replaced(&body, &header, "");
    for (start, part) in
        [(CHAPTER_LIST_START, "chapter list"), (NEIGHBOURS_START, "previous/next links")]
    {
        if body.contains(start) {
            let nav = first_between(&body, start, NAV_END).ok_or(WrapError::Missing(part))?;
            body = replaced(&body, &nav, "");
        }
    }
    Ok((blueprint_sidebar(name, &body, &blueprint.chapters)?, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OVERVIEW_PAGE: &str = r#"<header><h1>The books</h1></header>
<nav class="toc">
<ul class="sub-toc-0">
<li class="">
  <a href="sect0001.html"><span class="toc_ref">1</span> <span class="toc_entry">What is <em>proven</em>, &amp; where</span></a>
</li>
<li class="">
  <a href="sect0002.html"><span class="toc_ref"> 2 </span>
 <span class="toc_entry">Journal balance</span></a>
</li>
<li><a href="dep_graph_document.html">Dependency graph</a></li>
</ul>
</nav>
<nav class=local_toc>
  <a href="sect0009.html"><span class="toc_ref">9</span> <span class="toc_entry">Not in the list</span></a>
</nav>
<p>Text.</p>"#;

    const CHAPTER_PAGE: &str = r#"<header>
<h1 id="doc_title"><a href="index.html">The books</a></h1>
</header>
<div class="wrapper">
<nav class="toc"><ul><li>chapters</li></ul></nav>
<div class="definition_thmwrapper theorem-style-definition" id="def:posting">
  <div class="definition_thmheading">
    <span class="definition_thmcaption">
    Definition
    </span>
    <span class="definition_thmlabel">1</span>
    <span class="definition_thmtitle">Posting &amp; <i>total</i></span>
  </div>
</div>
<div class="theorem_thmwrapper theorem-style-plain" id="thm:balance">
  <div class="theorem_thmheading">
    <span class="theorem_thmcaption">
    Theorem
    </span>
    <span class="theorem_thmlabel">2</span>
  </div>
</div>
<div class="proof_wrapper" id="a0000000001">
  <div class="proof_heading"><span class="proof_caption">Proof</span></div>
</div>
<nav class="prev_up_next"><a href="index.html">up</a></nav>
</div>"#;

    fn blueprint() -> Blueprint {
        Blueprint { chapters: chapters(OVERVIEW_PAGE).unwrap(), sources: LeanSources::new() }
    }

    #[test]
    fn the_chapters_are_read_from_the_overviews_list_only() {
        let chapter = |href: &str, number: &str, title: &str| Chapter {
            href: href.to_owned(),
            number: number.to_owned(),
            title: title.to_owned(),
        };
        assert_eq!(
            chapters(OVERVIEW_PAGE).unwrap(),
            [
                chapter("sect0001.html", "1", "What is proven , & where"),
                chapter("sect0002.html", "2", "Journal balance"),
            ]
        );
    }

    #[test]
    fn an_overview_without_chapters_is_refused() {
        let error = chapters("<nav class=\"toc\"></nav>").unwrap_err();
        assert!(matches!(error, WrapError::Missing("chapter list")), "{error}");
    }

    #[test]
    fn the_overview_loses_plastex_navigation_and_is_current_in_the_menu() {
        let (side, body) = blueprint_body("index.html", OVERVIEW_PAGE, &blueprint()).unwrap();
        assert!(body.starts_with("\n\n<nav class=local_toc>"), "{body}");
        assert!(side.contains(concat!(
            r#"<ul class="k-toc"><li><a href="index.html" aria-current="page">Overview</a></li>"#,
            r#"<li><a href="sect0001.html"><span class="k-toc-num">1</span> "#,
            r#"What is proven , &amp; where</a></li>"#,
        )));
        assert!(
            side.ends_with("<li><a href=\"print.pdf\">Print version (PDF)</a></li></ul></aside>\n")
        );
        assert!(!side.contains("k-toc-sub"));
    }

    #[test]
    fn the_current_chapter_lists_its_theorems() {
        let (side, body) = blueprint_body("sect0002.html", CHAPTER_PAGE, &blueprint()).unwrap();
        assert!(!body.contains("<header>") && !body.contains("<nav"));
        assert!(side.contains(concat!(
            r#"<li><a href="sect0002.html" aria-current="page"><span class="k-toc-num">2</span> "#,
            r#"Journal balance</a><ul class="k-toc-sub">"#,
            r##"<li><a href="#def:posting"><span class="k-toc-num">1</span> Posting &amp; total</a></li>"##,
            r##"<li><a href="#thm:balance"><span class="k-toc-num">2</span> Theorem</a></li>"##,
            "</ul></li>",
        )));
        assert_eq!(side.matches("aria-current").count(), 1);
    }

    #[test]
    fn a_page_that_is_no_chapter_lists_no_theorems() {
        let (side, _) =
            blueprint_body("dep_graph_document.html", CHAPTER_PAGE, &blueprint()).unwrap();
        assert!(!side.contains("aria-current") && !side.contains("k-toc-sub"));
    }

    #[test]
    fn a_page_without_plastex_header_is_refused() {
        let error = blueprint_body("sect0001.html", "<p>bare</p>", &blueprint()).err().unwrap();
        assert!(matches!(error, WrapError::Missing("plasTeX header")), "{error}");
        let open = "<header></header><nav class=\"toc\">never closed";
        let error = blueprint_body("sect0001.html", open, &blueprint()).err().unwrap();
        assert!(matches!(error, WrapError::Missing("chapter list")), "{error}");
    }

    #[test]
    fn a_theorem_box_needs_its_heading_of_the_same_kind() {
        let other = r#"<div class="lemma_thmwrapper" id="a"><div class="theorem_thmheading">
<span class="theorem_thmcaption">Theorem</span>"#;
        assert_eq!(theorem_entries(other).unwrap(), "");
        let untitled = r#"<div class="a_thmwrapper_thmwrapper" id="x"> <div class="a_thmheading">
<span class="a_thmcaption">Remark</span><span class="a_thmlabel"></span>"#;
        assert_eq!(theorem_entries(untitled).unwrap(), "<li><a href=\"#x\">Remark</a></li>");
    }
}
