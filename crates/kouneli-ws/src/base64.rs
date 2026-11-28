//! Base64 (RFC 4648 §4), only as far as the handshake needs it: encoding
//! the accept hash, and reading the key's symbols.

/// The standard alphabet, each symbol at its value.
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `bytes` in base64, padded with `=`.
pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3).saturating_mul(4));
    for chunk in bytes.chunks(3) {
        let [a, b, c] = [0, 1, 2].map(|i| chunk.get(i).copied().unwrap_or(0));
        let group = u32::from_be_bytes([0, a, b, c]);
        // A chunk of n bytes gives n + 1 symbols, then padding.
        for (n, shift) in [18_u32, 12, 6, 0].into_iter().enumerate() {
            if n <= chunk.len() {
                out.push(symbol(group.checked_shr(shift).unwrap_or(0) & 0x3f));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The value of a base64 symbol, or `None` for anything else, padding too.
pub(crate) fn value(symbol: u8) -> Option<u8> {
    ALPHABET
        .iter()
        .position(|&s| s == symbol)
        .and_then(|value| u8::try_from(value).ok())
}

fn symbol(six: u32) -> char {
    usize::try_from(six)
        .ok()
        .and_then(|value| ALPHABET.get(value))
        .map_or('=', |&s| char::from(s))
}

#[cfg(test)]
mod tests {
    use super::{encode, value};

    #[test]
    fn encoding_matches_rfc_4648() {
        let vectors = [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ];
        for (plain, encoded) in vectors {
            assert_eq!(encode(plain.as_bytes()), encoded, "{plain}");
        }
        assert_eq!(encode(&[0xff; 3]), "////");
        assert_eq!(encode(&[0xfb, 0xff]), "+/8=");
    }

    #[test]
    fn each_symbol_has_its_value_and_nothing_else_has_one() {
        assert_eq!(value(b'A'), Some(0));
        assert_eq!(value(b'Z'), Some(25));
        assert_eq!(value(b'a'), Some(26));
        assert_eq!(value(b'0'), Some(52));
        assert_eq!(value(b'+'), Some(62));
        assert_eq!(value(b'/'), Some(63));
        for other in [b'=', b'-', b'_', b' ', b'*', 0, 0xff] {
            assert_eq!(value(other), None, "{other}");
        }
    }
}
