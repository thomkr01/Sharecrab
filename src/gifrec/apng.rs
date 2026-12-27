//! A recording as an animated PNG, packed on all cores.

use super::{before_picture, GifRecorder};
use crate::cores;
use crate::pngfile::{chunk, chunks, FIRST_PART};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

impl GifRecorder {
    /// Write an animated PNG (APNG): every colour exact, only the changed part of each picture
    /// stored. Instead of `finish`.
    pub fn finish_apng(&mut self, out: &Path, end: i64) -> Result<u64, String> {
        if self.store.is_some() {
            self.seal()?;
        }
        let r = self.write_apng(out, end);
        if r.is_err() {
            let _ = std::fs::remove_file(out);
        }
        r
    }

    fn write_apng(&self, out: &Path, end: i64) -> Result<u64, String> {
        if self.frames.is_empty() {
            return Err("no pictures".into());
        }
        let e = |e: std::io::Error| e.to_string();
        let mut file = BufWriter::with_capacity(1 << 20, std::fs::File::create(out).map_err(e)?);
        let mut src = std::fs::File::open(&self.kept.path).map_err(e)?;
        // (The threads need nothing else of the recorder.)
        let (frames, look, w, h) = (&self.frames, &self.look, self.w, self.h);
        let mut picture = vec![0u8; w * h * 3];
        // The changed part of a picture, as RGB.
        let mut unpacked = |i: usize| {
            look.goes_on()?;
            let m = &frames[i];
            let mut packed = vec![0u8; m.len as usize];
            src.seek(SeekFrom::Start(m.offset)).and_then(|_| src.read_exact(&mut packed)).map_err(e)?;
            let (rw, rh) = (m.rect.w as usize, m.rect.h as usize);
            let delta = lz4_flex::block::decompress(&packed, rw * rh * 3).map_err(|e| e.to_string())?;
            let (x0, y0) = (m.rect.x as usize, m.rect.y as usize);
            let mut px = Vec::with_capacity(rw * rh * 3);
            for y in 0..rh {
                for x in 0..rw {
                    let p = &mut picture[((y0 + y) * w + x0 + x) * 3..][..3];
                    let d = &delta[(y * rw + x) * 3..][..3];
                    for c in 0..3 {
                        p[c] ^= d[c];
                    }
                    px.extend_from_slice(&[p[2], p[1], p[0]]);
                }
            }
            Ok((i, px))
        };
        let ms = |t: i64| (t + 5_000) / 10_000;
        // Each is packed as a PNG of its own, and only its packed rows go into the animation.
        let packed = |(i, px): (usize, Vec<u8>)| {
            look.goes_on()?;
            let m = &frames[i];
            let mut one = Vec::new();
            let mut enc = png::Encoder::new(&mut one, m.rect.w as u32, m.rect.h as u32);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(png::Compression::Balanced);
            enc.write_header().and_then(|mut to| to.write_image_data(&px)).map_err(|e| e.to_string())?;
            let until = frames.get(i + 1).map(|n| n.time).unwrap_or(end.max(m.time + 200_000));
            // (A picture that stands for more than a minute has its time in tenths of a second.)
            let long = (ms(until) - ms(m.time)).max(1);
            let (delay, part) = if long > 65_535 { ((ms(until) + 50) / 100 - (ms(m.time) + 50) / 100, 10u16) } else { (long, 1000) };
            let place = [m.rect.w, m.rect.h, m.rect.x, m.rect.y].map(|v| (v as u32).to_be_bytes()).concat();
            // (The last two: nothing is cleared, and it replaces what is there.)
            Ok((i, one, [&place[..], &(delay.min(65_535) as u16).to_be_bytes(), &part.to_be_bytes(), &[0, 0]].concat()))
        };
        let mut number = 0u32;
        let mut next = || {
            number += 1;
            (number - 1).to_be_bytes()
        };
        let at_once = cores::pictures(cores::MOST, (w * h) as u64);
        cores::in_order(at_once, (0..frames.len()).map(|i| unpacked(i)), |one: Result<_, String>| one.and_then(packed), |made: Result<_, String>| {
            let (i, one, control) = made?;
            before_picture(look, frames.len(), i)?;
            let mut to = Vec::with_capacity(one.len() + 128);
            if i == 0 {
                // It begins as the first picture does, which has the size of all.
                to.extend_from_slice(&one[..FIRST_PART]);
                chunk(&mut to, b"acTL", &[&(frames.len() as u32).to_be_bytes(), &[0; 4]]);
            }
            chunk(&mut to, b"fcTL", &[&next(), &control]);
            for (name, data) in chunks(&one).filter(|(name, _)| *name == b"IDAT") {
                if i == 0 { chunk(&mut to, name, &[data]) } else { chunk(&mut to, b"fdAT", &[&next(), data]) }
            }
            if i + 1 == frames.len() {
                chunk(&mut to, b"IEND", &[]);
            }
            file.write_all(&to).map_err(e)
        })?;
        file.flush().map_err(e)?;
        Ok(frames.len() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gifrec::tests::noise;

    /// The pictures of an animated PNG are packed side by side: the file is the one that the PNG library writes when it
    /// packs them one after another.
    #[test]
    fn an_animated_png_is_the_same_as_from_one_core() {
        let place = |of: &str| std::env::temp_dir().join(format!("sharecrab-{of}-{}.png", crate::naming::random_u64()));
        for (w, h, count) in [(1u32, 1u32, 1u32), (1, 9, 3), (67, 33, 2), (150, 101, 25)] {
            let mut g = GifRecorder::for_exact(w, h).unwrap();
            let mut last = vec![0; (w * h * 4) as usize];
            for t in 0..count {
                let (x, y) = (t % w, t % h);
                let px: Vec<u8> = (0..w * h * 4).map(|i| {
                    let (at_x, at_y) = (i / 4 % w, i / 4 / w);
                    if t % 7 == 0 || (x..x + 20).contains(&at_x) && (y..y + 9).contains(&at_y) { noise(i, t, 1) } else { last[i as usize] }
                }).collect();
                g.push(&px, i64::from(t) * 1_230_000).unwrap();
                last = px;
            }
            let (out, end) = (place("side"), 40_000_000);
            assert_eq!(g.finish_apng(&out, end).unwrap(), g.frames.len() as u64);
            let made = std::fs::read(&out).unwrap();
            let _ = std::fs::remove_file(&out);

            let frames = image::codecs::png::PngDecoder::new(std::io::Cursor::new(&made)).unwrap().apng().unwrap();
            let shown: Vec<_> = image::AnimationDecoder::into_frames(frames).map(|f| f.unwrap().into_buffer()).collect();
            let mut right = Vec::new();
            let mut enc = png::Encoder::new(&mut right, w, h);
            enc.set_color(png::ColorType::Rgb);
            enc.set_compression(png::Compression::Balanced);
            enc.set_animated(g.frames.len() as u32, 0).unwrap();
            let mut to = enc.write_header().unwrap();
            for (i, (m, shown)) in g.frames.iter().zip(&shown).enumerate() {
                let [x, y, wide, high] = [m.rect.x, m.rect.y, m.rect.w, m.rect.h].map(|v| v as u32);
                let until = g.frames.get(i + 1).map_or(end, |n| n.time);
                to.reset_frame_position().unwrap();
                to.set_frame_dimension(wide, high).unwrap();
                to.set_frame_position(x, y).unwrap();
                to.set_frame_delay(((until - m.time) / 10_000) as u16, 1000).unwrap();
                to.set_blend_op(png::BlendOp::Source).unwrap();
                to.set_dispose_op(png::DisposeOp::None).unwrap();
                let part = image::imageops::crop_imm(shown, x, y, wide, high).to_image();
                to.write_image_data(&image::DynamicImage::from(part).into_rgb8()).unwrap();
            }
            to.finish().unwrap();
            assert!(made == right, "{w} x {h}");
            assert!(shown.last().unwrap().pixels().zip(last.chunks_exact(4)).all(|(a, b)| a.0[..3] == [b[2], b[1], b[0]]));
        }
    }
}
