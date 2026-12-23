//! iPhone photos (HEIC). The system reads them where it can. Where it can't, Sharecrab does it itself
//! when it was built with `--features heic`: the format is patented, so a build can leave that out.

use image::DynamicImage;
use moxcms::ColorProfile;
use std::path::Path;

/// Whether a file that starts like this is such a photo, whatever its name says.
pub fn is_photo(start: &[u8]) -> bool {
    let kinds = start.get(..8).filter(|s| s[4..] == *b"ftyp").map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize);
    // (The first is the main one. AVIF files can start with the same general kinds.)
    let mut kinds = kinds.and_then(|len| start.get(8..len.min(start.len()))).unwrap_or_default().chunks_exact(4);
    match kinds.next() {
        Some(b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"hevx") => true,
        Some(b"mif1" | b"msf1") => !kinds.any(|k| k == b"avif" || k == b"avis"),
        _ => false,
    }
}

/// The main picture of a photo, upright, and the colours it's in when it says so. An HDR photo comes
/// as light values, where 1 is white. `most`: the bytes its pixels may take.
pub fn read(path: &Path, most: u64) -> Result<(DynamicImage, Option<ColorProfile>), String> {
    match crate::sys::photos::read(path, most) {
        #[cfg(feature = "heic")]
        Err(why) if crate::sys::photos::needs_a_part(&why) => own::read(path, most),
        got => got,
    }
}

#[cfg(feature = "heic")]
mod own {
    use heifer::{HeifFile, Options, Region};
    use heifer_hevc_dec::{nal::NalUnit, params::ParameterSets};
    use heifer_isobmff::boxes::{ColorInfo, Property};
    use image::{DynamicImage, Rgb32FImage, RgbaImage};
    use moxcms::{CicpColorPrimaries, CicpProfile, ColorProfile, MatrixCoefficients, TransferCharacteristics};
    use std::io::Read;
    use std::path::Path;

    pub fn read(path: &Path, most: u64) -> Result<(DynamicImage, Option<ColorProfile>), String> {
        let mut file = Vec::new();
        let from = std::fs::File::open(path).map_err(|e| e.to_string())?;
        from.take(most).read_to_end(&mut file).map_err(|e| e.to_string())?;
        photo(&file, most)
    }

    pub fn photo(file: &[u8], most: u64) -> Result<(DynamicImage, Option<ColorProfile>), String> {
        let not_read = |e: heifer::Error| match e {
            heifer::Error::Unsupported(what) => format!("Sharecrab can't read this kind of photo ({what})"),
            e => format!("This photo is damaged ({e})"),
        };
        let about = heifer::read_info(file).map_err(not_read)?;
        let all = about.width as u64 * about.height as u64;
        if all == 0 || all > most / 4 {
            return Err("Image exceeds the decoded size limit".into());
        }
        let parts = HeifFile::parse(file).map_err(|e| format!("This photo is damaged ({e})"))?;
        if !tiles_fit(&parts) {
            return Err("This photo is damaged (its tiles don't fit)".into());
        }
        let profile = parts.icc_profile(parts.primary_id).ok().flatten().and_then(|c| ColorProfile::new_from_slice(c).ok());
        let (primaries, light) = said_colours(&parts, profile.is_none()).unwrap_or((1, false));
        // (In one piece, an HDR photo takes twice the room while it's read.)
        let tiles = tile_rows(&parts, &about);
        // (Light values take three times the room. Above 33 megapixels an HDR photo is read as any other.)
        if light && all <= if tiles.is_some() { most / 16 } else { most / 32 } {
            // (Whole rows of tiles, so that most are unpacked once.)
            let strip = tiles.map_or(about.height, |rows| (STRIP / about.width / rows).max(1) * rows);
            return Ok((light_values(file, (about.width, about.height), strip, primaries, most / 16).map_err(not_read)?.into(), None));
        }
        let how = Options::new().with_max_pixels(most / 4);
        let (got, colours) = if light {
            // (The reader itself makes these the screen's.)
            (heifer::decode_srgb_rgba8(file, &how), None)
        } else {
            // (The curve is taken as the screen's, as everywhere: the one that some phones name is a
            // video's, and would make the photo pale.)
            let colours = profile.or_else(|| [9, 11, 12].contains(&primaries).then(|| in_primaries(primaries, TransferCharacteristics::Srgb)));
            (heifer::decode_rgba8(file, &how), colours)
        };
        let got = got.map_err(not_read)?;
        let img = RgbaImage::from_raw(got.width, got.height, got.data).ok_or("This photo is damaged")?;
        Ok((img.into(), colours))
    }

    /// Whether each tile of a photo is needed for its size. Without this, a small file that names a
    /// great many tiles makes the reader ask for gigabytes.
    fn tiles_fit(parts: &HeifFile) -> bool {
        parts.items.iter().filter(|i| i.item_type.0 == *b"grid").all(|i| {
            let tile = parts.referenced_items(i.id, b"dimg").first().and_then(|t| parts.image_size(*t).ok()?);
            let (Ok(grid), Some((w, h))) = (parts.grid(i.id), tile) else { return false };
            let needed = |tiles: u16, tile: u32, all: u32| (tiles as u64).saturating_sub(1) * (tile as u64) < all as u64;
            needed(grid.columns, w, grid.output_width) && needed(grid.rows, h, grid.output_height)
        })
    }

    /// So many pixels of an HDR photo are read at once.
    const STRIP: u32 = 1 << 22;

    /// How many rows of a photo of tiles, as it's shown, one row of tiles is. None: heifer can only read
    /// it whole, because it has no plain tiles, or more goes on with them than turning them.
    fn tile_rows(parts: &HeifFile, about: &heifer::ImageInfo) -> Option<u32> {
        let tiles = parts.referenced_items(parts.primary_id, b"dimg");
        let changed = |id: u32, turned: bool| {
            parts.item_properties(id).map_or(true, |mut all| all.any(|p| matches!(p, Property::CleanAperture { .. }) || turned && matches!(p, Property::Rotation(_) | Property::Mirror(_))))
        };
        let added = |id: u32| !parts.referencing_items(id, b"auxl").is_empty() || !parts.referenced_items(id, b"pred").is_empty();
        let plain = |id: u32| parts.item(id).is_ok_and(|i| i.item_type.0 == *b"hvc1") && !changed(id, true) && !added(id);
        // (A picture for more light, "tmap", is unpacked again for each strip.)
        if parts.items.iter().any(|i| i.item_type.0 == *b"tmap") || changed(parts.primary_id, false) || added(parts.primary_id) || !tiles.iter().all(|t| plain(*t)) {
            return None;
        }
        let ((w, h), grid) = (parts.image_size(*tiles.first()?).ok()??, parts.grid(parts.primary_id).ok()?);
        // (A photo that lies on its side is turned.)
        let turned = (grid.output_width, grid.output_height) == (about.height, about.width);
        Some(if turned { w } else { h }.max(1))
    }

    /// An HDR photo's light in the screen's red, green and blue, read in strips of so many rows.
    pub fn light_values(file: &[u8], (w, h): (u32, u32), strip: u32, primaries: u16, most: u64) -> Result<Rgb32FImage, heifer::Error> {
        let to_screen = in_primaries(primaries, TransferCharacteristics::Linear).transform_matrix(&ColorProfile::new_srgb()).v.map(|row| row.map(|v| v as f32));
        let how = Options::new().with_max_pixels(most);
        let mut light = Vec::new();
        for y in (0..h).step_by(strip as usize) {
            let part = Region::new(0, y, w, strip.min(h - y));
            let mut got = heifer::decode_hdr_region_with_options(file, part, &how, f32::INFINITY)?.data;
            for p in got.as_chunks_mut::<3>().0 {
                *p = to_screen.map(|row| row[0] * p[0] + row[1] * p[1] + row[2] * p[2]);
            }
            if strip >= h {
                light = got;
            } else {
                light.reserve_exact(if y == 0 { w as usize * h as usize * 3 } else { 0 });
                light.extend_from_slice(&got);
            }
        }
        Rgb32FImage::from_raw(w, h, light).ok_or(heifer::Error::Invalid("its size is wrong"))
    }

    /// Which red, green and blue a photo says it's in, and whether it's an HDR photo (PQ or HLG). A
    /// photo of many tiles can say it in the first one, and a photo without a profile (`packed`) only
    /// inside the packed picture.
    fn said_colours(parts: &HeifFile, packed: bool) -> Option<(u16, bool)> {
        let mut id = parts.primary_id;
        // (An overlay of photos of many tiles is the deepest there is.)
        for _ in 0..4 {
            let named = parts.item_properties(id).ok()?.find_map(|p| match p {
                Property::Color(ColorInfo::Nclx { primaries, transfer, .. }) => Some((*primaries, *transfer)),
                _ => None,
            });
            if let Some((primaries, transfer)) = named.or_else(|| packed.then(|| in_the_picture(parts, id)).flatten()) {
                return Some((primaries, [16, 18].contains(&transfer)));
            }
            id = *parts.referenced_items(id, b"dimg").first()?;
        }
        None
    }

    /// The primaries and the curve that the packed picture itself names.
    fn in_the_picture(parts: &HeifFile, id: u32) -> Option<(u16, u16)> {
        let mut sets = ParameterSets::default();
        for packet in &parts.hevc_config(id).ok()??.nal_units {
            sets.add(&NalUnit::parse(packet).ok()?).ok()?;
        }
        let said = sets.sps.iter().flatten().find_map(|s| s.vui.as_ref())?;
        // (2: it doesn't say.)
        (said.colour_primaries != 2 && said.transfer_characteristics != 2).then_some((said.colour_primaries.into(), said.transfer_characteristics.into()))
    }

    fn in_primaries(primaries: u16, curve: TransferCharacteristics) -> ColorProfile {
        ColorProfile::new_from_cicp(CicpProfile {
            color_primaries: match primaries {
                9 => CicpColorPrimaries::Bt2020,
                11 => CicpColorPrimaries::Smpte431,
                12 => CicpColorPrimaries::Smpte432,
                _ => CicpColorPrimaries::Bt709,
            },
            transfer_characteristics: curve,
            matrix_coefficients: MatrixCoefficients::Identity,
            full_range: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drawn picture of four colours, kept as an iPhone keeps an upright photo: lying on its side,
    /// in Display P3, and with the turn written in two places.
    const TURNED: &[u8] = include_bytes!("../assets/test/turned-p3.heic");

    fn file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let to = std::env::temp_dir().join(format!("sharecrab-photo-{:x}-{name}", crate::naming::random_u64()));
        std::fs::write(&to, bytes).unwrap();
        to
    }

    #[test]
    fn photos_stand_upright_in_their_colours() {
        for name in ["a.heic", "a.jpg", "a.png"] {
            let photo = file(name, TURNED);
            let got = crate::imgtools::open(&photo);
            let _ = std::fs::remove_file(&photo);
            let got = match got {
                Err(e) if crate::sys::photos::needs_a_part(&e) => return println!("not tested: {e}"),
                got => got.unwrap(),
            };
            assert_eq!(got.dimensions(), (96, 64));
            for (at, want) in [((24, 16), [217, 42, 52]), ((72, 16), [0, 183, 30]), ((24, 48), [60, 60, 208]), ((72, 48), [190, 117, 45])] {
                let p = got.get_pixel(at.0, at.1);
                assert!((0..3).all(|c| p[c].abs_diff(want[c]) <= 3) && p[3] == 255, "{name} {at:?}: {p:?} for {want:?}");
            }
        }
    }

    /// Made a JPEG, a photo stands upright and says nothing about where and with what it was taken.
    #[test]
    fn personal_details_are_removed() {
        let photo = file("place.heic", TURNED);
        let made = crate::imgtools::strip(&photo);
        let says = crate::imgtools::metadata(&photo);
        let _ = std::fs::remove_file(&photo);
        let made = match made {
            Err(why) if crate::sys::photos::needs_a_part(&why) => return println!("not tested: the parts of Windows are missing"),
            made => made.unwrap(),
        };
        let clean = std::fs::read(&made).unwrap();
        let upright = crate::imgtools::open(&made).unwrap();
        let _ = std::fs::remove_file(&made);
        assert!(made.extension().unwrap() == "jpg" && !clean.windows(4).any(|w| w == b"Exif"));
        assert_eq!(upright.dimensions(), (96, 64));
        assert!(says.iter().any(|m| m.1 == "96 × 64"));
    }

    #[test]
    fn photos_are_known_by_their_start() {
        assert!(is_photo(TURNED) && is_photo(b"\0\0\0\x18ftypmif1\0\0\0\0mif1heic"));
        assert!(!is_photo(b"\0\0\0\x18ftypmif1\0\0\0\0mif1avif") && !is_photo(b"\0\0\0\x18ftypisom\0\0\0\0isomavc1"));
        assert!(!is_photo(b"") && !is_photo(b"\0\0\0\x18ftyp") && !is_photo(b"\0\0\0\x02ftypheic"));
    }

    #[test]
    fn bad_photos_only_give_an_error() {
        let bad = file("cut.heic", &TURNED[..TURNED.len() * 2 / 3]);
        assert!(crate::imgtools::open(&bad).is_err());
        std::fs::write(&bad, TURNED).unwrap();
        assert!(read(&bad, 96 * 64 * 4 - 1).is_err(), "too large");
        // It says it's 2^31 by 2^31.
        let mut huge = TURNED.to_vec();
        let at = huge.windows(4).position(|b| b == b"ispe").unwrap() + 8;
        huge[at..at + 8].copy_from_slice(&[0x80, 0, 0, 0, 0x80, 0, 0, 0]);
        std::fs::write(&bad, huge).unwrap();
        // (An error, or the size that its picture really has.)
        assert!(crate::imgtools::open(&bad).map_or(true, |p| p.dimensions() == (96, 64)));
        std::fs::write(&bad, "").unwrap();
        assert!(crate::imgtools::open(&bad).is_err());
        let _ = std::fs::remove_file(&bad);
        assert!(crate::imgtools::open(&bad).is_err(), "gone");
    }

    const HDR: &[u8] = include_bytes!("../assets/test/hdr-pq.heic");

    /// An HDR photo (PQ, BT.2020) comes as light values in the screen's red, green and blue, 1 being white.
    fn keeps_its_light((img, colours): (DynamicImage, Option<ColorProfile>)) {
        assert!(colours.is_none());
        assert!(matches!(img, DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_)), "light values");
        let img = img.into_rgba32f();
        assert_eq!(img.dimensions(), (256, 128));
        for (at, want) in [((64, 32), [1.0, 1.0, 1.0]), ((192, 32), [4.0, 4.0, 4.0]), ((64, 96), [2.0, 0.2, 0.2]), ((192, 96), [0.18, 0.18, 0.18])] {
            let p = img.get_pixel(at.0, at.1);
            assert!((0..3).all(|c| (p[c] / want[c] - 1.0f32).abs() < 0.06), "{at:?}: {p:?} for {want:?}");
        }
    }

    #[test]
    fn hdr_photos_keep_their_light() {
        let photo = file("light.heic", HDR);
        let got = read(&photo, 1 << 24);
        let _ = std::fs::remove_file(&photo);
        match got {
            Err(e) if crate::sys::photos::needs_a_part(&e) => println!("not tested: {e}"),
            got => keeps_its_light(got.unwrap()),
        }
    }

    /// Sharecrab's own reader, also where the system's comes first.
    #[test]
    #[cfg(feature = "heic")]
    fn its_own_reader_gives_the_same() {
        keeps_its_light(own::photo(HDR, 1 << 24).unwrap());
        let (img, colours) = own::photo(TURNED, 1 << 24).unwrap();
        let got = crate::imgtools::on_screen(img, colours.as_ref());
        assert_eq!(got.dimensions(), (96, 64));
        assert!((0..3).all(|c| got.get_pixel(24, 16)[c].abs_diff([217, 42, 52][c]) <= 3));
        // Too large for light values: the screen's colours, white still nearly white.
        let (img, colours) = own::photo(HDR, 256 * 128 * 32 - 1).unwrap();
        assert!(colours.is_none() && img.to_rgba8().get_pixel(192, 32)[0] > 240);
        // Named only inside the packed picture.
        let mut packed = HDR.to_vec();
        let at = packed.windows(4).position(|b| b == b"colr").unwrap();
        packed[at..at + 4].copy_from_slice(b"none");
        keeps_its_light(own::photo(&packed, 1 << 24).unwrap());
        // Primaries that say nothing aren't black.
        let mut unnamed = HDR.to_vec();
        let at = unnamed.windows(4).position(|b| b == b"nclx").unwrap();
        unnamed[at + 5] = 2;
        let img = own::photo(&unnamed, 1 << 24).unwrap().0;
        assert!((img.into_rgba32f().get_pixel(64, 32)[0] - 1.0).abs() < 0.1);
    }

    /// A photo of six tiles, as phones make them, with its last tiles cut off a little.
    #[test]
    #[cfg(feature = "heic")]
    fn photos_of_many_tiles() {
        use heifer_isobmff::writer::{HeifWriter, ImageSpec};
        let one = heifer::HeifFile::parse(HDR).unwrap();
        let (data, how) = (one.item_data(one.primary_id).unwrap(), one.hevc_config(one.primary_id).unwrap().unwrap());
        let mut packets = Vec::new();
        let mut rest = &data[..];
        while let Some((len, more)) = rest.split_first_chunk::<4>() {
            let (packet, more) = more.split_at(u32::from_be_bytes(*len) as usize);
            packets.push(packet.to_vec());
            rest = more;
        }
        let made = |tile: (u32, u32), rows: u16, columns: u16, w: u32, h: u32| {
            let mut to = HeifWriter::new();
            let tile = to.add_image(&ImageSpec::new(tile.0, tile.1, how.clone(), &packets));
            let all = to.add_grid(rows, columns, w, h, &vec![tile; rows as usize * columns as usize], None, None);
            to.set_primary(all);
            to.finish()
        };
        let img = own::photo(&made((256, 128), 2, 3, 758, 250), 1 << 24).unwrap().0.to_rgba8();
        assert_eq!(img.dimensions(), (758, 250));
        assert_eq!(img.get_pixel(64, 32), img.get_pixel(512 + 64, 128 + 32));
        assert_ne!(img.get_pixel(64, 32), img.get_pixel(64, 96));
        // In strips it's the same as in one piece, also when they don't end where the tiles do.
        let photo = made((256, 128), 2, 3, 758, 250);
        let read = |strip| own::light_values(&photo, (758, 250), strip, 9, 1 << 24).unwrap();
        assert!(read(250) == read(128) && read(250) == read(77));
        // Coded a little larger than it's shown, as most are.
        for photo in [made((256, 128), 1, 1, 250, 126), {
            let mut to = HeifWriter::new();
            let mut spec = ImageSpec::new(256, 128, how.clone(), &packets);
            spec.crop = Some((250, 126));
            let one = to.add_image(&spec);
            to.set_primary(one);
            to.finish()
        }] {
            assert_eq!(own::photo(&photo, 1 << 24).unwrap().0.into_rgba32f().dimensions(), (250, 126));
        }
        let more_than_needed = own::photo(&made((1, 1 << 20), 64, 2, 2, 1 << 20), 1 << 24).unwrap_err();
        assert!(more_than_needed.contains("tiles"), "{more_than_needed}");
    }

    /// Without a profile the named primaries count (Display P3 here), and not the named video curve.
    #[test]
    #[cfg(feature = "heic")]
    fn colours_named_without_a_profile() {
        let photo = file("named.heic", include_bytes!("../assets/test/named-p3.heic"));
        let (img, colours) = own::read(&photo, 1 << 24).unwrap();
        let _ = std::fs::remove_file(&photo);
        let got = crate::imgtools::on_screen(img, colours.as_ref());
        for (at, want) in [((32, 16), [217, 42, 52]), ((96, 16), [0, 183, 49]), ((32, 48), [60, 60, 208]), ((96, 48), [60, 60, 60])] {
            let p = got.get_pixel(at.0, at.1);
            assert!((0..3).all(|c| p[c].abs_diff(want[c]) <= 3), "{at:?}: {p:?} for {want:?}");
        }
    }

    /// Whatever is wrong in a file, it gives an error or a picture within the limit.
    #[test]
    #[cfg(feature = "heic")]
    fn damaged_photos_never_stop_sharecrab() {
        for whole in [TURNED, HDR] {
            for at in 0..whole.len() {
                for change in [0x01, 0x80, 0xff] {
                    let mut bad = whole.to_vec();
                    bad[at] ^= change;
                    if let Ok((img, _)) = own::photo(&bad, 1 << 20) {
                        assert!(img.width() as u64 * img.height() as u64 <= 1 << 18, "byte {at}");
                    }
                }
                let _ = own::photo(&whole[..at], 1 << 20);
            }
        }
    }
}
