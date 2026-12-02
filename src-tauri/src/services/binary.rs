//! Binary inspection for non-SQLite files.
//!
//! Reports magic bytes, a guessed format, and a Shannon-entropy estimate over a
//! sample of the file. High entropy (close to 8 bits/byte) with no recognizable
//! header strongly suggests the data is encrypted or compressed — which is
//! exactly the case for Zalo's `ftsm_*.db` message stores.

use std::io::Read;
use std::path::Path;

use serde::Serialize;

use crate::error::AppResult;

/// Bytes sampled from the file head for magic + entropy analysis.
const SAMPLE_BYTES: usize = 8192;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BinaryInfo {
    pub size: u64,
    /// Hex of the first bytes, e.g. "53514c69746520...".
    pub magic_hex: String,
    pub detected_type: String,
    /// Shannon entropy in bits/byte over the sample (0.0 – 8.0).
    pub entropy: f64,
    pub likely_encrypted: bool,
    pub likely_compressed: bool,
}

pub fn analyze(path: &Path) -> AppResult<BinaryInfo> {
    let size = std::fs::metadata(path)?.len();
    let mut file = std::fs::File::open(path)?;
    let mut sample = vec![0u8; SAMPLE_BYTES];
    let read = file.read(&mut sample)?;
    sample.truncate(read);

    let entropy = shannon_entropy(&sample);
    let detected = detect_type(&sample);
    let compressed = is_compressed(&sample);

    // Encrypted heuristic: very high entropy AND no known container header.
    let likely_encrypted = entropy > 7.5 && detected == "unknown" && !compressed;

    Ok(BinaryInfo {
        size,
        magic_hex: hex_prefix(&sample, 16),
        detected_type: detected.to_string(),
        entropy,
        likely_encrypted,
        likely_compressed: compressed,
    })
}

fn hex_prefix(bytes: &[u8], n: usize) -> String {
    bytes
        .iter()
        .take(n)
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

fn shannon_entropy(data: &[u8]) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts = [0u64; 256];
    for &b in data {
        counts[b as usize] += 1;
    }
    let len = data.len() as f64;
    counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = c as f64 / len;
            -p * p.log2()
        })
        .sum()
}

fn is_compressed(data: &[u8]) -> bool {
    matches!(
        data,
        [0x1f, 0x8b, ..]              // gzip
            | [0x50, 0x4b, 0x03, 0x04, ..] // zip
            | [0x42, 0x5a, 0x68, ..]  // bzip2
            | [0x28, 0xb5, 0x2f, 0xfd, ..] // zstd
            | [0xfd, 0x37, 0x7a, 0x58, 0x5a, ..] // xz
    )
}

fn detect_type(data: &[u8]) -> &'static str {
    match data {
        [0x53, 0x51, 0x4c, 0x69, 0x74, 0x65, ..] => "sqlite",
        [0xff, 0xd8, 0xff, ..] => "jpeg",
        [0x89, 0x50, 0x4e, 0x47, ..] => "png",
        [0x47, 0x49, 0x46, 0x38, ..] => "gif",
        [0x52, 0x49, 0x46, 0x46, _, _, _, _, 0x57, 0x45, 0x42, 0x50, ..] => "webp",
        [0x42, 0x4d, ..] => "bmp",
        [0x25, 0x50, 0x44, 0x46, ..] => "pdf",
        [0x1f, 0x8b, ..] => "gzip",
        [0x50, 0x4b, 0x03, 0x04, ..] => "zip",
        [_, _, _, _, 0x66, 0x74, 0x79, 0x70, ..] => "mp4/mov",
        [0x7b, ..] | [0x5b, ..] => "json/text",
        _ => "unknown",
    }
}
