// SPDX-License-Identifier: AGPL-3.0-only
//! Percent-decoding, as a link's address is read: `%C3%A9` is `é`.

const PERCENT: char = '%';
const HEX: u32 = 16;

/// `text` with every `%XX` replaced by the byte it stands for, the bytes read as UTF-8. A `%`
/// that two hex digits do not follow stays, and bytes that are not UTF-8 become U+FFFD.
pub(super) fn percent_decoded(text: &str) -> String {
    if !text.contains(PERCENT) {
        return text.to_owned();
    }
    let mut decoded = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        // Escapes only decode together within a stretch of ASCII; other characters stay.
        let end = rest.find(|character: char| !character.is_ascii()).unwrap_or(rest.len());
        let (ascii, after) = rest.split_at_checked(end).unwrap_or((rest, ""));
        decoded.push_str(&String::from_utf8_lossy(&bytes_of(ascii)));
        let other = after.find(|character: char| character.is_ascii()).unwrap_or(after.len());
        let (kept, after) = after.split_at_checked(other).unwrap_or((after, ""));
        decoded.push_str(kept);
        rest = after;
    }
    decoded
}

/// The bytes an ASCII text stands for once its `%XX` escapes are read.
fn bytes_of(ascii: &str) -> Vec<u8> {
    let mut pieces = ascii.split(PERCENT);
    let mut bytes = pieces.next().unwrap_or("").as_bytes().to_vec();
    for piece in pieces {
        match escaped_byte(piece) {
            Some((byte, after)) => {
                bytes.push(byte);
                bytes.extend_from_slice(after.as_bytes());
            }
            None => {
                bytes.push(b'%');
                bytes.extend_from_slice(piece.as_bytes());
            }
        }
    }
    bytes
}

/// The byte the two hex digits at the start of `piece` name, and what follows them.
fn escaped_byte(piece: &str) -> Option<(u8, &str)> {
    let (digits, after) = piece.split_at_checked(2)?;
    if !digits.chars().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let byte = u8::try_from(u32::from_str_radix(digits, HEX).ok()?).ok()?;
    Some((byte, after))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_become_their_characters() {
        assert_eq!(percent_decoded("ERPCraft.Posting"), "ERPCraft.Posting");
        assert_eq!(percent_decoded("a%20b%2Fc"), "a b/c");
        assert_eq!(percent_decoded("caf%C3%A9 %e2%89%a4"), "café ≤");
    }

    #[test]
    fn a_percent_sign_without_two_hex_digits_stays() {
        assert_eq!(percent_decoded("100%"), "100%");
        assert_eq!(percent_decoded("%zz %4"), "%zz %4");
        assert_eq!(percent_decoded("%+1"), "%+1");
    }

    #[test]
    fn bytes_that_are_not_utf8_become_the_replacement_character() {
        assert_eq!(percent_decoded("%FFa"), "\u{fffd}a");
        assert_eq!(percent_decoded("é%C3é%A9"), "é\u{fffd}é\u{fffd}");
    }
}
