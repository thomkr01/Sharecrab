//! The SHA-256 of a file, and the one that a .sha256 file names.

use sha2::{Digest, Sha256};
use std::path::Path;

/// The fingerprint in a .sha256 file: the first 64 hex digits ("HASH" or "HASH  name"), small letters.
pub fn expected_sha256(text: &str) -> Option<String> {
    let word = text.split_whitespace().next()?.trim_start_matches('\u{feff}');
    (word.len() == 64 && word.chars().all(|c| c.is_ascii_hexdigit())).then(|| word.to_ascii_lowercase())
}

/// That of a file, which is never in memory as a whole.
pub fn sha256_of(file: &Path) -> std::io::Result<String> {
    let (mut file, mut sum, mut buf) = (std::fs::File::open(file)?, Sha256::new(), vec![0; 64 << 10]);
    while let n @ 1.. = std::io::Read::read(&mut file, &mut buf)? {
        sum.update(&buf[..n]);
    }
    Ok(sum.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
