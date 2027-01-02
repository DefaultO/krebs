//! Standard base64 (RFC 4648 section 4) with padding.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Decodes base64; padding is optional. Returns None on any character outside
/// the alphabet, misplaced padding, or a length that cannot be base64.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let b = text.as_bytes();
    let body = b.strip_suffix(b"==").or_else(|| b.strip_suffix(b"=")).unwrap_or(b);
    if b.len() != body.len() && !b.len().is_multiple_of(4) {
        return None; // padding only makes sense on a full final quantum
    }
    if body.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() / 4 * 3 + 2);
    let (quads, tail) = body.as_chunks::<4>();
    for &quad in quads {
        out.extend_from_slice(&decode_quad(quad)?);
    }
    if !tail.is_empty() {
        let mut quad = [b'A'; 4];
        quad[..tail.len()].copy_from_slice(tail);
        out.extend_from_slice(&decode_quad(quad)?[..tail.len() - 1]);
    }
    Some(out)
}

fn decode_quad(quad: [u8; 4]) -> Option<[u8; 3]> {
    const VALUES: [u8; 256] = {
        let mut values = [u8::MAX; 256];
        let mut i = 0;
        while i < ALPHABET.len() {
            values[ALPHABET[i] as usize] = i as u8;
            i += 1;
        }
        values
    };
    let [a, b, c, d] = quad.map(|byte| VALUES[byte as usize]);
    // A valid sextet never sets either high bit
    if (a | b | c | d) == u8::MAX {
        return None;
    }
    Some([a << 2 | b >> 4, b << 4 | c >> 2, c << 6 | d])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4648_vectors() {
        let v = [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")];
        for (plain, enc) in v {
            assert_eq!(encode(plain.as_bytes()), enc);
            assert_eq!(decode(enc).unwrap(), plain.as_bytes());
            assert_eq!(decode(enc.trim_end_matches('=')).unwrap(), plain.as_bytes());
        }
    }

    #[test]
    fn rejects_bad_symbols_in_full_and_partial_groups() {
        for bad in ["!AAA", "A!AA", "AA!A", "AAA!", "AAAA!A", "AAAAA!", "AAAAAA!="] {
            assert_eq!(decode(bad), None, "{bad:?}");
        }
        // Unused bits in the final sextet do not affect the decoded bytes
        assert_eq!(decode("Zh==").unwrap(), b"f");
        assert_eq!(decode("Zm9").unwrap(), b"fo");
    }

    #[test]
    fn binary_round_trip_and_rejects() {
        let data: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        for len in 0..data.len() {
            assert_eq!(decode(&encode(&data[..len])).unwrap(), &data[..len]);
        }
        for bad in ["Z", "Zm9vY", "Zm=9", "Zm9v=", "Z===", "Zm 9v", "Zm9v-_", "====", "Zg=", "Zm9vYg="] {
            assert_eq!(decode(bad), None, "{bad:?}");
        }
    }
}
