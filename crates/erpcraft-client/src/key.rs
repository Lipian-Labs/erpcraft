// SPDX-License-Identifier: AGPL-3.0-only
//! Idempotency keys: 128 random bits from the system (the Web Crypto API in a browser), written
//! as 32 lower case hex digits, well inside the server's limit of visible ASCII. One key is made
//! per call and repeated on every retry of it.

use crate::error::ClientError;

/// Random bytes in a key: 128 bits, as many as a UUID's, so two keys never meet.
const KEY_BYTES: usize = 16;

/// A fresh idempotency key.
///
/// # Errors
/// [`ClientError::Random`] when the system gives no random bytes.
pub(crate) fn new_key() -> Result<String, ClientError> {
    let mut bytes = [0_u8; KEY_BYTES];
    getrandom::fill(&mut bytes).map_err(ClientError::Random)?;
    Ok(hex(&bytes))
}

/// `bytes` as lower case hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::encode;

    #[test]
    fn keys_are_32_hex_digits_and_differ() {
        let first = new_key().unwrap();
        let second = new_key().unwrap();
        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
        assert_eq!(encode(&first), first);
        assert_ne!(first, second);
        assert_eq!(hex(&[0, 15, 255]), "000fff");
    }
}
