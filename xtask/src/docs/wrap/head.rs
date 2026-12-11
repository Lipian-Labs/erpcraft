// SPDX-License-Identifier: AGPL-3.0-only
//! What of a blueprint page's `<head>` the docs site puts in its own (`docs/site`, the `head` of
//! a record): plasTeX's stylesheets and scripts, in their order. Left out: plasTeX's colour theme
//! and the graph page's stylesheet, which restyle the whole document (the shell's top bar and
//! panel too; `docs/style/erpcraft-blueprint.css` has what of them the pages need), and scripts
//! of a type that is not JavaScript (MathJax's old configuration blocks, which MathJax 3 ignores).
//! A script written in the head (MathJax's configuration) is moved to a file of its own, so the
//! site's heads have no inline script.

use serde_json::{Value, json};

use super::error::WrapError;

const HEAD_START: &str = "<head";
const HEAD_END: &str = "</head>";
const SCRIPT_END: &str = "</script>";
/// Stylesheets left out, by the start of their address.
const LEFT_OUT: [&str; 2] = ["styles/theme-", "styles/dep_graph.css"];
const JAVASCRIPT_TYPES: [&str; 4] = ["", "text/javascript", "application/javascript", "module"];

/// A file the page needs in its head, its address relative to the page.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum HeadItem {
    Stylesheet(String),
    Script(String),
}

impl HeadItem {
    /// The item as the docs site reads it (`docs/site/src/data/records.ts`, `HeadItem`).
    pub(super) fn to_json(&self) -> Value {
        match self {
            Self::Stylesheet(href) => json!({ "stylesheet": href }),
            Self::Script(src) => json!({ "script": src }),
        }
    }
}

/// A script that was written in the head, to be saved as `name` under the site's public files.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct MovedScript {
    pub(super) name: String,
    pub(super) text: String,
}

/// What of a page's head the docs site keeps.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Head {
    pub(super) items: Vec<HeadItem>,
    pub(super) moved: Vec<MovedScript>,
}

/// The value of the attribute `name` in `tag`, the text of an opening tag, if it has one in
/// double or single quotes.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    loop {
        let at = rest.find(name)?;
        let before = rest.get(..at)?.chars().next_back();
        let after = rest.get(at.checked_add(name.len())?..)?;
        rest = after;
        if !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let Some(value) = after.trim_start().strip_prefix('=') else { continue };
        let value = value.trim_start();
        let quote = value.chars().next().filter(|quote| matches!(quote, '"' | '\''))?;
        let value = value.get(1..)?;
        return value.find(quote).and_then(|end| value.get(..end));
    }
}

/// The next `<link` or `<script` tag in `rest`: whether it is a script, the tag's text, and
/// what follows the tag.
fn next_tag(rest: &str) -> Option<(bool, &str, &str)> {
    let (start, is_script) = match (rest.find("<link"), rest.find("<script")) {
        (Some(link), Some(script)) if script < link => (script, true),
        (Some(link), _) => (link, false),
        (None, Some(script)) => (script, true),
        (None, None) => return None,
    };
    let from = rest.get(start..)?;
    let end = from.find('>')?;
    Some((is_script, from.get(..end)?, from.get(end.checked_add(1)?..)?))
}

/// What the docs site keeps of the head of `page`, whose route (its path without `.html`) is
/// `route`.
pub(super) fn head(page: &str, route: &str) -> Result<Head, WrapError> {
    let start = page.find(HEAD_START).ok_or(WrapError::Missing("<head>"))?;
    let from = page.get(start..).ok_or(WrapError::Missing("<head>"))?;
    let (mut rest, _) = from.split_once(HEAD_END).ok_or(WrapError::Missing("<head>"))?;
    let mut kept = Head::default();
    while let Some((is_script, tag, after)) = next_tag(rest) {
        rest = after;
        if !is_script {
            keep_stylesheet(tag, &mut kept);
            continue;
        }
        let (text, after) = rest.split_once(SCRIPT_END).ok_or(WrapError::Missing("</script>"))?;
        rest = after;
        keep_script(tag, text, route, &mut kept);
    }
    Ok(kept)
}

fn keep_stylesheet(tag: &str, kept: &mut Head) {
    let is_stylesheet = attribute(tag, "rel") == Some("stylesheet");
    if let Some(href) = attribute(tag, "href").filter(|_| is_stylesheet)
        && !LEFT_OUT.iter().any(|left_out| href.starts_with(left_out))
    {
        kept.items.push(HeadItem::Stylesheet(href.to_owned()));
    }
}

fn keep_script(tag: &str, text: &str, route: &str, kept: &mut Head) {
    let kind = attribute(tag, "type").unwrap_or("").trim();
    if !JAVASCRIPT_TYPES.contains(&kind) {
        return;
    }
    if let Some(src) = attribute(tag, "src") {
        kept.items.push(HeadItem::Script(src.to_owned()));
    } else if !text.trim().is_empty() {
        let number = kept.moved.len().saturating_add(1);
        let name = format!("{route}.head-{number}.js");
        // The file is saved beside the page, so the page links to it by its file name.
        let file = name.rsplit('/').next().unwrap_or(&name).to_owned();
        kept.items.push(HeadItem::Script(file));
        kept.moved.push(MovedScript { name, text: text.trim().to_owned() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<html><head>
<meta charset="utf-8" />
<title>T</title>
<link rel="stylesheet" href="styles/theme-white.css" />
<link rel="stylesheet" href="styles/amsthm.css" />
<link rel='icon' href="icon.png">
<script>
MathJax = { tex: { inlineMath: [['\\(', '\\)']] } };
</script>
<script type="text/javascript" id="MathJax-script" async src="https://cdn.example/tex.js"></script>
<script type="text/x-mathjax-config">MathJax.Hub.Config({});</script>
<link rel="stylesheet" href="styles/dep_graph.css" />
<link data-rel="x" rel="stylesheet" href='styles/blueprint.css'>
</head><body><script src="body.js"></script></body></html>"#;

    #[test]
    fn stylesheets_and_scripts_are_kept_in_order_and_inline_scripts_are_moved() {
        let head = head(PAGE, "blueprint/sect0001").unwrap();
        assert_eq!(
            head.items,
            [
                HeadItem::Stylesheet("styles/amsthm.css".to_owned()),
                HeadItem::Script("sect0001.head-1.js".to_owned()),
                HeadItem::Script("https://cdn.example/tex.js".to_owned()),
                HeadItem::Stylesheet("styles/blueprint.css".to_owned()),
            ]
        );
        assert_eq!(
            head.moved,
            [MovedScript {
                name: "blueprint/sect0001.head-1.js".to_owned(),
                text: r"MathJax = { tex: { inlineMath: [['\\(', '\\)']] } };".to_owned(),
            }]
        );
    }

    #[test]
    fn an_attribute_is_found_only_as_a_whole_name() {
        assert_eq!(attribute(r#"<link data-rel="x" rel="y""#, "rel"), Some("y"));
        assert_eq!(attribute("<link rel = 'y'", "rel"), Some("y"));
        assert_eq!(attribute("<script async", "async"), None);
        assert_eq!(attribute(r#"<link href="never closed"#, "href"), None);
    }

    #[test]
    fn a_page_without_a_whole_head_is_refused() {
        for page in ["<html><body></body></html>", "<head>never closed", "<head><script>x()"] {
            assert!(matches!(head(page, "p"), Err(WrapError::Missing(_))), "{page}");
        }
        let unclosed = "<head><script>x()</head>";
        assert!(matches!(head(unclosed, "p"), Err(WrapError::Missing("</script>"))));
    }

    #[test]
    fn the_items_are_written_as_the_site_reads_them() {
        let item = HeadItem::Stylesheet("a.css".to_owned());
        assert_eq!(item.to_json(), json!({"stylesheet": "a.css"}));
        assert_eq!(HeadItem::Script("a.js".to_owned()).to_json(), json!({"script": "a.js"}));
    }
}
