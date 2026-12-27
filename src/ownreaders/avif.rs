//! AVIF: pictures and animations packed as AV1.

use super::{heif, Colours, Curve, Frames};
use heifer::{HeifFile, Options};
use heifer_av1_dec::FrameParser;
use heifer_isobmff::boxes::Property;
use image::{DynamicImage, ImageBuffer};
use moxcms::{ColorProfile, TransferCharacteristics};

/// Whether a file that starts like this is one.
pub fn is_one(start: &[u8]) -> bool {
    heif::brands(start).any(|b| b == b"avif" || b == b"avis")
}

/// (An animation can have a still picture too, for programs that show no animations.)
fn is_animation(about: &heifer::ImageInfo, file: &[u8]) -> bool {
    about.has_sequence && (!about.has_primary_image || heif::brands(file).next() == Some(b"avis"))
}

pub fn moves(file: &[u8]) -> Result<bool, String> {
    Ok(is_animation(&heifer::read_info(file).map_err(said)?, file))
}

pub fn read(mut file: Vec<u8>, to: &mut Frames) -> Result<(), String> {
    play_once(&mut file, &TIMES_SHOWN);
    let file = &file[..];
    let about = heifer::read_info(file).map_err(said)?;
    let size = (about.width, about.height);
    to.room(size)?;
    let parts = HeifFile::parse(file).ok();
    if !parts.as_ref().is_none_or(heif::tiles_fit) {
        return Err("This picture is damaged (its tiles don't fit)".into());
    }
    let colours = parts.as_ref().map_or_else(|| meaning(in_the_track(file), None), colours);
    let how = Options::new().with_max_pixels(to.left / 4);
    if is_animation(&about, file) {
        let times = heifer::read_sequence(file).map_err(said)?.map(|s| s.frames).unwrap_or_default();
        for (frame, time) in heifer::decode_sequence_with_options(file, &how).map_err(said)?.zip(times).take(to.most) {
            let img = deep(frame.map_err(said)?)?;
            to.add(turned(img, parts.as_ref()), &colours, time.duration * 1000.0)?;
        }
        return Ok(());
    }
    // More than 8 bits a colour take twice the room. Where that is too much, 8 have to do.
    let img = if about.bit_depth > 8 && crate::colours::room_to_read(size.0 as u64 * size.1 as u64, 8) {
        deep(heifer::decode_with_options(file, &how).map_err(said)?)?
    } else {
        let img = heifer::decode_rgba8(file, &how).map_err(said)?;
        DynamicImage::ImageRgba8(ImageBuffer::from_raw(img.width, img.height, img.data).ok_or("This picture is damaged")?)
    };
    to.add(img, &colours, 0.0)
}

/// A picture of 8 to 16 bits a colour, its numbers spread over all 16.
fn deep(mut img: heifer::Image) -> Result<DynamicImage, String> {
    let most = img.max_value().max(1) as u32;
    if most < u16::MAX as u32 {
        img.data.iter_mut().for_each(|v| *v = ((*v as u32 * u16::MAX as u32 + most / 2) / most).min(u16::MAX as u32) as u16);
    }
    ImageBuffer::from_raw(img.width, img.height, img.data).map(DynamicImage::ImageRgba16).ok_or("This picture is damaged".into())
}

/// Where each track of an animation says how often it is shown.
const TIMES_SHOWN: [&[u8; 4]; 4] = [b"moov", b"trak", b"edts", b"elst"];

/// An animation can say that it's shown several times, up to forever. Each time would be unpacked again, so
/// that is taken out of the file. The viewer plays every animation again and again.
/// `way`: the box to look for, and those to look for in it. (No deeper: a file can have any number of boxes in each other.)
fn play_once(boxes: &mut [u8], way: &[&[u8; 4]]) {
    let Some((wanted, inside)) = way.split_first() else { return };
    let mut rest = boxes;
    while let Some((head, _)) = rest.split_first_chunk::<8>() {
        let (kind, mut start) = ([head[4], head[5], head[6], head[7]], 8);
        let len = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
            0 => rest.len(),
            1 => {
                start = 16;
                rest.get(8..16).and_then(|l| usize::try_from(u64::from_be_bytes(l.try_into().ok()?)).ok()).unwrap_or(0)
            }
            len => len as usize,
        };
        if len < start || len > rest.len() {
            return;
        }
        let (this, after) = rest.split_at_mut(len);
        if kind == **wanted {
            if !inside.is_empty() {
                play_once(&mut this[start..], inside);
            } else if len >= start + 4 {
                // (The version, then three bytes of flags. The last bit is "again".)
                this[start + 3] &= !1;
            }
        }
        rest = after;
    }
}

/// A picture of an animation the way up that the file asks for. (A still one comes so.)
fn turned(mut img: DynamicImage, parts: Option<&HeifFile>) -> DynamicImage {
    for how in parts.and_then(|p| p.item_properties(p.primary_id).ok()).into_iter().flatten() {
        img = match how {
            // (To the left, in quarter turns.)
            Property::Rotation(1) => img.rotate270(),
            Property::Rotation(2) => img.rotate180(),
            Property::Rotation(3) => img.rotate90(),
            Property::Mirror(true) => img.flipv(),
            Property::Mirror(false) => img.fliph(),
            _ => img,
        };
    }
    img
}

fn colours(parts: &HeifFile) -> Colours {
    let profile = parts.icc_profile(parts.primary_id).ok().flatten().and_then(|c| ColorProfile::new_from_slice(c).ok());
    meaning(heif::said_colours(parts, in_the_picture), profile)
}

/// What the numbers mean, from the red, green and blue and the curve that are named, or from a profile.
fn meaning(named: Option<(u16, u16)>, profile: Option<ColorProfile>) -> Colours {
    let (primaries, curve) = named.unwrap_or((1, 13));
    match curve {
        16 => return Colours::Light(Curve::Pq, heif::in_primaries(primaries, TransferCharacteristics::Linear)),
        18 => return Colours::Light(Curve::Hlg, heif::in_primaries(primaries, TransferCharacteristics::Linear)),
        _ => {}
    }
    let curve = match curve {
        4 => TransferCharacteristics::Bt470M,
        5 => TransferCharacteristics::Bt470Bg,
        8 => TransferCharacteristics::Linear,
        // (A video's curve counts as the screen's, as for iPhone photos: it would make the picture pale.)
        _ => TransferCharacteristics::Srgb,
    };
    let plain = matches!(primaries, 0..=2) && curve == TransferCharacteristics::Srgb;
    Colours::Profile(profile.or_else(|| (!plain).then(|| heif::in_primaries(primaries, curve))))
}

/// The red, green and blue and the curve that the packed picture itself names.
fn in_the_picture(parts: &HeifFile, id: u32) -> Option<(u16, u16)> {
    named(&parts.av1_config(id).ok()??.config_obus, &parts.item_data(id).ok()?)
}

/// The same for an animation without a still picture.
fn in_the_track(file: &[u8]) -> Option<(u16, u16)> {
    let tracks = heifer_isobmff::track::parse_tracks(file).ok()?;
    tracks.iter().filter(|t| t.auxiliary_type.is_none()).find_map(|t| named(&t.av1_config.as_ref()?.config_obus, t.sample_data(file, 0).ok()?))
}

fn named(config: &[u8], picture: &[u8]) -> Option<(u16, u16)> {
    let frames = FrameParser::from_config(config).ok()?.parse(picture).ok()?;
    let said = &frames.first()?.sequence.color;
    // (2: it doesn't say.)
    (said.color_primaries != 2 && said.transfer_characteristics != 2).then_some((said.color_primaries.into(), said.transfer_characteristics.into()))
}

fn said(e: heifer::Error) -> String {
    match e {
        heifer::Error::Unsupported(what) => format!("Sharecrab can't read this kind of AVIF picture ({what})"),
        e => format!("This picture is damaged ({e})"),
    }
}

/// One with a great many boxes in each other is only damaged.
#[test]
fn boxes_in_boxes_do_no_harm() {
    let mut file = b"\0\0\0\x10ftypavif\0\0\0\0".to_vec();
    for n in (1..=500_000u32).rev() {
        file.extend((n * 8).to_be_bytes());
        file.extend(b"moov");
    }
    assert!(read(file, &mut Frames { frames: Vec::new(), left: crate::colours::LIMIT, most: 1 }).is_err());
}
