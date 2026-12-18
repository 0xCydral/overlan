//! Compression of a report's JSON: gzip, which the server keeps as it is.

use std::io::{self, Read, Write};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

/// Compresses `bytes`.
pub fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::new(6));
    // Writing into a `Vec` cannot fail.
    let _ = encoder.write_all(bytes);
    encoder.finish().unwrap_or_default()
}

/// Decompresses `bytes`, refusing more than `limit` bytes of output (a
/// document is read from a report that anybody on the network may have
/// sent).
///
/// # Errors
///
/// Not gzip, or larger than `limit` once decompressed.
pub fn gunzip(bytes: &[u8], limit: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    GzDecoder::new(bytes)
        .take(limit as u64 + 1)
        .read_to_end(&mut out)?;
    if out.len() > limit {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "report too large"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_round_trips_and_a_bomb_is_refused() {
        let text = br#"{"game":"x"}"#.repeat(50);
        let packed = gzip(&text);
        assert!(packed.len() < text.len());
        assert_eq!(gunzip(&packed, 10_000).ok(), Some(text.clone()));
        assert!(gunzip(&packed, text.len() - 1).is_err());
        assert!(gunzip(b"not gzip", 100).is_err());
        let bomb = gzip(&vec![0u8; 10_000_000]);
        assert!(bomb.len() < 20_000);
        assert!(gunzip(&bomb, 100_000).is_err());
    }
}
