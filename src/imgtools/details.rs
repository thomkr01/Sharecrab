//! What a file says about itself: its size and date, and the texts and camera data in a picture.

use super::{open, size};
use std::path::Path;

/// A text in a part of a PNG and its name, if it's a part with a text. (It comes in three kinds.)
pub(super) fn png_text(kind: &[u8], body: &[u8]) -> Option<(String, String)> {
    const MOST: usize = 400;
    let plain = |bytes: &[u8]| -> String { bytes.iter().map(|b| *b as char).take(MOST).collect() };
    let unpacked = |bytes: &[u8]| {
        let mut all = Vec::new();
        // (A few bytes can unpack to any size.)
        let _ = std::io::Read::read_to_end(&mut std::io::Read::take(flate2::read::ZlibDecoder::new(bytes), 64 << 10), &mut all);
        all
    };
    let mut parts = body.splitn(2, |b| *b == 0);
    let (name, rest) = (parts.next()?, parts.next().unwrap_or_default());
    let text = match kind {
        b"tEXt" => plain(rest),
        b"zTXt" => plain(&unpacked(rest.get(1..)?)),
        b"iTXt" => {
            let packed = *rest.first()? == 1;
            // (The language and the name in that language stand before it.)
            let text = rest.get(2..)?.splitn(3, |b| *b == 0).nth(2)?;
            let text = if packed { unpacked(text).into() } else { std::borrow::Cow::from(text) };
            String::from_utf8_lossy(&text).chars().take(MOST).collect()
        }
        _ => return None,
    };
    Some((if name.is_empty() { "Text".into() } else { plain(name) }, text))
}

/// What a file says about itself: size, dates, picture size, PNG texts, camera data.
pub fn metadata(path: &Path) -> Vec<(String, String)> {
    let mut v = Vec::new();
    if let Ok(m) = std::fs::metadata(path) {
        v.push(("Size".into(), format!("{} bytes", m.len())));
        if let Ok(t) = m.modified() {
            v.push(("Changed".into(), crate::history::local_time_text(t)));
        }
    }
    let size = if crate::ownreaders::kind(path).is_some() { open(path).ok().map(|p| p.dimensions()) } else { size(path) };
    if let Some((w, h)) = size {
        v.push(("Picture".into(), format!("{w} × {h}")));
    }
    // (Any file can be asked about, also a video of many GB: what is said in a picture stands early in it.)
    let mut data = Vec::new();
    if std::fs::File::open(path).and_then(|f| std::io::Read::read_to_end(&mut std::io::Read::take(f, 256 << 20), &mut data)).is_err() {
        return v;
    }
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut i = 8;
        while i + 12 <= data.len() {
            let len = u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) as usize;
            let Some(body) = data.get(i + 8..(i + 8).saturating_add(len)) else { break };
            v.extend(png_text(&data[i + 4..i + 8], body));
            i += 12 + len;
        }
    }
    // (Some programs write it with small faults. What can be read is shown.)
    let read = exif::Reader::new().continue_on_error(true).read_from_container(&mut std::io::Cursor::new(&data));
    if let Ok(x) = read.or_else(|e| e.distill_partial_result(|_| {})) {
        for f in x.fields().take(80) {
            v.push((f.tag.to_string(), f.display_value().with_unit(&x).to_string().chars().take(200).collect()));
        }
    }
    v
}
