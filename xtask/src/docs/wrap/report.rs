// SPDX-License-Identifier: AGPL-3.0-only
//! Report pages, written by Quarto with no contents list of their own
//! (`reports/_quarto.yml`): the contents menu is made from the page's sections.

use super::chrome::{TocEntry, sidebar};
use super::error::WrapError;
use super::html_text::{escaped, plain_text};
use super::scan::{Cursor, matches};

/// A section of a report: a `<section>` of level 2 or 3 and its heading.
struct Section<'a> {
    anchor: &'a str,
    is_top: bool,
    /// The heading's content, as HTML.
    title: &'a str,
}

fn section<'a>(cursor: &mut Cursor<'a>) -> Option<Section<'a>> {
    let anchor = cursor.run(|character| character != '"');
    if anchor.is_empty() {
        return None;
    }
    cursor.word("\" class=\"level")?;
    let is_top = heading_level(cursor)?;
    cursor.run(|character| character != '"');
    cursor.word("\">")?;
    cursor.space();
    cursor.word("<h")?;
    heading_level(cursor)?;
    cursor.run(|character| character != '>');
    cursor.word(">")?;
    // The heading ends at the first closing tag of either level.
    let title = cursor.until_where("</h", |after| {
        heading_level(after)?;
        after.word(">")
    })?;
    Some(Section { anchor, is_top, title })
}

/// Steps over a `2` or a `3`, and says whether it was the `2`.
fn heading_level(cursor: &mut Cursor<'_>) -> Option<bool> {
    if cursor.word("2").is_some() {
        return Some(true);
    }
    cursor.word("3").map(|()| false)
}

/// A level 2 section's link, with the entries of the level 3 sections in it.
struct Open {
    href: String,
    label: String,
    children: String,
}

impl Open {
    fn html(&self) -> String {
        let Self { href, label, children } = self;
        TocEntry { href, label, is_current: false, children }.html()
    }
}

/// The contents menu of a report whose body is `body`: its level 2 sections, each with its
/// level 3 sections. One before the first level 2 section is left out.
pub(super) fn report_sidebar(body: &str) -> Result<String, WrapError> {
    let mut entries = String::new();
    let mut open: Option<Open> = None;
    for found in matches(body, "<section id=\"", section) {
        let Section { anchor, is_top, title } = found.value;
        let (href, label) = (format!("#{anchor}"), escaped(&plain_text(title)?));
        if is_top {
            if let Some(done) = open.replace(Open { href, label, children: String::new() }) {
                entries.push_str(&done.html());
            }
        } else if let Some(parent) = open.as_mut() {
            parent.children.push_str(&TocEntry::link(&href, &label).html());
        }
    }
    let last = open.ok_or(WrapError::Missing("sections"))?;
    entries.push_str(&last.html());
    Ok(sidebar("On this page", &entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = r#"<main class="content" id="quarto-document-content">
<section id="orphan" class="level3">
<h3>Before any section</h3>
</section>
<section id="the-run" class="level2">
<h2 data-anchor-id="the-run">The <code>run</code> &amp; more</h2>
<section id="where" class="level3 unnumbered">

<h3 class="unnumbered" data-anchor-id="where">Where</h3>
</section>
<section id="deep" class="level4"><h4>Too deep</h4></section>
</section>
<section id="layers" class="level2"><h2>Layers</h2></section>
</main>"#;

    #[test]
    fn sections_become_entries_with_their_subsections() {
        let side = report_sidebar(REPORT).unwrap();
        assert!(side.contains(concat!(
            r#"<ul class="k-toc">"#,
            r##"<li><a href="#the-run">The run &amp; more</a>"##,
            r##"<ul class="k-toc-sub"><li><a href="#where">Where</a></li></ul></li>"##,
            r##"<li><a href="#layers">Layers</a></li></ul>"##,
        )));
        assert!(side.contains(r#"aria-label="On this page""#));
    }

    #[test]
    fn a_report_without_sections_is_refused() {
        for body in ["<p>none</p>", r#"<section id="a" class="level3"><h3>Only</h3></section>"#] {
            let error = report_sidebar(body).unwrap_err();
            assert!(matches!(error, WrapError::Missing("sections")), "{error}");
        }
    }

    #[test]
    fn a_heading_ends_at_the_first_closing_tag_of_either_level() {
        let body = r#"<section id="a" class="level2"><h2>One</h3> two</h2></section>"#;
        assert!(report_sidebar(body).unwrap().contains("<li><a href=\"#a\">One</a></li>"));
    }
}
