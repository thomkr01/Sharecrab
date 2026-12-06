//! Private details out of a recording's MP4, without touching its video or sound.
//!
//! Windows' writer stores the time the recording was made (in the movie, track and media
//! headers), its own version ("6.2.09200.0", in a `uuid` box) and an empty tag list (`udta`). The
//! times become zero and the other boxes become `free` (padding players skip), each in place:
//! the file keeps its size and every offset, so nothing is re-encoded and no quality is lost.

use std::path::Path;

/// Containers whose children are looked into.
const CONTAINERS: [&[u8; 4]; 5] = [b"moov", b"trak", b"mdia", b"minf", b"stbl"];

/// Clean the boxes in `d[start..end]`; returns how many were changed.
fn clean(d: &mut [u8], start: usize, end: usize, depth: u32) -> usize {
    let mut changed = 0;
    let mut i = start;
    while i + 8 <= end {
        let mut size = u32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]) as u64;
        let mut head = 8usize;
        if size == 1 {
            if i + 16 > end {
                break;
            }
            size = u64::from_be_bytes(d[i + 8..i + 16].try_into().unwrap_or([0; 8]));
            head = 16;
        } else if size == 0 {
            size = (end - i) as u64;
        }
        let Some(box_end) = i.checked_add(size as usize).filter(|e| *e <= end && size as usize >= head) else { break };
        let kind: [u8; 4] = [d[i + 4], d[i + 5], d[i + 6], d[i + 7]];
        match &kind {
            // The writer's version, and the (empty) tag list: padding now.
            b"uuid" => {
                d[i + 4..i + 8].copy_from_slice(b"free");
                d[i + head..box_end].iter_mut().for_each(|b| *b = 0);
                changed += 1;
            }
            b"udta" if depth >= 1 => {
                d[i + 4..i + 8].copy_from_slice(b"free");
                d[i + head..box_end].iter_mut().for_each(|b| *b = 0);
                changed += 1;
            }
            // Creation and change times: version 0 has 32-bit times, version 1 64-bit.
            b"mvhd" | b"tkhd" | b"mdhd" => {
                let body = i + head;
                if body + 4 <= box_end {
                    let n = if d[body] == 1 { 16 } else { 8 };
                    if body + 4 + n <= box_end {
                        d[body + 4..body + 4 + n].iter_mut().for_each(|b| *b = 0);
                        changed += 1;
                    }
                }
            }
            k if CONTAINERS.iter().any(|c| *c == k) && depth < 6 => {
                changed += clean(d, i + head, box_end, depth + 1);
            }
            _ => {}
        }
        i = box_end;
    }
    changed
}

/// Clean an MP4 held in memory. Returns how many details were cleared.
pub fn clean_bytes(d: &mut [u8]) -> usize {
    let n = d.len();
    clean(d, 0, n, 0)
}

/// Clean an MP4 file in place (its `moov` box only is read and rewritten).
pub fn clean_file(path: &Path) -> Result<usize, String> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path).map_err(|e| e.to_string())?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    // Walk the top-level boxes (the media data can be gigabytes): the writer's version box
    // becomes padding, and the moov box is cleaned.
    let mut at = 0u64;
    let mut changed = 0;
    let mut found_moov = false;
    while at + 8 <= len {
        let mut head = [0u8; 16];
        f.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
        f.read_exact(&mut head[..8]).map_err(|e| e.to_string())?;
        let mut size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as u64;
        if size == 1 {
            f.read_exact(&mut head[8..16]).map_err(|e| e.to_string())?;
            size = u64::from_be_bytes(head[8..16].try_into().unwrap_or([0; 8]));
        } else if size == 0 {
            size = len - at;
        }
        if size < 8 || at + size > len {
            return Err("not a readable MP4".into());
        }
        if &head[4..8] == b"uuid" && size <= 64 * 1024 {
            // Padding now, its words gone too.
            let mut blank = vec![0u8; size as usize - 4];
            blank[..4].copy_from_slice(b"free");
            if head[0..4] == 1u32.to_be_bytes() {
                // A 64-bit size follows the type: kept.
                blank[4..12].copy_from_slice(&head[8..16]);
            }
            f.seek(SeekFrom::Start(at + 4)).map_err(|e| e.to_string())?;
            f.write_all(&blank).map_err(|e| e.to_string())?;
            changed += 1;
        }
        if &head[4..8] == b"moov" {
            if size > 256 * 1024 * 1024 {
                return Err("its index is too big".into());
            }
            found_moov = true;
            let mut moov = vec![0u8; size as usize];
            f.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
            f.read_exact(&mut moov).map_err(|e| e.to_string())?;
            let n = clean_bytes(&mut moov);
            if n > 0 {
                f.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
                f.write_all(&moov).map_err(|e| e.to_string())?;
            }
            changed += n;
        }
        at += size;
    }
    f.flush().map_err(|e| e.to_string())?;
    if found_moov { Ok(changed) } else { Err("no moov box".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    /// Times zeroed, the writer's version and tag list turned into padding, sizes unchanged.
    #[test]
    fn clears_times_and_writer() {
        let mut mvhd = vec![0u8; 100];
        mvhd[4..8].copy_from_slice(&0xE73A_0000u32.to_be_bytes());
        mvhd[8..12].copy_from_slice(&0xE73A_0001u32.to_be_bytes());
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes()); // timescale stays
        let uuid = boxed(b"uuid", b"0123456789abcdef6.2.09200.0");
        let udta = boxed(b"udta", &boxed(b"meta", &[0u8; 12]));
        let mut tkhd = vec![0u8; 84];
        tkhd[4..8].copy_from_slice(&7u32.to_be_bytes());
        let trak = boxed(b"trak", &boxed(b"tkhd", &tkhd));
        let moov_body = [boxed(b"mvhd", &mvhd), trak, uuid, udta].concat();
        let mut file = [boxed(b"ftyp", b"isom\0\0\0\0"), boxed(b"moov", &moov_body), boxed(b"mdat", &[1, 2, 3])].concat();
        let before = file.clone();
        assert_eq!(clean_bytes(&mut file), 4);
        assert_eq!(file.len(), before.len());
        let s = String::from_utf8_lossy(&file).to_string();
        assert!(!s.contains("uuid") && !s.contains("udta") && !s.contains("6.2.09200"), "{s}");
        let at = s.find("mvhd").unwrap();
        assert_eq!(&file[at + 8..at + 16], &[0; 8], "times cleared");
        assert_eq!(&file[at + 16..at + 20], &1000u32.to_be_bytes(), "timescale kept");
        assert!(file.ends_with(&[1, 2, 3]), "media untouched");
    }
}

#[cfg(test)]
mod real_file {
    /// A real recording (a copy, named by SHARECRAB_TEST_MP4): run on purpose with --ignored.
    #[test]
    #[ignore]
    fn cleans_a_real_recording() {
        let Ok(p) = std::env::var("SHARECRAB_TEST_MP4") else { return };
        let before = std::fs::metadata(&p).unwrap().len();
        let n = super::clean_file(std::path::Path::new(&p)).unwrap();
        eprintln!("cleared {n} details");
        assert!(n > 0);
        assert_eq!(std::fs::metadata(&p).unwrap().len(), before);
    }
}
