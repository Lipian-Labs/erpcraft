// SPDX-License-Identifier: AGPL-3.0-only
//! Reading HTML character references (`&amp;`, `&#160;`, `&#xA0;`) in a title.
//!
//! The Python wrapper used `html.unescape`, which knows all 2,231 names of HTML5 and its rules
//! for broken references. The generated pages use a handful, so this reads the common ones the
//! same way and refuses the rest: a reference `html.unescape` might have read differently stops
//! the build instead of changing a title quietly.

use super::error::WrapError;

/// The longest name read after `&`.
const LONGEST_NAME: usize = 32;
const DECIMAL: u32 = 10;
const HEX: u32 = 16;

/// The named references read, with the character each stands for.
const NAMED: [(&str, char); 21] = [
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("nbsp", '\u{a0}'),
    ("ndash", '\u{2013}'),
    ("mdash", '\u{2014}'),
    ("hellip", '\u{2026}'),
    ("lsquo", '\u{2018}'),
    ("rsquo", '\u{2019}'),
    ("ldquo", '\u{201c}'),
    ("rdquo", '\u{201d}'),
    ("times", '\u{d7}'),
    ("minus", '\u{2212}'),
    ("le", '\u{2264}'),
    ("ge", '\u{2265}'),
    ("ne", '\u{2260}'),
    ("rarr", '\u{2192}'),
    ("larr", '\u{2190}'),
    ("copy", '\u{a9}'),
];

/// The names HTML5 also reads without their `;`, even at the start of a longer word
/// (`&copyright` is `©right`). Text that starts with one is refused, not guessed at.
const WITHOUT_SEMICOLON: [&str; 106] = [
    "AElig", "AMP", "Aacute", "Acirc", "Agrave", "Aring", "Atilde", "Auml", "COPY", "Ccedil",
    "ETH", "Eacute", "Ecirc", "Egrave", "Euml", "GT", "Iacute", "Icirc", "Igrave", "Iuml", "LT",
    "Ntilde", "Oacute", "Ocirc", "Ograve", "Oslash", "Otilde", "Ouml", "QUOT", "REG", "THORN",
    "Uacute", "Ucirc", "Ugrave", "Uuml", "Yacute", "aacute", "acirc", "acute", "aelig", "agrave",
    "amp", "aring", "atilde", "auml", "brvbar", "ccedil", "cedil", "cent", "copy", "curren", "deg",
    "divide", "eacute", "ecirc", "egrave", "eth", "euml", "frac12", "frac14", "frac34", "gt",
    "iacute", "icirc", "iexcl", "igrave", "iquest", "iuml", "laquo", "lt", "macr", "micro",
    "middot", "nbsp", "not", "ntilde", "oacute", "ocirc", "ograve", "ordf", "ordm", "oslash",
    "otilde", "ouml", "para", "plusmn", "pound", "quot", "raquo", "reg", "sect", "shy", "sup1",
    "sup2", "sup3", "szlig", "thorn", "times", "uacute", "ucirc", "ugrave", "uml", "uuml",
    "yacute", "yen", "yuml",
];

/// `text` with its character references replaced by their characters. An `&` that starts no
/// reference stays as it is.
pub(super) fn unescaped(text: &str) -> Result<String, WrapError> {
    let mut plain = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        plain.push_str(before);
        match reference(after)? {
            Some((character, after_reference)) => {
                plain.push(character);
                rest = after_reference;
            }
            None => {
                plain.push('&');
                rest = after;
            }
        }
    }
    plain.push_str(rest);
    Ok(plain)
}

/// The character the reference at the start of `text` (what follows an `&`) stands for, and
/// the text after the reference; none if no reference starts there.
fn reference(text: &str) -> Result<Option<(char, &str)>, WrapError> {
    match text.strip_prefix('#') {
        Some(number) => numbered(text, number),
        None => named(text),
    }
}

/// A numbered reference: `number` is what follows the `#` of `text`.
fn numbered<'a>(text: &'a str, number: &'a str) -> Result<Option<(char, &'a str)>, WrapError> {
    let (digits, radix, after) = match split_digits(number, DECIMAL) {
        Some((digits, after)) => (digits, DECIMAL, after),
        None => {
            let hex = number.strip_prefix(['x', 'X']).and_then(|hex| split_digits(hex, HEX));
            let Some((digits, after)) = hex else {
                return Ok(None);
            };
            (digits, HEX, after)
        }
    };
    let after = after.strip_prefix(';').unwrap_or(after);
    let character = u32::from_str_radix(digits, radix).ok().and_then(plain_character);
    match character {
        Some(character) => Ok(Some((character, after))),
        None => Err(unknown(text, after)),
    }
}

/// The digits in `radix` at the start of `text`, at least one, and the text after them.
fn split_digits(text: &str, radix: u32) -> Option<(&str, &str)> {
    let end = text.find(|character: char| !character.is_digit(radix)).unwrap_or(text.len());
    text.split_at_checked(end).filter(|(digits, _)| !digits.is_empty())
}

/// The character with this number, if a reference to it means just that character. HTML5 reads
/// the C1 controls as Windows-1252 and drops or replaces other controls and non-characters;
/// those are left to fail.
fn plain_character(number: u32) -> Option<char> {
    let is_control =
        matches!(number, 0..=0x08 | 0x0b | 0x0d..=0x1f | 0x7f..=0x9f | 0xfdd0..=0xfdef);
    let is_noncharacter = number & 0xfffe == 0xfffe;
    if is_control || is_noncharacter { None } else { char::from_u32(number) }
}

/// A named reference at the start of `text`.
fn named(text: &str) -> Result<Option<(char, &str)>, WrapError> {
    let is_name =
        |character: char| !matches!(character, '\t' | '\n' | '\u{c}' | ' ' | '<' | '&' | '#' | ';');
    let end = text
        .char_indices()
        .take_while(|&(_, character)| is_name(character))
        .nth(LONGEST_NAME)
        .map_or_else(|| text.find(|character| !is_name(character)), |(index, _)| Some(index))
        .unwrap_or(text.len());
    let (name, after) = text.split_at_checked(end).unwrap_or((text, ""));
    if name.is_empty() {
        return Ok(None);
    }
    let Some(after) = after.strip_prefix(';') else {
        // Without its `;` a name is plain text, unless HTML5 reads its start as a reference.
        let is_read = WITHOUT_SEMICOLON.iter().any(|known| name.starts_with(known));
        return if is_read { Err(unknown(text, after)) } else { Ok(None) };
    };
    match NAMED.iter().find(|(known, _)| *known == name) {
        Some(&(_, character)) => Ok(Some((character, after))),
        None => Err(unknown(text, after)),
    }
}

/// The error for the reference that `text` starts with and `after` follows.
fn unknown(text: &str, after: &str) -> WrapError {
    let length = text.len().saturating_sub(after.len());
    WrapError::Reference(text.get(..length).unwrap_or(text).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(text: &str) -> String {
        match unescaped(text).unwrap_err() {
            WrapError::Reference(reference) => reference,
            other => panic!("{other}"),
        }
    }

    #[test]
    fn named_and_numbered_references_become_characters() {
        assert_eq!(unescaped("a &amp; b &lt;c&gt; &quot;d&quot;").unwrap(), "a & b <c> \"d\"");
        assert_eq!(unescaped("&#160;&#xa0;&#XA0;&#8804;").unwrap(), "\u{a0}\u{a0}\u{a0}≤");
        assert_eq!(unescaped("&amp;amp;").unwrap(), "&amp;");
    }

    #[test]
    fn a_numbered_reference_needs_no_semicolon() {
        assert_eq!(unescaped("&#65&#x42 c").unwrap(), "AB c");
    }

    #[test]
    fn an_ampersand_that_starts_no_reference_stays() {
        for text in ["R&D", "a & b", "&", "&#;", "&#x;", "&;", "a&&b", "x&this.y", "&e"] {
            assert_eq!(unescaped(text).unwrap(), text);
        }
    }

    #[test]
    fn names_the_wrapper_does_not_know_are_refused() {
        assert_eq!(refused("&bogus; x"), "bogus;");
        assert_eq!(refused("&Eacute;"), "Eacute;");
        assert_eq!(refused("&ampx;"), "ampx;");
    }

    #[test]
    fn names_html5_reads_without_a_semicolon_are_refused() {
        assert_eq!(refused("&amp x"), "amp");
        assert_eq!(refused("&copyright"), "copyright");
        assert_eq!(refused("&notit;"), "notit;");
    }

    #[test]
    fn numbers_html5_does_not_read_as_themselves_are_refused() {
        for text in ["&#0;", "&#13;", "&#128;", "&#x9f;", "&#xD800;", "&#x110000;", "&#xFFFE;"] {
            assert!(unescaped(text).is_err(), "{text}");
        }
        assert_eq!(refused("&#99999999999;"), "#99999999999;");
        assert_eq!(unescaped("&#9;&#10;&#12;").unwrap(), "\t\n\u{c}");
    }

    #[test]
    fn a_name_is_cut_after_32_characters() {
        let long = format!("&{};", "z".repeat(40));
        assert_eq!(unescaped(&long).unwrap(), long);
        let read = format!("&amp{};", "z".repeat(40));
        assert!(unescaped(&read).is_err());
    }
}
