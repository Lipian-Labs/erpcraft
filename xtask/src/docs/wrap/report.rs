// SPDX-License-Identifier: AGPL-3.0-only
//! Report pages, written by Quarto with no contents list of their own
//! (`reports/_quarto.yml`): the contents menu is made from the page's sections, and the page's
//! scripts are taken out (Quarto's, for Bootstrap's widgets, which the docs site does not load).

use super::contents::{Contents, Entry};
use super::error::WrapError;
use super::html_text::plain_text;
use super::scan::{Cursor, matches};

const SCRIPT_START: &str = "<script";
const SCRIPT_END: &str = "</script>";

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

/// The contents menu of a report whose body is `body`: its level 2 sections, each with its
/// level 3 sections. One before the first level 2 section is left out.
pub(super) fn report_contents(body: &str) -> Result<Contents, WrapError> {
    let mut entries: Vec<Entry> = Vec::new();
    for found in matches(body, "<section id=\"", section) {
        let Section { anchor, is_top, title } = found.value;
        let entry = Entry::link(format!("#{anchor}"), plain_text(title)?);
        if is_top {
            entries.push(entry);
        } else if let Some(parent) = entries.last_mut() {
            parent.children.push(entry);
        }
    }
    if entries.is_empty() {
        return Err(WrapError::Missing("sections"));
    }
    Ok(Contents { title: "On this page", entries })
}

/// `body` without its `<script>` elements.
pub(super) fn without_scripts(body: &str) -> Result<String, WrapError> {
    let mut kept = String::with_capacity(body.len());
    let mut rest = body;
    while let Some((before, script)) = rest.split_once(SCRIPT_START) {
        kept.push_str(before);
        let (_, after) =
            script.split_once(SCRIPT_END).ok_or(WrapError::Missing("end of a <script>"))?;
        rest = after;
    }
    kept.push_str(rest);
    Ok(kept)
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
        let contents = report_contents(REPORT).unwrap();
        let expected = Contents {
            title: "On this page",
            entries: vec![
                Entry {
                    children: vec![Entry::link("#where", "Where")],
                    ..Entry::link("#the-run", "The run & more")
                },
                Entry::link("#layers", "Layers"),
            ],
        };
        assert_eq!(contents, expected);
    }

    #[test]
    fn a_report_without_sections_is_refused() {
        for body in ["<p>none</p>", r#"<section id="a" class="level3"><h3>Only</h3></section>"#] {
            let error = report_contents(body).unwrap_err();
            assert!(matches!(error, WrapError::Missing("sections")), "{error}");
        }
    }

    #[test]
    fn a_heading_ends_at_the_first_closing_tag_of_either_level() {
        let body = r#"<section id="a" class="level2"><h2>One</h3> two</h2></section>"#;
        assert_eq!(report_contents(body).unwrap().entries, [Entry::link("#a", "One")]);
    }

    #[test]
    fn scripts_are_taken_out_of_a_report() {
        let body = concat!(
            "<p>a</p><script src=\"x.js\"></script>\n",
            "<script id=\"q\">if (1 < 2) {}</script><p>b</p>",
        );
        assert_eq!(without_scripts(body).unwrap(), "<p>a</p>\n<p>b</p>");
        let error = without_scripts("<p>a</p><script>never closed").unwrap_err();
        assert!(matches!(error, WrapError::Missing("end of a <script>")), "{error}");
    }
}
