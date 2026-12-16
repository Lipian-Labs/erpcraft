// SPDX-License-Identifier: AGPL-3.0-only
//! A test's own SHA-1 (RFC 3174), HMAC-SHA1 (RFC 2104), TOTP (RFC 6238 over RFC 4226's
//! truncation) and base32 (RFC 4648), written apart from the server's crates, so a test checks the
//! server's codes against the standard and not against the server's own code. Slow and simple;
//! for tests only. `tests/two_factor_api.rs` checks them against RFC 6238's vectors.
// Marks the whole file as test code, so clippy.toml's test allowances cover it.
#![cfg(test)]

/// SHA-1 of `message` (RFC 3174).
pub fn sha1(message: &[u8]) -> [u8; 20] {
    let mut state: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let bit_length = u64::try_from(message.len()).unwrap().wrapping_mul(8);
    let mut padded = message.to_vec();
    padded.push(0x80);
    while padded.len().checked_rem(64) != Some(56) {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_length.to_be_bytes());
    for block in padded.chunks(64) {
        let mut words = [0_u32; 80];
        for (slot, bytes) in words.iter_mut().zip(block.chunks(4)) {
            *slot = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        for at in 16..80_usize {
            let back = |by: usize| words[at.wrapping_sub(by)];
            let mixed = back(3) ^ back(8) ^ back(14) ^ back(16);
            words[at] = mixed.rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (at, word) in words.iter().enumerate() {
            let (f, k) = match at {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let next = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, next.wrapping_add(*word));
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(value);
        }
    }
    let mut digest = [0_u8; 20];
    for (bytes, word) in digest.chunks_mut(4).zip(state) {
        bytes.copy_from_slice(&word.to_be_bytes());
    }
    digest
}

/// HMAC-SHA1 of `message` under `key` (RFC 2104).
pub fn hmac_sha1(key: &[u8], message: &[u8]) -> [u8; 20] {
    let mut block = [0_u8; 64];
    if key.len() > block.len() {
        block[..20].copy_from_slice(&sha1(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner: Vec<u8> =
        block.iter().map(|byte| byte ^ 0x36).chain(message.iter().copied()).collect();
    let outer: Vec<u8> = block.iter().map(|byte| byte ^ 0x5c).chain(sha1(&inner)).collect();
    sha1(&outer)
}

/// The TOTP code of `secret` at `step`, `digits` long (RFC 6238 over RFC 4226's truncation).
pub fn totp(secret: &[u8], step: u64, digits: u32) -> String {
    let mac = hmac_sha1(secret, &step.to_be_bytes());
    let offset = usize::from(mac[19] & 0x0f);
    let part = &mac[offset..offset.wrapping_add(4)];
    let binary = u32::from_be_bytes([part[0] & 0x7f, part[1], part[2], part[3]]);
    let value = binary.checked_rem(10_u32.checked_pow(digits).unwrap()).unwrap();
    format!("{value:0width$}", width = usize::try_from(digits).unwrap())
}

/// `text` read as base32 (RFC 4648), padding and case ignored.
pub fn base32_decode(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let (mut bits, mut held, mut bytes) = (0_u64, 0_u32, Vec::new());
    for character in text.bytes().filter(|character| *character != b'=') {
        let upper = character.to_ascii_uppercase();
        let value = ALPHABET.iter().position(|letter| *letter == upper).expect("base32");
        bits = (bits.checked_shl(5).unwrap() | u64::try_from(value).unwrap()) & 0xFFFF;
        held = held.wrapping_add(5);
        if held >= 8 {
            held = held.wrapping_sub(8);
            bytes.push(u8::try_from(bits.checked_shr(held).unwrap() & 0xFF).unwrap());
        }
    }
    bytes
}
