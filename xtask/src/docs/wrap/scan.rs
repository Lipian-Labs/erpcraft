// SPDX-License-Identifier: AGPL-3.0-only
//! Reading generated HTML by its known shape: a cursor that steps over what it expects, and
//! searches for a pattern that starts with a fixed word. Together they do what the regular
//! expressions of the Python wrapper did, with the same leftmost, never overlapping matches.

use std::ops::Range;

/// Whether `character` is white space as Python's `\s` and `str.strip` see it: Unicode's white
/// space and the four separator controls U+001C to U+001F.
pub(super) fn is_space(character: char) -> bool {
    character.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&character)
}

/// A place in a text, moved forward by what is found there.
#[derive(Clone, Copy)]
pub(super) struct Cursor<'a> {
    text: &'a str,
    rest: &'a str,
}

impl<'a> Cursor<'a> {
    /// A cursor at byte `position` of `text`; none if that is not a place between characters.
    pub(super) fn at(text: &'a str, position: usize) -> Option<Self> {
        Some(Self { text, rest: text.get(position..)? })
    }

    /// How many bytes of the text are behind the cursor.
    pub(super) fn position(&self) -> usize {
        self.text.len().saturating_sub(self.rest.len())
    }

    /// The text from the cursor on.
    pub(super) fn rest(&self) -> &'a str {
        self.rest
    }

    /// Steps over `word`, if the text goes on with it.
    pub(super) fn word(&mut self, word: &str) -> Option<()> {
        self.rest = self.rest.strip_prefix(word)?;
        Some(())
    }

    /// Steps over the characters `wanted` holds for and returns them; there may be none.
    pub(super) fn run(&mut self, wanted: impl Fn(char) -> bool) -> &'a str {
        let end = self.rest.find(|character| !wanted(character)).unwrap_or(self.rest.len());
        let (taken, rest) = self.rest.split_at_checked(end).unwrap_or((self.rest, ""));
        self.rest = rest;
        taken
    }

    /// Steps over white space.
    pub(super) fn space(&mut self) {
        self.run(is_space);
    }

    /// Steps past the next `word` and returns the text before it.
    pub(super) fn until(&mut self, word: &str) -> Option<&'a str> {
        let (before, after) = self.rest.split_once(word)?;
        self.rest = after;
        Some(before)
    }

    /// Steps past the first `word` after which `then` succeeds, and past what `then` stepped
    /// over; returns the text before that `word`.
    pub(super) fn until_where(
        &mut self,
        word: &str,
        then: impl Fn(&mut Self) -> Option<()>,
    ) -> Option<&'a str> {
        let begin = self.rest;
        let mut from = 0_usize;
        loop {
            let found = from.saturating_add(begin.get(from..)?.find(word)?);
            let mut ahead = Self { text: self.text, rest: begin.get(found..)? };
            ahead.word(word)?;
            if then(&mut ahead).is_some() {
                *self = ahead;
                return begin.get(..found);
            }
            from = found.saturating_add(first_length(word));
        }
    }

    /// Steps over `open`, some text and the next `close`, and returns the text between them;
    /// stays where it is if the text does not go on like that.
    pub(super) fn between(&mut self, open: &str, close: &str) -> Option<&'a str> {
        let mut ahead = *self;
        ahead.word(open)?;
        let inside = ahead.until(close)?;
        *self = ahead;
        Some(inside)
    }
}

/// The length in bytes of the first character of `word`, and 1 for an empty word.
fn first_length(word: &str) -> usize {
    word.chars().next().map_or(1, char::len_utf8)
}

/// One match of a pattern: where it is in the text, and what the pattern made of it.
pub(super) struct Found<T> {
    /// The bytes of the text the match covers.
    pub(super) range: Range<usize>,
    /// What the pattern returned.
    pub(super) value: T,
}

/// The first match at or after byte `from` of the pattern that is `anchor` followed by what
/// `pattern` steps over.
pub(super) fn next_match<'a, T>(
    text: &'a str,
    from: usize,
    (anchor, pattern): (&str, &impl Fn(&mut Cursor<'a>) -> Option<T>),
) -> Option<Found<T>> {
    let mut from = from;
    loop {
        let start = from.saturating_add(text.get(from..)?.find(anchor)?);
        let mut cursor = Cursor::at(text, start)?;
        cursor.word(anchor)?;
        if let Some(value) = pattern(&mut cursor) {
            return Some(Found { range: start..cursor.position(), value });
        }
        from = start.saturating_add(first_length(anchor));
    }
}

/// Every match of the pattern in `text`, leftmost first, none overlapping another.
pub(super) fn matches<'a, T>(
    text: &'a str,
    anchor: &str,
    pattern: impl Fn(&mut Cursor<'a>) -> Option<T>,
) -> Vec<Found<T>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(next) = next_match(text, from, (anchor, &pattern)) {
        from = next.range.end;
        found.push(next);
    }
    found
}

/// The first stretch of `text` that starts with `open` and ends with the next `close`.
pub(super) fn first_between(text: &str, open: &str, close: &str) -> Option<Range<usize>> {
    let start = text.find(open)?;
    let mut cursor = Cursor::at(text, start)?;
    cursor.between(open, close)?;
    Some(start..cursor.position())
}

/// `range`, made longer by the white space that follows it in `text`.
pub(super) fn with_space_after(text: &str, range: Range<usize>) -> Range<usize> {
    let Some(mut cursor) = Cursor::at(text, range.end) else {
        return range;
    };
    cursor.space();
    range.start..cursor.position()
}

/// `text` with `replacement` in place of the bytes in `range`.
pub(super) fn replaced(text: &str, range: &Range<usize>, replacement: &str) -> String {
    let before = text.get(..range.start).unwrap_or(text);
    let after = text.get(range.end..).unwrap_or("");
    [before, replacement, after].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cursor_steps_over_words_runs_and_space() {
        let mut cursor = Cursor::at("<a  href=\"x\">text</a>", 0).unwrap();
        cursor.word("<a").unwrap();
        cursor.space();
        assert!(cursor.word("src").is_none());
        cursor.word("href=\"").unwrap();
        assert_eq!(cursor.run(|character| character != '"'), "x");
        assert_eq!(cursor.position(), 11);
        cursor.word("\">").unwrap();
        assert_eq!(cursor.until("</a>"), Some("text"));
        assert_eq!(cursor.rest(), "");
    }

    #[test]
    fn python_white_space_includes_the_separator_controls() {
        assert!(is_space('\u{1c}') && is_space('\u{a0}') && is_space('\n'));
        assert!(!is_space('\u{200b}') && !is_space('a'));
    }

    #[test]
    fn until_where_takes_the_first_word_that_is_followed_as_asked() {
        let mut cursor = Cursor::at("a</ul>b</ul> </nav>c", 0).unwrap();
        let inside = cursor.until_where("</ul>", |ahead| {
            ahead.space();
            ahead.word("</nav>")
        });
        assert_eq!(inside, Some("a</ul>b"));
        assert_eq!(cursor.rest(), "c");
    }

    #[test]
    fn between_leaves_the_cursor_when_the_text_does_not_fit() {
        let mut cursor = Cursor::at("<b>bold</b><i>open", 0).unwrap();
        assert_eq!(cursor.between("<b>", "</b>"), Some("bold"));
        assert_eq!(cursor.between("<i>", "</i>"), None);
        assert_eq!(cursor.rest(), "<i>open");
    }

    #[test]
    fn matches_are_leftmost_and_do_not_overlap() {
        let quoted = |cursor: &mut Cursor<'static>| cursor.until("\"");
        let found = matches("say \"one\" and \"two\" and \"open", "\"", quoted);
        let values: Vec<&str> = found.iter().map(|found| found.value).collect();
        assert_eq!(values, ["one", "two"]);
        assert_eq!(found[0].range, 4..9);
    }

    #[test]
    fn a_failed_anchor_is_tried_again_one_character_on() {
        let pair = |cursor: &mut Cursor<'static>| cursor.word("b");
        assert_eq!(matches("aaab", "a", pair).len(), 1);
    }

    #[test]
    fn stretches_are_found_lengthened_and_replaced() {
        let text = "one <nav>links</nav>  \n two";
        let nav = first_between(text, "<nav>", "</nav>").unwrap();
        assert_eq!(replaced(text, &nav, ""), "one   \n two");
        assert_eq!(replaced(text, &with_space_after(text, nav), "[]"), "one []two");
        assert!(first_between(text, "<nav>", "</header>").is_none());
    }
}
