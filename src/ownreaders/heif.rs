//! What an AVIF picture and an iPhone photo have in common: the same kind of file around the packed pictures.

use heifer_isobmff::boxes::{ColorInfo, Property};
use heifer_isobmff::HeifFile;
use moxcms::{CicpColorPrimaries, CicpProfile, ColorProfile, MatrixCoefficients, TransferCharacteristics};

/// The kinds a file says it is, the main one first. `start`: its first bytes.
pub fn brands(start: &[u8]) -> impl Iterator<Item = &[u8]> {
    let len = start.get(..8).filter(|s| s[4..] == *b"ftyp").map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize);
    // (Between the first and the others stands a version, which is no kind.)
    len.and_then(|len| start.get(8..len.min(start.len()))).unwrap_or_default().chunks_exact(4)
}

/// Whether each tile of a picture is needed for its size. Without this, a small file that names a
/// great many tiles makes the reader ask for gigabytes.
pub fn tiles_fit(parts: &HeifFile) -> bool {
    parts.items.iter().filter(|i| i.item_type.0 == *b"grid").all(|i| {
        let tile = parts.referenced_items(i.id, b"dimg").first().and_then(|t| parts.image_size(*t).ok()?);
        let (Ok(grid), Some((w, h))) = (parts.grid(i.id), tile) else { return false };
        let needed = |tiles: u16, tile: u32, all: u32| (tiles as u64).saturating_sub(1) * (tile as u64) < all as u64;
        needed(grid.columns, w, grid.output_width) && needed(grid.rows, h, grid.output_height)
    })
}

/// The red, green and blue and the curve that a picture names. One of many tiles can say it in the
/// first one; `in_the_picture` looks inside the packed picture.
pub fn said_colours(parts: &HeifFile, in_the_picture: impl Fn(&HeifFile, u32) -> Option<(u16, u16)>) -> Option<(u16, u16)> {
    let mut id = parts.primary_id;
    // (An overlay of pictures of many tiles is the deepest there is.)
    for _ in 0..4 {
        let named = parts.item_properties(id).ok()?.find_map(|p| match p {
            Property::Color(ColorInfo::Nclx { primaries, transfer, .. }) => Some((*primaries, *transfer)),
            _ => None,
        });
        if let Some(said) = named.or_else(|| in_the_picture(parts, id)) {
            return Some(said);
        }
        id = *parts.referenced_items(id, b"dimg").first()?;
    }
    None
}

/// The colours with this red, green and blue (as in ITU-T H.273; what isn't known counts as the screen's).
pub fn in_primaries(primaries: u16, curve: TransferCharacteristics) -> ColorProfile {
    let named = u8::try_from(primaries).ok().and_then(|p| CicpColorPrimaries::try_from(p).ok());
    let color_primaries = named.filter(|p| !matches!(p, CicpColorPrimaries::Reserved | CicpColorPrimaries::Unspecified)).unwrap_or(CicpColorPrimaries::Bt709);
    ColorProfile::new_from_cicp(CicpProfile { color_primaries, transfer_characteristics: curve, matrix_coefficients: MatrixCoefficients::Identity, full_range: true })
}
