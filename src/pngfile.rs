//! Writes a PNG on all cores. The rows are cut into blocks, and each block is packed by itself. It knows the
//! end of the block before it, so the file is about as small as one that is packed in one go, and the blocks
//! together are one ordinary PNG. The number of cores changes nothing in the file.

use flate2::{Compress, Compression, FlushCompress, Status};
use image::RgbaImage;

mod quick;

/// So many bytes of rows make a block.
const BLOCK: usize = 512 << 10;

/// How far back the packing looks for the same bytes.
const LOOKS_BACK: usize = 32 << 10;

/// The number that says how a row is stored: each value as its distance to a guess from its neighbours.
const PAETH: u8 = 4;

/// How much time goes into a small file.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum How {
    /// The least there is: for the clipboard, and for a file that is made smaller afterwards.
    Quick,
    Small,
}

/// Add the picture as a PNG file to `to`, with all its pixels. Without see-through parts, as in every
/// screenshot, it's stored as RGB: a quarter less to pack.
/// (To try all ways to store each row took half as long again, for files 0.3 % smaller.)
pub fn write(img: &RgbaImage, how: How, to: &mut Vec<u8>) -> Result<(), String> {
    let (wide, high) = (img.width() as usize, img.height() as usize);
    if wide == 0 || high == 0 {
        return Err("there is no picture".into());
    }
    let kind = if opaque(img) { 3 } else { 4 };
    let row = wide * kind + 1;
    let (each, before) = ((BLOCK / row).max(1), if how == How::Small { LOOKS_BACK.div_ceil(row) } else { 0 });
    let count = high.div_ceil(each);
    let blocks = crate::cores::jobs(crate::cores::usable(crate::cores::MOST), count, || Packer::new(img, kind, how), |packer, n| {
        let first = n * each;
        packer.block(first.saturating_sub(before), first, (first + each).min(high), n + 1 == count)
    });
    let blocks = blocks.into_iter().collect::<Result<Vec<_>, _>>()?;

    to.reserve(blocks.iter().map(|b| b.packed.len()).sum::<usize>() + 128);
    to.extend(b"\x89PNG\r\n\x1a\n");
    let mut head = [img.width(), img.height()].map(u32::to_be_bytes).concat();
    // (8 bits for each value; the last three are the only ones there are, and "not interlaced".)
    head.extend([8, if kind == 3 { 2 } else { 6 }, 0, 0, 0]);
    chunk(to, b"IHDR", &[&head]);
    let mut sum = simd_adler32::Adler32::new().finish();
    for block in &blocks {
        sum = joined(sum, block.sum, block.long);
        to.extend_from_slice(&block.packed);
    }
    // (The check sum of all rows is known only now.)
    chunk(to, b"IDAT", &[&sum.to_be_bytes()]);
    chunk(to, b"IEND", &[]);
    Ok(())
}

/// Nothing in the picture is see-through.
pub fn opaque(img: &RgbaImage) -> bool {
    let all = |part: &[u8]| part.chunks(1 << 14).all(|some| some.chunks_exact(4).fold(255, |all, p| all & p[3]) == 255);
    // (Some megabytes are looked at sooner than a thread starts.)
    let px = img.as_raw();
    let parts = crate::cores::usable((px.len() >> 22).min(crate::cores::MOST));
    crate::cores::each(parts, &px.chunks((px.len().div_ceil(parts)).next_multiple_of(4).max(4)).collect::<Vec<_>>(), |part| all(part)).iter().all(|part| *part)
}

/// The mark that a PNG begins with, and its first part, the header.
pub const FIRST_PART: usize = 8 + 25;

/// The parts of a PNG that was made here: name and content.
pub fn chunks(file: &[u8]) -> impl Iterator<Item = (&[u8; 4], &[u8])> {
    let mut rest = file.get(8..).unwrap_or_default();
    std::iter::from_fn(move || {
        let (long, after) = rest.split_first_chunk::<4>()?;
        let (name, after) = after.split_first_chunk::<4>()?;
        let (content, after) = after.split_at_checked(u32::from_be_bytes(*long) as usize)?;
        rest = after.get(4..)?;
        Some((name, content))
    })
}

/// Adds such a part, with its check sum.
pub fn chunk(to: &mut Vec<u8>, name: &[u8; 4], parts: &[&[u8]]) {
    // (A block is far smaller than what the number can hold.)
    to.extend((parts.iter().map(|p| p.len()).sum::<usize>() as u32).to_be_bytes());
    let mut crc = flate2::Crc::new();
    for part in [&name[..]].iter().chain(parts) {
        crc.update(part);
        to.extend_from_slice(part);
    }
    to.extend(crc.sum().to_be_bytes());
}

struct Block {
    /// The whole part of the file that it is in.
    packed: Vec<u8>,
    /// The check sum of its rows, and how many bytes they are.
    sum: u32,
    long: usize,
}

/// What a thread uses again for each block.
struct Packer<'a> {
    img: &'a RgbaImage,
    kind: usize,
    /// None: the quick way.
    deflate: Option<Compress>,
    quick: quick::Quick,
    /// What was packed last.
    packed: Vec<u8>,
    /// Rows as they are stored, the row that is made, and the one above it.
    rows: Vec<u8>,
    now: Vec<u8>,
    above: Vec<u8>,
}

impl Packer<'_> {
    fn new(img: &RgbaImage, kind: usize, how: How) -> Packer<'_> {
        let deflate = (how == How::Small).then(|| Compress::new(Compression::new(6), false));
        Packer { img, kind, deflate, quick: Default::default(), packed: Vec::new(), rows: Vec::new(), now: Vec::new(), above: Vec::new() }
    }

    /// The rows from `first` to `end`, packed. Those from `before` on are only looked back at.
    fn block(&mut self, before: usize, first: usize, end: usize, last: bool) -> Result<Block, String> {
        if let Some(deflate) = &mut self.deflate {
            deflate.reset();
        }
        if before < first {
            self.store(before, first);
            let known = &self.rows[self.rows.len().saturating_sub(LOOKS_BACK)..];
            self.deflate.as_mut().map_or(Ok(0), |deflate| deflate.set_dictionary(known)).map_err(|e| e.to_string())?;
        }
        self.store(first, end);
        let packed = match &mut self.deflate {
            Some(deflate) => {
                pack(deflate, &self.rows, last, &mut self.packed)?;
                &self.packed
            }
            None => self.quick.pack(&self.rows, last),
        };
        let mut part = Vec::with_capacity(packed.len() + 14);
        chunk(&mut part, b"IDAT", &[if first == 0 { &[0x78, 0x9C] } else { &[] }, packed]);
        Ok(Block { packed: part, sum: simd_adler32::adler32(&self.rows.as_slice()), long: self.rows.len() })
    }

    /// Put these rows into `rows` as a PNG stores them.
    fn store(&mut self, first: usize, end: usize) {
        let kind = self.kind;
        let long = self.img.width() as usize * kind;
        self.rows.clear();
        self.above.clear();
        match first.checked_sub(1) {
            Some(above) => plain(self.img, above, kind, &mut self.above),
            None => self.above.resize(long, 0),
        }
        for y in first..end {
            plain(self.img, y, kind, &mut self.now);
            self.rows.push(PAETH);
            let at = self.rows.len();
            self.rows.resize(at + long, 0);
            let (to, now, above) = (&mut self.rows[at..], &self.now[..long], &self.above[..long]);
            // (The first pixel has none on its left: the guess is the one above.)
            for i in 0..kind {
                to[i] = now[i].wrapping_sub(above[i]);
            }
            let beside = now.iter().zip(above).zip(&above[kind..]);
            for ((to, v), ((left, corner), up)) in to[kind..].iter_mut().zip(&now[kind..]).zip(beside) {
                *to = v.wrapping_sub(guess(*left, *up, *corner));
            }
            std::mem::swap(&mut self.now, &mut self.above);
        }
    }
}

/// Packs some rows into `packed`.
fn pack(deflate: &mut Compress, rows: &[u8], last: bool, packed: &mut Vec<u8>) -> Result<(), String> {
    packed.clear();
    packed.reserve(rows.len() / 8 + 1024);
    // (Each block but the last ends at a whole byte, so the next one can go right behind it.)
    let how = if last { FlushCompress::Finish } else { FlushCompress::Sync };
    loop {
        let left = rows.get(deflate.total_in() as usize..).unwrap_or_default();
        let state = deflate.compress_vec(left, packed, how).map_err(|e| e.to_string())?;
        let all = deflate.total_in() as usize == rows.len();
        if if last { state == Status::StreamEnd } else { all && packed.len() < packed.capacity() } {
            return Ok(());
        }
        packed.reserve(rows.len() / 4 + 1024);
    }
}

/// A row's values, without the see-through ones when `kind` is 3.
fn plain(img: &RgbaImage, y: usize, kind: usize, to: &mut Vec<u8>) {
    let long = img.width() as usize * 4;
    let row = &img.as_raw()[y * long..][..long];
    to.resize(long / 4 * kind, 0);
    if kind == 4 {
        to.copy_from_slice(row);
        return;
    }
    for (to, p) in to.chunks_exact_mut(3).zip(row.chunks_exact(4)) {
        to.copy_from_slice(&p[..3]);
    }
}

/// The neighbour that is nearest to left + above - corner, in this order when two are as near (Paeth).
/// (Without a jump, so that many values are done at once.)
#[inline(always)]
fn guess(left: u8, up: u8, corner: u8) -> u8 {
    let (l, u, c) = (left as i16, up as i16, corner as i16);
    let (to_left, to_up, to_corner) = ((u - c).abs(), (l - c).abs(), (l + u - 2 * c).abs());
    let other = if to_up <= to_corner { up } else { corner };
    if to_left <= to_up && to_left <= to_corner { left } else { other }
}

/// The check sum (Adler-32) of some bytes and `long` more, from the sums of both.
fn joined(first: u32, then: u32, long: usize) -> u32 {
    const M: u64 = 65521;
    let [(a1, b1), (a2, b2)] = [first, then].map(|sum| ((sum & 0xFFFF) as u64, (sum >> 16) as u64));
    let a = (a1 + a2 + M - 1) % M;
    let b = (b1 + b2 + (long as u64 % M) * ((a1 + M - 1) % M)) % M;
    (b << 16 | a) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(img: &RgbaImage, how: How) -> Vec<u8> {
        let mut to = Vec::new();
        write(img, how, &mut to).unwrap();
        to
    }

    /// Another reader checks both sums and gets the same pixels, and it says which kind the file is.
    fn read(png: &[u8]) -> (RgbaImage, png::ColorType) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
        let mut px = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut px).unwrap();
        reader.finish().unwrap();
        if info.color_type == png::ColorType::Rgb {
            px = px.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
        }
        (RgbaImage::from_raw(info.width, info.height, px).unwrap(), info.color_type)
    }

    /// Plain, soft, noisy and mixed pictures, each a little different.
    fn picture(kind: u32, w: u32, h: u32) -> RgbaImage {
        let mut seed = 0x1234_5678u32 ^ (w * 31 + h);
        RgbaImage::from_fn(w, h, |x, y| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = seed.to_le_bytes();
            image::Rgba(match kind {
                0 => [240, 240, 240, 255],
                1 => [(x / 3) as u8, (y / 2) as u8, (x + y) as u8, 255],
                2 => [noise[0], noise[1], noise[2], 255],
                3 if y % 97 < 40 => [noise[0], noise[0], noise[0], 255],
                3 => [if x % 9 < 4 { 20 } else { 250 }, 250, 250, 255],
                _ => [noise[0], x as u8, 7, if x == w - 1 && y == h - 1 { 254 } else { 255 }],
            })
        })
    }

    #[test]
    fn every_pixel_comes_back() {
        // (One row or column, a block of one row, blocks that end in the middle, and exactly full ones.)
        let sizes = [(1, 1), (2, 1), (1, 700), (3, 3), (17, 9), (640, 480), (10923, 33), (200_000, 3), (4095, 128), (4096, 43), (1921, 1081)];
        for (w, h) in sizes {
            for kind in 0..5 {
                let img = picture(kind, w, h);
                for how in [How::Quick, How::Small] {
                    let png = file(&img, how);
                    let (back, colours) = read(&png);
                    assert!(back == img, "{w}×{h}, kind {kind}, {how:?}");
                    assert_eq!(colours, if kind == 4 { png::ColorType::Rgba } else { png::ColorType::Rgb });
                    assert!(image::load_from_memory(&png).unwrap().to_rgba8() == img);
                }
            }
        }
    }

    /// The blocks cost next to nothing against a file that is packed in one go.
    #[test]
    fn files_stay_as_small() {
        use image::codecs::png::{CompressionType, FilterType, PngEncoder};
        for img in [crate::testimage::make(), picture(1, 1920, 1200), picture(3, 1920, 1200), picture(0, 3840, 2160)] {
            let mut one_go = Vec::new();
            let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
            rgb.write_with_encoder(PngEncoder::new_with_quality(&mut one_go, CompressionType::Default, FilterType::Paeth)).unwrap();
            let ours = file(&img, How::Small).len();
            assert!(ours <= one_go.len() + one_go.len() / 100 + 2000, "{ours} bytes, and {} in one go", one_go.len());
        }
    }

    #[test]
    fn no_picture_is_an_error() {
        assert!(write(&RgbaImage::new(0, 5), How::Small, &mut Vec::new()).is_err());
        assert!(write(&RgbaImage::new(5, 0), How::Quick, &mut Vec::new()).is_err());
    }

    #[test]
    fn check_sums_are_joined() {
        let all: Vec<u8> = (0..200_000u32).map(|i| (i.wrapping_mul(i) >> 7) as u8).collect();
        for at in [0, 1, 65_521, 199_999, 200_000] {
            let sum = |part: &[u8]| simd_adler32::adler32(&part);
            assert_eq!(joined(sum(&all[..at]), sum(&all[at..]), all.len() - at), sum(&all));
        }
    }
}
