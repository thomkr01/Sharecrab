//! Cameras, for recordings.

use crate::capture::Rect;
use crate::gpu::Yuv;
use crate::webcam::{best_mode, CamPlan};
use sharecrab_linux::camera::{self, Pixels, Shot};
use sharecrab_linux::windows;
use std::sync::atomic::AtomicBool;
use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

/// The cameras by name (none is switched on for this).
pub fn cameras() -> Vec<String> {
    camera::names()
}

/// Read the camera until `stop`: `ready` once it runs, then every picture (top-down B,G,R,X).
pub fn read(plan: &CamPlan, area: Rect, stop: &AtomicBool, ready: impl FnOnce(), mut each: impl FnMut(&[u8], u32, u32)) -> Result<(), String> {
    let (mut ready, mut px) = (Some(ready), Vec::new());
    let best = |modes: &[camera::Mode]| best_mode(plan, area, modes.iter().map(|m| (m.width, m.height, m.rate))).unwrap_or(0);
    let mut each = |shot: &Shot| {
        // A picture that arrived damaged is left out.
        let Some((w, h)) = pixels(shot, &mut px) else { return false };
        // It runs when its first picture is here: some start and then send nothing.
        if let Some(ready) = ready.take() {
            ready();
        }
        each(&px, w, h);
        true
    };
    camera::read(&plan.device, &best, stop, &mut each).map_err(|e| format!("{e:#}"))
}

/// A camera's picture as top-down B,G,R,X rows, and its size.
fn pixels(shot: &Shot, px: &mut Vec<u8>) -> Option<(u32, u32)> {
    let (w, h) = (shot.width as usize, shot.height as usize);
    if shot.pixels == Pixels::Jpeg {
        let mut file = zune_jpeg::JpegDecoder::new(ZCursor::new(shot.bytes));
        file.decode_headers().ok()?;
        // The library can't put blue first in a grey picture, where it makes no difference.
        let grey = file.input_colorspace() == Some(ColorSpace::Luma);
        let order = if grey { ColorSpace::RGBA } else { ColorSpace::BGRA };
        file.set_options(DecoderOptions::default().jpeg_set_out_colorspace(order));
        let (w, h) = file.dimensions()?;
        px.resize(file.output_buffer_size()?, 0);
        file.decode_into(px).ok()?;
        return Some((w as u32, h as u32));
    }
    px.resize(w * h * 4, 0);
    let colours = Yuv::new(shot.colours.matrix, shot.colours.full, shot.height);
    let (s, all) = (shot.stride, shot.bytes);
    let half = w.div_ceil(2);
    let (mut y, mut u, mut v) = (vec![0; half * 2], vec![0; half], vec![0; half]);
    let mut wide = vec![0; half * 8];
    for (n, out) in px.chunks_exact_mut(w * 4).enumerate() {
        match shot.pixels {
            Pixels::Yuyv | Pixels::Uyvy => {
                let first = usize::from(shot.pixels == Pixels::Uyvy);
                for (i, p) in all[n * s..][..w / 2 * 4].chunks_exact(4).enumerate() {
                    (y[i * 2], y[i * 2 + 1]) = (p[first], p[first + 2]);
                    (u[i], v[i]) = (p[1 - first], p[3 - first]);
                }
            }
            Pixels::Nv12 => {
                y[..w].copy_from_slice(&all[n * s..][..w]);
                for (i, p) in all[(h + n / 2) * s..][..w / 2 * 2].chunks_exact(2).enumerate() {
                    (u[i], v[i]) = (p[0], p[1]);
                }
            }
            Pixels::I420 => {
                y[..w].copy_from_slice(&all[n * s..][..w]);
                let (s, first) = (s / 2, h * s + n / 2 * (s / 2));
                u[..w / 2].copy_from_slice(&all[first..][..w / 2]);
                v[..w / 2].copy_from_slice(&all[first + h.div_ceil(2) * s..][..w / 2]);
            }
            _ => {
                shot.blue_first(n, out);
                continue;
            }
        }
        colours.row(&y, &u, &v, &mut wide);
        out.copy_from_slice(&wide[..w * 4]);
    }
    Some((shot.width, shot.height))
}

/// Where the pointer is on the screen and whether a mouse button is held. Only X11 tells.
pub fn pointer() -> Option<((i32, i32), bool)> {
    windows::pointer().ok().map(|at| (at, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharecrab_linux::camera::Colours;

    const COLOURS: Colours = Colours { matrix: Colours::BT_601, full: false };

    /// The same picture in every format a camera can have: red on the left, blue on the right.
    #[test]
    fn every_format_shows_the_same() {
        const W: usize = 16;
        const H: usize = 4;
        // Brightness and colours of pure red and pure blue in BT.601.
        let ycc = |x: usize| if x < W / 2 { [82u8, 90, 240] } else { [41, 240, 110] };
        let rgb = |x: usize| if x < W / 2 { [255u8, 0, 0] } else { [0, 0, 255] };
        // Rows are longer than the picture, as some cameras have them.
        let rows = |n: usize, long: usize, row: &dyn Fn() -> Vec<u8>| -> Vec<u8> {
            let mut row = row();
            row.resize(long, 99);
            row.repeat(n)
        };
        let pairs = || (0..W).step_by(2);
        let y = rows(H, 20, &|| (0..W).map(|x| ycc(x)[0]).collect());
        let one = |c: usize| rows(H / 2, 10, &|| pairs().map(|x| ycc(x)[c]).collect());
        let all = [
            (Pixels::Yuyv, 40, rows(H, 40, &|| pairs().flat_map(|x| [ycc(x)[0], ycc(x)[1], ycc(x + 1)[0], ycc(x)[2]]).collect())),
            (Pixels::Uyvy, 40, rows(H, 40, &|| pairs().flat_map(|x| [ycc(x)[1], ycc(x)[0], ycc(x)[2], ycc(x + 1)[0]]).collect())),
            (Pixels::Nv12, 20, [y.clone(), rows(H / 2, 20, &|| pairs().flat_map(|x| [ycc(x)[1], ycc(x)[2]]).collect())].concat()),
            (Pixels::I420, 20, [y, one(1), one(2)].concat()),
            (Pixels::Bgrx, 70, rows(H, 70, &|| (0..W).flat_map(|x| [rgb(x)[2], rgb(x)[1], rgb(x)[0], 0]).collect())),
            (Pixels::Rgbx, 70, rows(H, 70, &|| (0..W).flat_map(|x| [rgb(x)[0], rgb(x)[1], rgb(x)[2], 0]).collect())),
            (Pixels::Bgr, 50, rows(H, 50, &|| (0..W).flat_map(|x| [rgb(x)[2], rgb(x)[1], rgb(x)[0]]).collect())),
            (Pixels::Rgb, 50, rows(H, 50, &|| (0..W).flat_map(rgb).collect())),
        ];
        let mut px = vec![7; 9];
        for (kind, stride, bytes) in all {
            let shot = Shot { bytes: &bytes, stride, width: W as u32, height: H as u32, pixels: kind, colours: COLOURS };
            assert_eq!(pixels(&shot, &mut px), Some((W as u32, H as u32)));
            assert_eq!(px.len(), W * H * 4, "{kind:?}");
            for (n, p) in px.chunks_exact(4).enumerate() {
                let [r, g, b] = rgb(n % W);
                assert!(p.iter().zip([b, g, r]).all(|(a, b)| a.abs_diff(b) <= 3), "{kind:?}, pixel {n}: {p:?}");
            }
        }
    }

    /// Cameras leave the tables out of their JPEG files that are the same in most of them.
    #[test]
    fn jpeg_without_its_tables() {
        let mut file = Vec::new();
        let red = image::RgbImage::from_pixel(32, 16, image::Rgb([200, 30, 30]));
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 95).encode_image(&red).unwrap();
        // Each part has its kind after 0xFF and then its length; the kind of these tables is 0xC4.
        let (mut short, mut at) = (file[..2].to_vec(), 2);
        while file[at + 1] != 0xDA {
            let end = at + 2 + u16::from_be_bytes([file[at + 2], file[at + 3]]) as usize;
            if file[at + 1] != 0xC4 {
                short.extend_from_slice(&file[at..end]);
            }
            at = end;
        }
        short.extend_from_slice(&file[at..]);
        assert!(short.len() + 400 < file.len(), "the tables were there");
        let mut px = Vec::new();
        let shot = |bytes| Shot { bytes, stride: 0, width: 32, height: 16, pixels: Pixels::Jpeg, colours: COLOURS };
        assert_eq!(pixels(&shot(&short), &mut px), Some((32, 16)));
        assert!(px.chunks_exact(4).all(|p| p[0].abs_diff(30) < 6 && p[1].abs_diff(30) < 6 && p[2].abs_diff(200) < 6), "{:?}", &px[..4]);
        // A grey one has a single colour.
        let (mut file, grey) = (Vec::new(), image::GrayImage::from_pixel(32, 16, image::Luma([120])));
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut file, 95).encode_image(&grey).unwrap();
        assert_eq!(pixels(&shot(&file), &mut px), Some((32, 16)));
        assert!(px.chunks_exact(4).all(|p| p[..3].iter().all(|v| v.abs_diff(120) < 3)));
        // Not a picture at all.
        assert_eq!(pixels(&shot(&[1, 2, 3]), &mut px), None);
    }
}
