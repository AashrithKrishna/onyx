//! Mozilla's lz4 container: `mozLz40\0`, a 4-byte little-endian size, then one lz4 block.

use crate::model::{ImportError, Result};

const MAGIC: &[u8; 8] = b"mozLz40\0";
/// Session files are a few MB; refuse a header that asks for more than this.
const MAX_SIZE: usize = 256 * 1024 * 1024;

pub fn decode(bytes: &[u8]) -> Result<Vec<u8>> {
    let bad = |detail: &str| ImportError::Malformed {
        what: "mozlz4",
        detail: detail.to_owned(),
    };
    if bytes.len() < 12 || &bytes[..8] != MAGIC {
        return Err(bad("missing mozLz40 header"));
    }
    let size = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes")) as usize;
    if size > MAX_SIZE {
        return Err(bad("declared size is too large"));
    }
    lz4_flex::block::decompress(&bytes[12..], size).map_err(|e| bad(&e.to_string()))
}

#[cfg(test)]
pub fn encode(data: &[u8]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(lz4_flex::block::compress(data));
    out
}
