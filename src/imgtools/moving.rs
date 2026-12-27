//! Taking the personal details out of an animated AVIF or JPEG XL. Sharecrab can't write these kinds, so what isn't a
//! picture is taken out of the file as it is. None: that can't be done safely.

use heifer_isobmff::boxes::{parse_handler, parse_item_infos, parse_item_locations, ConstructionMethod};
use heifer_isobmff::is_image_item;
use std::ops::Range;

/// A box in such a file: its kind, where it begins and what is in it.
struct Part {
    kind: [u8; 4],
    at: usize,
    inside: Range<usize>,
}

/// The boxes that lie one after the other in this part of the file.
fn parts(d: &[u8], within: Range<usize>) -> Option<Vec<Part>> {
    let (mut all, mut at) = (Vec::new(), within.start);
    while at < within.end {
        let head = d.get(at..at + 8).filter(|_| at + 8 <= within.end)?;
        let (start, len) = match u32::from_be_bytes(head[..4].try_into().ok()?) {
            0 => (8, within.end - at),
            1 => (16, usize::try_from(u64::from_be_bytes(d.get(at + 8..at + 16)?.try_into().ok()?)).ok()?),
            len => (8, len as usize),
        };
        let end = at.checked_add(len).filter(|end| len >= start && *end <= within.end)?;
        all.push(Part { kind: head[4..].try_into().ok()?, at, inside: at + start..end });
        at = end;
    }
    Some(all)
}

/// A JPEG XL without the boxes that are no part of the picture. (Nothing in it says where another box lies.)
pub fn jxl(d: &[u8]) -> Option<Vec<u8>> {
    // (The picture alone, which has no place for details.)
    if d.starts_with(b"\xff\x0a") {
        return Some(d.to_vec());
    }
    let kept = parts(d, 0..d.len())?.into_iter().filter(|p| [b"JXL ", b"ftyp", b"jxll", b"jxlc", b"jxlp", b"jxli", b"jhgm"].contains(&&p.kind));
    Some(kept.flat_map(|p| &d[p.at..p.inside.end]).copied().collect())
}

/// Details beside the pictures become empty ones of the same kind, so that they can still be read.
/// (The turn of the picture isn't in there: such a file says it elsewhere.)
const EXIF: &[u8] = b"\0\0\0\0II*\0\x08\0\0\0\0\0\0\0\0\0";
const XMP: &[u8] = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"/>"#;

/// What is to be written over, with what, and what fills the rest of it.
type Over = (Range<usize>, &'static [u8], u8);

/// An AVIF whose details are written over. (Its pictures are found by their place in the file, so nothing in it moves.)
pub fn avif(mut d: Vec<u8>) -> Option<Vec<u8>> {
    let (mut over, mut pictures) = (Vec::new(), Vec::new());
    look(&d, 0..d.len(), 0, &mut over, &mut pictures)?;
    for (area, text, rest) in over {
        if pictures.iter().any(|p: &Range<usize>| p.start < area.end && area.start < p.end) {
            return None;
        }
        let space = d.get_mut(area)?;
        space.fill(rest);
        if let Some(space) = space.get_mut(..text.len()) {
            space.copy_from_slice(text);
        }
    }
    Some(d)
}

/// What a list of items beside the pictures says: which are pictures, and which details.
fn items(d: &[u8], own: &[Part], over: &mut Vec<Over>, pictures: &mut Vec<Range<usize>>) -> Option<()> {
    let find = |kind: &[u8; 4]| own.iter().find(|p| p.kind == *kind).map(|p| p.inside.clone());
    let (Some(infos), Some(places)) = (find(b"iinf"), find(b"iloc")) else { return Some(()) };
    let infos = parse_item_infos(&d[infos]).ok()?;
    for place in parse_item_locations(&d[places]).ok()? {
        let is = infos.iter().find(|i| i.id == place.id)?;
        let base = match place.construction_method {
            ConstructionMethod::File => 0,
            ConstructionMethod::Idat => find(b"idat")?.start,
            _ => return None,
        };
        for part in place.extents {
            let start = base.checked_add(usize::try_from(part.offset).ok()?)?;
            let area = start..start.checked_add(usize::try_from(part.length).ok().filter(|l| *l > 0)?)?;
            match &is.item_type.0 {
                b"Exif" => over.push((area, EXIF, 0)),
                b"mime" if is.content_type.as_deref() == Some("application/rdf+xml") => over.push((area, XMP, b' ')),
                b"mime" | b"uri " => over.push((area, &[], 0)),
                b"tmap" => pictures.push(area),
                _ if is_image_item(is.item_type) => pictures.push(area),
                _ => return None,
            }
        }
    }
    Some(())
}

/// Finds them in this part of the file, and where its still pictures lie. `depth`: how many boxes it lies in.
fn look(d: &[u8], within: Range<usize>, depth: usize, over: &mut Vec<Over>, pictures: &mut Vec<Range<usize>>) -> Option<()> {
    for part in parts(d, within)? {
        let inside = part.inside.clone();
        match &part.kind {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"moof" | b"traf" | b"iprp" | b"ipco" if depth < 8 => look(d, inside, depth + 1, over, pictures)?,
            // (Also the texts that somebody wrote about a picture, and when it was made and changed.)
            b"udta" | b"uuid" | b"free" | b"skip" | b"udes" | b"crtt" | b"mdft" | b"xml " | b"bxml" | b"meco" | b"prft" | b"emsg" => free(&part, over),
            b"mvhd" | b"tkhd" | b"mdhd" => {
                let long = if *d.get(inside.start)? == 0 { 8 } else { 16 };
                over.push((inside.start + 4..(inside.start + 4 + long).min(inside.end), &[], 0));
            }
            // (A track of something that isn't a picture.)
            b"hdlr" if ![*b"pict", *b"auxv"].contains(&parse_handler(&d[inside.clone()]).ok()?.0) => return None,
            // (Names that a program or a person gave.)
            b"hdlr" => over.push((inside.start + 24..inside.end, &[], 0)),
            b"iinf" => {
                let start = inside.start + if *d.get(inside.start)? == 0 { 6 } else { 8 };
                for item in parts(d, start..inside.end)? {
                    let name = item.inside.start + match *d.get(item.inside.start)? {
                        2 => 12,
                        3 => 14,
                        _ => return None,
                    };
                    let long = d.get(name..item.inside.end)?.iter().position(|b| *b == 0)?;
                    over.push((name..name + long, &[], b' '));
                }
            }
            b"meta" => {
                items(d, &parts(d, inside.start + 4..inside.end)?, over, pictures)?;
                // (The one of a track or of the whole film says nothing about how they look.)
                if depth > 0 {
                    free(&part, over);
                } else {
                    look(d, inside.start + 4..inside.end, 1, over, pictures)?;
                }
            }
            _ => {}
        }
    }
    Some(())
}

/// The whole box becomes one that is left free.
fn free(part: &Part, over: &mut Vec<Over>) {
    over.push((part.at + 4..part.at + 8, b"free", 0));
    over.push((part.inside.clone(), &[], 0));
}
