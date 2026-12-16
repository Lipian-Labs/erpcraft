// SPDX-License-Identifier: AGPL-3.0-only
//! Base32 (RFC 4648, section 6) without padding: how an authenticator app is given its secret, and
//! the characters of a recovery code. A few lines, so no crate for it.

/// The 32 digits, in order of value.
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Bits one digit holds.
const DIGIT_BITS: u32 = 5;

/// Bits in a byte.
const BYTE_BITS: u32 = 8;

/// The value bits of one digit.
const DIGIT_MASK: u64 = 0x1f;

/// `bytes` as base32 digits, with no padding.
pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut text = String::new();
    let mut buffer: u64 = 0;
    let mut bits: u32 = 0;
    for &byte in bytes {
        // Bits above the ones still to be written may fall off the top: they were written.
        buffer = buffer.wrapping_shl(BYTE_BITS) | u64::from(byte);
        bits = bits.saturating_add(BYTE_BITS);
        while bits >= DIGIT_BITS {
            bits = bits.saturating_sub(DIGIT_BITS);
            push_digit(&mut text, buffer.wrapping_shr(bits));
        }
    }
    if bits > 0 {
        push_digit(&mut text, buffer.wrapping_shl(DIGIT_BITS.saturating_sub(bits)));
    }
    text
}

/// The bytes `text` (base32 digits, upper case, no padding) holds; `None` for any other character,
/// or bits left over that are not zero.
pub(crate) fn decode(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buffer: u64 = 0;
    let mut bits: u32 = 0;
    for digit in text.bytes() {
        let value = ALPHABET.iter().position(|&known| known == digit)?;
        buffer = buffer.wrapping_shl(DIGIT_BITS) | u64::try_from(value).ok()?;
        bits = bits.saturating_add(DIGIT_BITS);
        if bits >= BYTE_BITS {
            bits = bits.saturating_sub(BYTE_BITS);
            bytes.push(u8::try_from(buffer.wrapping_shr(bits) & 0xff).ok()?);
        }
    }
    let rest = buffer & 1_u64.wrapping_shl(bits).wrapping_sub(1);
    (rest == 0).then_some(bytes)
}

/// `true` for one of the 32 digits.
pub(crate) fn is_digit(byte: u8) -> bool {
    ALPHABET.contains(&byte)
}

/// Appends the digit of the low five bits of `value`.
fn push_digit(text: &mut String, value: u64) {
    let index = usize::try_from(value & DIGIT_MASK).unwrap_or_default();
    if let Some(&digit) = ALPHABET.get(index) {
        text.push(char::from(digit));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4648, section 10, without the padding.
    const VECTORS: [(&str, &str); 7] = [
        ("", ""),
        ("f", "MY"),
        ("fo", "MZXQ"),
        ("foo", "MZXW6"),
        ("foob", "MZXW6YQ"),
        ("fooba", "MZXW6YTB"),
        ("foobar", "MZXW6YTBOI"),
    ];

    #[test]
    fn the_rfc_vectors_encode_and_decode() {
        for (plain, encoded) in VECTORS {
            assert_eq!(encode(plain.as_bytes()), encoded, "{plain:?}");
            assert_eq!(decode(encoded).as_deref(), Some(plain.as_bytes()), "{encoded:?}");
        }
    }

    #[test]
    fn the_rfc_6238_secret_reads_as_authenticator_apps_show_it() {
        assert_eq!(encode(b"12345678901234567890"), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    }

    #[test]
    fn other_characters_and_stray_bits_do_not_decode() {
        assert_eq!(decode("MZXW1"), None);
        assert_eq!(decode("mzxw6"), None);
        assert_eq!(decode("MZ"), None, "the last digit leaves bits that are not zero");
    }

    #[test]
    fn only_the_alphabet_is_a_digit() {
        assert!(b"AZ27".iter().all(|&byte| is_digit(byte)));
        assert!(b"a1089=-".iter().all(|&byte| !is_digit(byte)));
    }
}
