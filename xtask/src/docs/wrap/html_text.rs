// SPDX-License-Identifier: AGPL-3.0-only
//! Text in and out of HTML: a title's plain text from its markup, and plain text made safe to
//! put back into a page.

use super::error::WrapError;
use super::references::unescaped;
use super::scan::is_space;

/// The plain text of a piece of HTML: its tags gone, white space runs made one space, character
/// references read, and no white space at either end.
pub(super) fn plain_text(html: &str) -> Result<String, WrapError> {
    let text = unescaped(&with_single_spaces(&without_tags(html)))?;
    Ok(text.trim_matches(is_space).to_owned())
}

/// `html` with a space in place of each tag: a `<`, at least one character and the next `>`.
fn without_tags(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        let (before, tag) = rest.split_at_checked(open).unwrap_or((rest, ""));
        text.push_str(before);
        // `<>` is not a tag, and neither is a `<` that no `>` follows.
        let after_tag = tag.find('>').filter(|&close| close > 1).and_then(|close| {
            let (_, after) = tag.split_at_checked(close)?;
            after.strip_prefix('>')
        });
        if let Some(after) = after_tag {
            text.push(' ');
            rest = after;
        } else {
            text.push('<');
            rest = tag.strip_prefix('<').unwrap_or("");
        }
    }
    text.push_str(rest);
    text
}

/// `text` with every run of white space replaced by one space.
fn with_single_spaces(text: &str) -> String {
    let mut single = String::new();
    let mut was_space = false;
    for character in text.chars() {
        let is_space = is_space(character);
        if !is_space {
            single.push(character);
        } else if !was_space {
            single.push(' ');
        }
        was_space = is_space;
    }
    single
}

/// `text` with the characters that mean something in HTML, quotes included, written as
/// character references.
pub(super) fn escaped(text: &str) -> String {
    let mut escaped = String::new();
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#x27;"),
            other => escaped.push(other),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_go_and_white_space_runs_become_one_space() {
        let html = "\n <span class=\"n\">Journal</span>\n\tbalance<br/> ";
        assert_eq!(plain_text(html).unwrap(), "Journal balance");
    }

    #[test]
    fn character_references_are_read_after_the_tags_are_gone() {
        assert_eq!(plain_text("a &lt;b&gt; &amp; c").unwrap(), "a <b> & c");
        assert_eq!(plain_text("&#160;Theorem&#160;").unwrap(), "Theorem");
    }

    #[test]
    fn an_empty_pair_of_brackets_or_an_open_one_is_not_a_tag() {
        assert_eq!(plain_text("a <> b").unwrap(), "a <> b");
        assert_eq!(plain_text("a < b").unwrap(), "a < b");
        assert_eq!(plain_text("a <b").unwrap(), "a <b");
        assert_eq!(plain_text("x <a\nhref=\"<\">y</a>").unwrap(), "x y");
    }

    #[test]
    fn a_reference_the_wrapper_does_not_know_is_an_error() {
        let error = plain_text("<b>&bogus;</b>").unwrap_err();
        assert!(matches!(error, WrapError::Reference(ref name) if name == "bogus;"), "{error}");
    }

    #[test]
    fn escaping_covers_both_quotes() {
        assert_eq!(
            escaped("a < b & \"c\" > 'd'"),
            "a &lt; b &amp; &quot;c&quot; &gt; &#x27;d&#x27;"
        );
    }
}
