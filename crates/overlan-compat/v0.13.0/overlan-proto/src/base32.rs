//! Crockford base32 (no padding), used for invite codes.
//!
//! Decoding is forgiving the way humans need it to be: case-insensitive,
//! `I`/`L` read as `1`, `O` as `0`, and hyphens and whitespace are ignored.

use crate::error::DecodeError;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Encodes bytes as Crockford base32 without padding.
pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(ALPHABET[((buffer >> bits) & 0x1F) as usize]));
        }
    }
    if bits > 0 {
        out.push(char::from(ALPHABET[((buffer << (5 - bits)) & 0x1F) as usize]));
    }
    out
}

fn value(c: char) -> Option<u32> {
    let v = match c.to_ascii_uppercase() {
        c @ '0'..='9' => c as u32 - '0' as u32,
        'O' => 0,
        'I' | 'L' => 1,
        c => ALPHABET
            .iter()
            .position(|&a| char::from(a) == c)
            .and_then(|p| u32::try_from(p).ok())?,
    };
    Some(v)
}

/// Decodes Crockford base32, ignoring hyphens and whitespace.
pub fn decode(text: &str) -> Result<Vec<u8>, DecodeError> {
    let mut out = Vec::with_capacity(text.len() * 5 / 8);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for c in text.chars() {
        if c == '-' || c.is_whitespace() {
            continue;
        }
        let v = value(c).ok_or(DecodeError::Invalid("base32 character"))?;
        buffer = (buffer << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xFF) as u8);
        }
    }
    // Leftover bits must be zero padding produced by the encoder.
    if bits >= 5 || buffer & ((1 << bits) - 1) != 0 {
        return Err(DecodeError::Invalid("base32 trailing bits"));
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::cast_possible_truncation)] // test data generators
mod tests {
    use super::*;

    #[test]
    fn round_trips_all_lengths() {
        for len in 0..64usize {
            let data: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            let text = encode(&data);
            assert_eq!(decode(&text), Ok(data), "len {len}");
        }
    }

    #[test]
    fn forgiving_decoding() {
        let data = b"overlan";
        let text = encode(data);
        let messy = format!(" {}-{} ", text[..4].to_lowercase(), &text[4..]);
        assert_eq!(decode(&messy), Ok(data.to_vec()));
        assert_eq!(decode("0O"), Ok(vec![0]));
        assert_eq!(decode("I0"), decode("10"));
        assert_eq!(decode("L0"), Ok(vec![8]));
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode("U").is_err(), "U is not in the alphabet");
        assert!(decode("#").is_err());
        assert!(decode("ZZ").is_err(), "non-zero trailing bits");
    }
}
