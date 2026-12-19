// SPDX-License-Identifier: AGPL-3.0-only
//! The file name a download's `Content-Disposition` gives (RFC 6266): `filename*` when it is
//! there and reads (RFC 8187: a charset, a language that may be empty, and the name's bytes
//! percent-encoded; UTF-8 and ISO-8859-1 are read), else `filename` (a token or a quoted
//! string). The server sends both: the UTF-8 name in `filename*` and an ASCII stand-in in
//! `filename` (erpcraft-server's `attachments/download.rs`). A quoted string may hold `;` and
//! escaped quotes, so the parameters are read in order rather than split on `;`.
//!
//! The name is the uploader's, checked by the server (no `/` or `\`, no control characters),
//! but a caller saving the file under it should still check it as any outside input.

/// The parameter holding the name percent-encoded with its charset.
const EXTENDED: &str = "filename*";

/// The parameter holding the name as a token or quoted string.
const PLAIN: &str = "filename";

/// The parts of an extended value: charset, language and the encoded name.
const EXTENDED_PARTS: usize = 3;

/// The base of a percent-encoded byte's two digits.
const HEX_RADIX: u32 = 16;

/// The bits of one hex digit.
const NIBBLE_BITS: u32 = 4;

/// The file name `disposition` gives, or `None` without one that reads (or an empty one).
pub(crate) fn file_name_of(disposition: &str) -> Option<String> {
    let parameters = parameters(disposition);
    // An empty extended name says nothing: the plain one is read then.
    let extended =
        named(&parameters, EXTENDED).and_then(extended_value).filter(|name| !name.is_empty());
    let name = extended.or_else(|| named(&parameters, PLAIN).map(str::to_owned))?;
    (!name.is_empty()).then_some(name)
}

/// The value of the first of `parameters` called `wanted`, whatever its case.
fn named<'p>(parameters: &'p [(String, String)], wanted: &str) -> Option<&'p str> {
    parameters
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
        .map(|(_, value)| value.as_str())
}

/// The parameters after the disposition type, as (name, value) pairs in order, each value
/// unquoted.
fn parameters(disposition: &str) -> Vec<(String, String)> {
    let mut rest = after_semicolon(disposition);
    let mut found = Vec::new();
    while let Some((name, after)) = rest.split_once('=') {
        let (value, next) = value_of(after.trim_start());
        found.push((name.trim().to_owned(), value));
        rest = next;
    }
    found
}

/// The value at the start of `text` (a quoted string or a token), and what follows the `;`
/// after it (nothing at the end).
fn value_of(text: &str) -> (String, &str) {
    let Some(quoted) = text.strip_prefix('"') else {
        return match text.split_once(';') {
            Some((token, next)) => (token.trim().to_owned(), next),
            None => (text.trim().to_owned(), ""),
        };
    };
    let mut value = String::new();
    let mut characters = quoted.char_indices();
    while let Some((index, character)) = characters.next() {
        match character {
            '\\' => value.extend(characters.next().map(|(_, escaped)| escaped)),
            '"' => {
                let rest = quoted.get(index.saturating_add('"'.len_utf8())..).unwrap_or("");
                return (value, after_semicolon(rest));
            }
            other => value.push(other),
        }
    }
    // No closing quote: what was read, and nothing after it.
    (value, "")
}

/// What follows the first `;` in `text`; nothing without one.
fn after_semicolon(text: &str) -> &str {
    text.split_once(';').map_or("", |(_, next)| next)
}

/// An RFC 8187 value (`UTF-8''Caf%C3%A9.pdf`) as text; `None` for another charset, a bad
/// escape, or bytes that are not of the charset.
fn extended_value(value: &str) -> Option<String> {
    let mut parts = value.splitn(EXTENDED_PARTS, '\'');
    let (charset, _language, encoded) = (parts.next()?, parts.next()?, parts.next()?);
    let bytes = percent_decode(encoded)?;
    if charset.eq_ignore_ascii_case("UTF-8") {
        String::from_utf8(bytes).ok()
    } else if charset.eq_ignore_ascii_case("ISO-8859-1") {
        Some(bytes.into_iter().map(char::from).collect())
    } else {
        None
    }
}

/// `text` with each `%XX` turned into its byte; `None` for a `%` without two hex digits.
fn percent_decode(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut input = text.bytes();
    while let Some(byte) = input.next() {
        if byte == b'%' {
            let high = hex_digit(input.next()?)?;
            let low = hex_digit(input.next()?)?;
            bytes.push(high.wrapping_shl(NIBBLE_BITS) | low);
        } else {
            bytes.push(byte);
        }
    }
    Some(bytes)
}

/// The value of one hex digit.
fn hex_digit(digit: u8) -> Option<u8> {
    char::from(digit).to_digit(HEX_RADIX).and_then(|value| u8::try_from(value).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_servers_utf_8_name_wins_over_its_ascii_stand_in() {
        let sent = "attachment; filename=\"Caf_ plan.pdf\"; filename*=UTF-8''Caf%C3%A9%20plan.pdf";
        assert_eq!(file_name_of(sent).as_deref(), Some("Café plan.pdf"));
        let reversed = "attachment; FILENAME*=utf-8'en'%E2%82%AC%201.txt; filename=\"_ 1.txt\"";
        assert_eq!(file_name_of(reversed).as_deref(), Some("€ 1.txt"));
        let latin = "attachment; filename*=iso-8859-1''caf%E9.txt";
        assert_eq!(file_name_of(latin).as_deref(), Some("café.txt"));
    }

    #[test]
    fn a_quoted_name_keeps_its_semicolons_and_escaped_quotes() {
        let sent = "attachment; filename=\"a; b \\\"c\\\".txt\"; size=3";
        assert_eq!(file_name_of(sent).as_deref(), Some("a; b \"c\".txt"));
        assert_eq!(file_name_of("attachment; filename=plain.txt").as_deref(), Some("plain.txt"));
        assert_eq!(file_name_of("attachment; filename=\"open.txt").as_deref(), Some("open.txt"));
    }

    #[test]
    fn an_extended_name_that_does_not_read_falls_back_to_the_plain_one() {
        let charsets = "attachment; filename*=KOI8-R''%C1; filename=\"stand-in.txt\"";
        assert_eq!(file_name_of(charsets).as_deref(), Some("stand-in.txt"));
        let escape = "attachment; filename*=UTF-8''bad%2; filename=\"stand-in.txt\"";
        assert_eq!(file_name_of(escape).as_deref(), Some("stand-in.txt"));
        let not_utf_8 = "attachment; filename*=UTF-8''%FF; filename=\"stand-in.txt\"";
        assert_eq!(file_name_of(not_utf_8).as_deref(), Some("stand-in.txt"));
        let empty = "attachment; filename*=UTF-8''; filename=\"a.txt\"";
        assert_eq!(file_name_of(empty).as_deref(), Some("a.txt"));
    }

    #[test]
    fn no_name_or_an_empty_one_is_none() {
        for disposition in ["attachment", "inline; size=3", "attachment; filename=\"\"", ""] {
            assert_eq!(file_name_of(disposition), None, "{disposition:?}");
        }
    }
}
