//! Background remover: an image-segmentation model (ONNX, chosen by the person) says for each pixel
//! how much it belongs to what the picture shows. That becomes the picture's transparency. Each system
//! runs the model in its own way (`sys::bgremove::answer`).

use image::RgbaImage;
use std::path::Path;

/// Where to get a small, free model (U²-Netp, Apache-2.0, 4.6 MB, from the rembg project).
pub const SMALL_MODEL: &str = "https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2netp.onnx";

pub fn model_dir() -> std::path::PathBuf {
    crate::folders::data_dir().join("Models")
}

/// Fetch the small model into Sharecrab's Models folder.
pub fn download_small() -> Result<std::path::PathBuf, String> {
    let mut r = crate::cloud::get(crate::cloud::agent(), SMALL_MODEL, &[]).map_err(|e| e.to_string())?;
    let data = crate::savefile::read_at_most(r.body_mut().as_reader(), 64 << 20).map_err(|e| e.to_string())?;
    if data.len() < 1_000_000 {
        return Err("the download was too small to be the model".into());
    }
    std::fs::create_dir_all(model_dir()).map_err(|e| e.to_string())?;
    let to = model_dir().join("u2netp.onnx");
    crate::savefile::write_whole(&to, &data).map_err(|e| e.to_string())?;
    Ok(to)
}

/// What a model says about a picture, in rows: the higher the number, the more of it is kept.
pub struct Answer {
    pub mask: Vec<f32>,
    pub shape: Vec<i64>,
}

/// The size of the picture that a model takes, from its shape [1, 3, height, width]. Models that leave
/// the size open get 320 × 320.
pub fn size_of(shape: &[i64]) -> Result<(u32, u32), String> {
    let side = |v: i64| if v > 0 { v as u32 } else { 320 };
    match shape[..] {
        [_, 3, h, w] => Ok((side(w), side(h))),
        _ => Err(format!("the model takes {shape:?}, not a picture of [1, 3, height, width]")),
    }
}

/// Whether the graphics card could run the model the last time it was asked to.
static CARD: crate::locks::Mutex<Option<bool>> = crate::locks::Mutex::new(None);

pub fn card() -> Option<bool> {
    CARD.lock().map_or(None, |card| *card)
}

/// The picture with its background made see-through; `gpu` false runs on the processor only. Where the
/// graphics card can't do it, the processor does, and the next time the card is asked again.
pub fn remove(img: &RgbaImage, model: &Path, gpu: bool) -> Result<RgbaImage, String> {
    let size = std::cell::Cell::new((0, 0));
    let run = |gpu| {
        crate::sys::bgremove::answer(model, gpu, |w, h| {
            size.set((w, h));
            numbers(img, w, h)
        })
    };
    let answer = if gpu && crate::sys::can_have(crate::sys::Depends::BackgroundOnCard) {
        let (answer, by_card) = card_first(run)?;
        if let Ok(mut card) = CARD.lock() {
            *card = Some(by_card);
        }
        answer
    } else {
        run(false)?
    };
    Ok(cut_out(img, answer, size.get()))
}

/// `run`: the model, on the graphics card or not. Comes back with whether the card did it. (A model that runs
/// on neither says nothing about the card.)
fn card_first(run: impl Fn(bool) -> Result<Answer, String>) -> Result<(Answer, bool), String> {
    let sound = |answer: Answer| if answer.mask.iter().all(|v| v.is_finite()) { Ok(answer) } else { Err("the graphics card's answer has no numbers".to_string()) };
    match run(true).and_then(sound) {
        Ok(answer) => Ok((answer, true)),
        Err(why) => {
            let answer = run(false)?;
            crate::applog::line(&format!("The graphics card couldn't remove a background, so the processor did: {why}"));
            Ok((answer, false))
        }
    }
}

/// The picture as a model of this size takes it: all red, then all green, then all blue.
fn numbers(img: &RgbaImage, w: u32, h: u32) -> Vec<f32> {
    // Bigger models (like RMBG 1024) expect -0.5..0.5; the U²-Net family the ImageNet colours.
    let (mean, std) = if w >= 1024 { ([0.5f32; 3], [1.0f32; 3]) } else { ([0.485, 0.456, 0.406], [0.229, 0.224, 0.225]) };
    let small = crate::shrink::resize(img, w, h, image::imageops::FilterType::Triangle);
    let plane = (w * h) as usize;
    let mut data = vec![0f32; plane * 3];
    for (i, p) in small.pixels().enumerate() {
        for c in 0..3 {
            data[c * plane + i] = (p[c] as f32 / 255.0 - mean[c]) / std[c];
        }
    }
    data
}

/// `asked`: the size of the picture that the model got.
fn cut_out(img: &RgbaImage, Answer { mut mask, shape }: Answer, asked: (u32, u32)) -> RgbaImage {
    let (mw, mh) = match shape[..] {
        [.., h, w] if h > 0 && w > 0 && (h * w) as usize <= mask.len() => (w as u32, h as u32),
        _ => asked,
    };
    mask.truncate((mh * mw) as usize);
    // Stretch the answer to 0..1 (some models aren't exactly in that range).
    let (lo, hi) = mask.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    let span = (hi - lo).max(1e-6);
    let kept = RgbaImage::from_fn(mw, mh, |x, y| image::Rgba([(((mask[(y * mw + x) as usize] - lo) / span) * 255.0).round().clamp(0.0, 255.0) as u8, 0, 0, 255]));
    let mut out = crate::shrink::resize(&kept, img.width(), img.height(), image::imageops::FilterType::Triangle);
    crate::cores::rows(&mut out, 4, |first, to| {
        let from = &img.as_raw()[first * 4..][..to.len()];
        for (to, [r, g, b, a]) in to.as_chunks_mut().0.iter_mut().zip(from.as_chunks().0) {
            *to = [*r, *g, *b, ((*a as u32 * to[0] as u32 + 127) / 255) as u8];
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card that fails, or that answers nonsense, is no fault: the processor does it, and the card is asked again.
    #[test]
    fn the_processor_does_what_the_card_cannot() {
        let answer = |v: f32| Ok(Answer { mask: vec![v], shape: vec![1, 1] });
        let got = |card: Result<Answer, String>, other: Result<Answer, String>| {
            let ways = std::cell::RefCell::new([Some(other), Some(card)]);
            card_first(|gpu| ways.borrow_mut()[gpu as usize].take().unwrap()).map(|(a, by_card)| (a.mask[0], by_card))
        };
        assert_eq!(got(answer(1.), answer(2.)), Ok((1., true)));
        assert_eq!(got(Err("no card".into()), answer(2.)), Ok((2., false)));
        assert_eq!(got(answer(f32::NAN), answer(2.)), Ok((2., false)));
        assert_eq!(got(Err("a".into()), Err("b".into())), Err("b".into()));
    }

    /// The model's answer, made as large as the picture, is what the library makes of it.
    #[test]
    fn the_answer_is_spread_over_the_picture() {
        let mask: Vec<f32> = (0..32 * 20).map(|n| ((n * 37 % 101) as f32).sin()).collect();
        let (lo, hi) = mask.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        let grey = image::GrayImage::from_fn(32, 20, |x, y| image::Luma([((mask[(y * 32 + x) as usize] - lo) / (hi - lo) * 255.0).round() as u8]));
        for (w, h) in [(1, 1), (32, 20), (7, 300), (701, 503)] {
            let img = RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, 3, 255 - (x * y % 90) as u8]));
            let large = image::imageops::resize(&grey, w, h, image::imageops::FilterType::Triangle);
            let mut right = img.clone();
            right.pixels_mut().zip(large.pixels()).for_each(|(p, a)| p[3] = ((p[3] as u32 * a[0] as u32 + 127) / 255) as u8);
            assert!(cut_out(&img, Answer { mask: mask.clone(), shape: vec![1, 1, 20, 32] }, (32, 20)) == right, "{w} x {h}");
        }
    }

    /// With the small model (fetched for the tests into target\models): a bright square on a plain
    /// background keeps the square and drops the background.
    #[test]
    fn background_goes() {
        let model = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("models").join("u2netp.onnx");
        if !model.is_file() {
            eprintln!("no test model here");
            return;
        }
        let img = image::RgbaImage::from_fn(400, 300, |x, y| {
            let inside = (120..280).contains(&x) && (70..230).contains(&y);
            if inside { image::Rgba([230, 60, 40, 255]) } else { image::Rgba([235, 235, 235, 255]) }
        });
        // (The test program can't be the one that runs a model on the graphics card.)
        let out = remove(&img, &model, false).unwrap();
        let (middle, corner) = (out.get_pixel(200, 150)[3], out.get_pixel(10, 10)[3]);
        assert!(middle > 200 && corner < 40, "middle {middle}, corner {corner}");
        assert_eq!(&out.get_pixel(200, 150).0[..3], &[230, 60, 40]);
    }
}
