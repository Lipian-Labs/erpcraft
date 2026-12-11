// SPDX-License-Identifier: AGPL-3.0-only
//! The site's own pages (the landing page and settings, `docs/site/`): their contents menu,
//! which each page lists itself, and the landing page of a site without the blueprint.

use super::chrome::sidebar;
use super::error::WrapError;
use super::scan::{Cursor, first_between, next_match, replaced, with_space_after};

const SECTIONS_START: &str = "<nav class=\"k-page-sections\"";
const NO_BLUEPRINT_NOTE: &str = "<p>The blueprint is not in this copy of the site: it was put \
                                 together with <code>cargo xtask docs --reports-only</code>.</p>";

/// The list items of `<nav class="k-page-sections" ...><ul>` ... `</ul></nav>`.
fn page_sections<'a>(cursor: &mut Cursor<'a>) -> Option<&'a str> {
    cursor.run(|character| character != '>');
    cursor.word(">")?;
    cursor.space();
    cursor.word("<ul>")?;
    cursor.until_where("</ul>", |after| {
        after.space();
        after.word("</nav>")
    })
}

/// The contents menu of a site page, from the entries it lists in `nav.k-page-sections`, and
/// its body without that list.
pub(super) fn site_sidebar(body: &str) -> Result<(String, String), WrapError> {
    let sections = next_match(body, 0, (SECTIONS_START, &page_sections))
        .ok_or(WrapError::Missing("page sections"))?;
    Ok((sidebar("On this page", sections.value), replaced(body, &sections.range, "")))
}

/// The landing page's body with a note in place of its list of blueprint pages, and no entry
/// for the list in its sections.
pub(super) fn without_blueprint(body: &str) -> Result<String, WrapError> {
    let entry = first_between(body, "<li><a href=\"#blueprint\">", "</li>")
        .ok_or(WrapError::Missing("blueprint entry"))?;
    let body = replaced(body, &with_space_after(body, entry), "");
    let section = first_between(&body, "<h2 id=\"blueprint\">", "</ul>")
        .ok_or(WrapError::Missing("blueprint section"))?;
    let note = format!("{NO_BLUEPRINT_NOTE}\n");
    Ok(replaced(&body, &with_space_after(&body, section), &note))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANDING: &str = r##"
<nav class="k-page-sections" hidden><ul>
<li><a href="#blueprint">Blueprint</a></li>
<li><a href="#proof-run">Proof run</a></li>
</ul></nav>
<h1>The books, proven</h1>
<h2 id="blueprint">Blueprint</h2>
<ul class="k-page-list">
<li><a href="blueprint/index.html">Overview</a></li>
</ul>
<h2 id="proof-run">Proof run</h2>
<ul><li>Report</li></ul>
"##;

    #[test]
    fn the_sections_move_from_the_page_into_the_menu() {
        let (side, body) = site_sidebar(LANDING).unwrap();
        assert!(side.contains(concat!(
            "<ul class=\"k-toc\">\n<li><a href=\"#blueprint\">Blueprint</a></li>\n",
            "<li><a href=\"#proof-run\">Proof run</a></li>\n</ul></aside>\n",
        )));
        assert!(body.starts_with("\n\n<h1>The books, proven</h1>"));
    }

    #[test]
    fn a_list_inside_the_sections_does_not_end_them() {
        let body =
            "<nav class=\"k-page-sections\">\n<ul><li>a<ul><li>b</li></ul></li></ul>\n</nav>x";
        let (side, body) = site_sidebar(body).unwrap();
        assert!(side.contains("<ul class=\"k-toc\"><li>a<ul><li>b</li></ul></li></ul>"));
        assert_eq!(body, "x");
    }

    #[test]
    fn a_page_without_its_sections_is_refused() {
        for body in ["<h1>Bare</h1>", "<nav class=\"k-page-sections\"><ol></ol></nav>"] {
            let error = site_sidebar(body).unwrap_err();
            assert!(matches!(error, WrapError::Missing("page sections")), "{error}");
        }
    }

    #[test]
    fn without_the_blueprint_a_note_stands_for_its_list() {
        let body = without_blueprint(LANDING).unwrap();
        assert!(body.contains("<ul>\n<li><a href=\"#proof-run\">Proof run</a></li>\n</ul></nav>"));
        assert!(body.contains(concat!(
            "<h1>The books, proven</h1>\n<p>The blueprint is not in this copy of the site: it was ",
            "put together with <code>cargo xtask docs --reports-only</code>.</p>\n",
            "<h2 id=\"proof-run\">Proof run</h2>",
        )));
        assert!(!body.contains("blueprint/index.html"));
    }

    #[test]
    fn a_landing_page_without_a_blueprint_list_is_refused() {
        let error = without_blueprint("<h1>Bare</h1>").unwrap_err();
        assert!(matches!(error, WrapError::Missing("blueprint entry")), "{error}");
        let error = without_blueprint("<li><a href=\"#blueprint\">B</a></li>").unwrap_err();
        assert!(matches!(error, WrapError::Missing("blueprint section")), "{error}");
    }
}
