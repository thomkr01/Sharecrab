//! What a file says about itself: its size and date, and the texts and camera data in a picture.

use super::{open, size};
use std::path::Path;

/// The start of a long text. What is left out is said. (Adobe's begins with some hundred letters that name its
/// parts, before the author and the program.)
fn start(text: impl IntoIterator<Item = char>, most: usize) -> String {
    let mut text = text.into_iter();
    let mut start: String = text.by_ref().take(most).collect();
    if text.next().is_some() {
        start.push('…');
    }
    start
}

const LONG: usize = 8000;

/// A text in a part of a PNG and its name, if it's a part with a text. (It comes in three kinds.)
pub(super) fn png_text(kind: &[u8], body: &[u8]) -> Option<(String, String)> {
    let plain = |bytes: &[u8]| start(bytes.iter().map(|b| *b as char), LONG);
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
            start(String::from_utf8_lossy(&text).chars(), LONG)
        }
        _ => return None,
    };
    Some((if name.is_empty() { "Text".into() } else { plain(name) }, text))
}

/// The texts in the other kinds of picture: Adobe's stands as it is in all of them, and a JPEG can have comments.
pub(super) fn other_texts(data: &[u8]) -> Vec<(String, String)> {
    let text = |name: &str, bytes: &[u8]| (name.to_string(), start(String::from_utf8_lossy(bytes).trim_end_matches('\0').chars(), LONG));
    let find = |what: &[u8], from: usize| memchr::memmem::find(&data[from..], what).map(|at| from + at);
    let between = |start: &[u8], end: &[u8]| find(start, 0).and_then(|from| Some(&data[from..find(end, from)? + end.len()]));
    // (Its outer part may be left out.)
    let adobe = between(b"<x:xmpmeta", b"</x:xmpmeta>").or_else(|| between(b"<rdf:RDF", b"</rdf:RDF>"));
    let mut texts: Vec<_> = adobe.map(|xmp| text("XMP", xmp)).into_iter().collect();
    // (The parts of a JPEG up to its picture.)
    let mut i = 2;
    while let Some([0xFF, kind, a, b]) = data.get(i..i + 4).filter(|part| data.starts_with(&[0xFF, 0xD8]) && part[1] != 0xDA) {
        if *kind == 0xFF {
            // (A part can begin with more than one of these.)
            i += 1;
            continue;
        }
        let end = i + 2 + u16::from_be_bytes([*a, *b]) as usize;
        if *kind == 0xFE {
            texts.extend(data.get(i + 4..end).map(|comment| text("Comment", comment)));
        }
        i = end;
    }
    texts.extend(gif_comments(data).unwrap_or_default().iter().map(|comment| text("Comment", comment)));
    texts
}

/// The comments between the pictures of a GIF. None: it isn't one. (One that is cut off has those before its end.)
fn gif_comments(data: &[u8]) -> Option<Vec<Vec<u8>>> {
    let colours = |flags: u8| if flags & 0x80 == 0 { 0 } else { 3 << ((flags & 7) + 1) };
    // The parts from here on, each with its length before it, and what comes after them.
    let parts = |mut at: usize| {
        let mut all = Vec::new();
        while let Some(&len) = data.get(at).filter(|len| **len > 0) {
            all.extend_from_slice(data.get(at + 1..at + 1 + usize::from(len)).unwrap_or_default());
            at += 1 + usize::from(len);
        }
        (all, at + 1)
    };
    let mut comments = Vec::new();
    let mut at = 13 + colours(*data.get(10).filter(|_| data.starts_with(b"GIF8"))?);
    loop {
        at = match (data.get(at), data.get(at + 1)) {
            (Some(0x21), Some(kind)) => {
                let (all, next) = parts(at + 2);
                comments.extend((*kind == 0xFE).then_some(all));
                next
            }
            (Some(0x2C), _) => match data.get(at + 9) {
                Some(flags) => parts(at + 11 + colours(*flags)).1,
                None => return Some(comments),
            },
            _ => return Some(comments),
        };
    }
}

/// What a file says about itself: size, dates, picture size, texts, camera data.
pub fn metadata(path: &Path) -> Vec<(String, String)> {
    let mut v = Vec::new();
    if let Ok(m) = std::fs::metadata(path) {
        v.push(("Size".into(), format!("{} bytes", m.len())));
        if let Ok(t) = m.modified() {
            v.push(("Changed".into(), crate::history::local_time_text(t)));
        }
    }
    let own = crate::ownreaders::kind(path).is_some();
    let size = if own { open(path).ok().map(|p| p.dimensions()) } else { size(path) };
    if let Some((w, h)) = size {
        v.push(("Picture".into(), format!("{w} × {h}")));
    }
    // (Any file can be asked about, also a video of many GB. Only a picture says more.)
    if !own && crate::picturefiles::inside(path).is_none() {
        return v;
    }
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
    } else {
        v.extend(other_texts(&data));
    }
    // (Some programs write it with small faults. What can be read is shown.)
    let read = exif::Reader::new().continue_on_error(true).read_from_container(&mut std::io::Cursor::new(&data));
    if let Ok(x) = read.or_else(|e| e.distill_partial_result(|_| {})) {
        v.extend(x.fields().take(80).map(|f| (f.tag.to_string(), start(f.display_value().with_unit(&x).to_string().chars(), 200))));
        let more = x.fields().count().saturating_sub(80);
        if more > 0 {
            v.push(("Camera data".into(), format!("… and {more} more")));
        }
    }
    v
}
