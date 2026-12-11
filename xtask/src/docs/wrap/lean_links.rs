// SPDX-License-Identifier: AGPL-3.0-only
//! Links each Lean name in the blueprint to its line in `erpcraft-spec` on GitHub.
//!
//! leanblueprint links every Lean name to a doc-gen4 site; ERPCraft has none yet
//! (`docs/blueprint/src/web.tex`), so each name links to its source line instead, or stays
//! plain code if `lean_names` did not find it.

use super::error::WrapError;
use super::html_text::escaped;
use super::lean_names::LeanSources;
use super::percent::percent_decoded;
use super::references::unescaped;
use super::scan::{Cursor, matches};

/// How leanblueprint's links start, and what follows the address of one to a Lean name.
const LINK_START: &str = "<a href=\"";
const DOC_PATH: &str = "/find/#doc/";
const LINK_CLASS: &str = "\" class=\"lean_decl\">";

/// A leanblueprint link: the Lean name as its address spells it, and the link's text.
struct DocLink<'a> {
    name: &'a str,
    text: &'a str,
}

fn doc_link<'a>(cursor: &mut Cursor<'a>) -> Option<DocLink<'a>> {
    let address = cursor.run(|character| character != '"');
    cursor.word(LINK_CLASS)?;
    let (_, name) = address.rsplit_once(DOC_PATH)?;
    let text = cursor.until("</a>")?;
    Some(DocLink { name, text })
}

/// `body` with every leanblueprint link to a Lean name replaced by a link to the name's source
/// line, or by plain code where `sources` has no such name.
pub(super) fn with_source_links(body: &str, sources: &LeanSources) -> Result<String, WrapError> {
    let mut linked = String::with_capacity(body.len());
    let mut from = 0;
    for link in matches(body, LINK_START, doc_link) {
        linked.push_str(body.get(from..link.range.start).unwrap_or(""));
        linked.push_str(&source_link(&link.value, sources)?);
        from = link.range.end;
    }
    linked.push_str(body.get(from..).unwrap_or(""));
    Ok(linked)
}

fn source_link(link: &DocLink<'_>, sources: &LeanSources) -> Result<String, WrapError> {
    let name = percent_decoded(&unescaped(link.name)?);
    let text = link.text;
    Ok(match sources.get(&name) {
        Some(url) => {
            let url = escaped(url);
            format!(r#"<a href="{url}" class="lean_decl"><code>{text}</code></a>"#)
        }
        None => format!(r#"<code class="lean_decl">{text}</code>"#),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCS: &str = "https://leanprover-community.github.io/mathlib4_docs/find/#doc/";

    fn sources() -> LeanSources {
        let url = "https://github.com/lipian-labs/erpcraft/blob/develop/erpcraft-spec/J.lean#L7";
        LeanSources::from([("ERPCraft.Posting".to_owned(), url.to_owned())])
    }

    #[test]
    fn a_name_that_was_found_links_to_its_line() {
        let body = format!(
            r#"<li><a href="{DOCS}ERPCraft.Posting" class="lean_decl">ERPCraft.Posting</a></li>"#
        );
        assert_eq!(
            with_source_links(&body, &sources()).unwrap(),
            concat!(
                r#"<li><a href="https://github.com/lipian-labs/erpcraft/blob/develop/erpcraft-spec/J.lean#L7""#,
                r#" class="lean_decl"><code>ERPCraft.Posting</code></a></li>"#,
            )
        );
    }

    #[test]
    fn a_name_that_was_not_found_becomes_plain_code() {
        let body = format!(
            r#"a <a href="{DOCS}ERPCraft.Missing" class="lean_decl">ERPCraft.Missing</a> b"#
        );
        assert_eq!(
            with_source_links(&body, &sources()).unwrap(),
            r#"a <code class="lean_decl">ERPCraft.Missing</code> b"#
        );
    }

    #[test]
    fn the_name_is_read_from_the_address_as_a_browser_would() {
        let body = format!(r#"<a href="{DOCS}ERPCraft%2EPosting" class="lean_decl">P</a>"#);
        assert!(with_source_links(&body, &sources()).unwrap().contains("J.lean#L7"));
    }

    #[test]
    fn other_links_are_left_alone() {
        let body = concat!(
            r#"<a href="index.html">Up</a> <a href="x/find/#doc/A" class="other">A</a> "#,
            r#"<a href="x/find/#doc/A" class="lean_decl">open"#,
        );
        assert_eq!(with_source_links(body, &sources()).unwrap(), body);
    }
}
