//! Background remover: an image-segmentation model (ONNX, chosen by the person, as in ShareX)
//! run by Windows ML, which is part of Windows and uses the graphics card when it can. The model's
//! answer becomes the picture's transparency.

use image::RgbaImage;
use std::path::Path;

/// Where to get a small, free model (U²-Netp, Apache-2.0, 4.6 MB, from the rembg project).
pub const SMALL_MODEL: &str = "https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2netp.onnx";

pub fn model_dir() -> std::path::PathBuf {
    crate::settings::data_dir().join("Models")
}

/// Fetch the small model into Sharecrab's Models folder.
pub fn download_small() -> Result<std::path::PathBuf, String> {
    use std::io::Read;
    let mut r = crate::cloud::agent().get(SMALL_MODEL).header("User-Agent", "Sharecrab").call().map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    r.body_mut().as_reader().take(64 << 20).read_to_end(&mut data).map_err(|e| e.to_string())?;
    if data.len() < 1_000_000 {
        return Err("the download was too small to be the model".into());
    }
    std::fs::create_dir_all(model_dir()).map_err(|e| e.to_string())?;
    let to = model_dir().join("u2netp.onnx");
    std::fs::write(&to, data).map_err(|e| e.to_string())?;
    Ok(to)
}

/// The picture with its background made see-through; `gpu` false runs on the processor only.
#[cfg(windows)]
pub fn remove(img: &RgbaImage, model: &Path, gpu: bool) -> Result<RgbaImage, String> {
    use windows::core::{Interface, HSTRING};
    use windows::AI::MachineLearning::*;
    let e = |e: windows::core::Error| e.to_string();
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let m = LearningModel::LoadFromFilePath(&HSTRING::from(model.as_os_str())).map_err(|x| format!("the model can't be read: {x}"))?;
    let input = m.InputFeatures().map_err(e)?.GetAt(0).map_err(e)?;
    let output = m.OutputFeatures().map_err(e)?.GetAt(0).map_err(e)?;
    let desc: TensorFeatureDescriptor = input.cast().map_err(|_| "the model doesn't take a picture".to_string())?;
    let shape: Vec<i64> = desc.Shape().map_err(e)?.into_iter().collect();
    // [1, 3, height, width]; models that leave the size open get 320 × 320.
    let side = |v: i64| if v > 0 { v as u32 } else { 320 };
    let (h, w) = match shape[..] {
        [_, 3, a, b] => (side(a), side(b)),
        _ => return Err(format!("the model takes {shape:?}, not a picture of [1, 3, height, width]")),
    };
    // Bigger models (like RMBG 1024) expect -0.5..0.5; the U²-Net family the ImageNet colours.
    let (mean, std) = if w >= 1024 { ([0.5f32; 3], [1.0f32; 3]) } else { ([0.485, 0.456, 0.406], [0.229, 0.224, 0.225]) };
    let small = image::imageops::resize(img, w, h, image::imageops::FilterType::Triangle);
    let plane = (w * h) as usize;
    let mut data = vec![0f32; plane * 3];
    for (i, p) in small.pixels().enumerate() {
        for c in 0..3 {
            data[c * plane + i] = (p[c] as f32 / 255.0 - mean[c]) / std[c];
        }
    }
    let tensor = TensorFloat::CreateFromShapeArrayAndDataArray(&[1, 3, h as i64, w as i64], &data).map_err(e)?;
    let kind = if gpu { LearningModelDeviceKind::Default } else { LearningModelDeviceKind::Cpu };
    let session = LearningModelSession::CreateFromModelOnDevice(&m, &LearningModelDevice::Create(kind).map_err(e)?).map_err(e)?;
    let binding = LearningModelBinding::CreateFromSession(&session).map_err(e)?;
    binding.Bind(&input.Name().map_err(e)?, &tensor).map_err(e)?;
    let result = session.Evaluate(&binding, &HSTRING::from("sharecrab")).map_err(|x| format!("the model didn't run: {x}"))?;
    let out: TensorFloat = result.Outputs().map_err(e)?.Lookup(&output.Name().map_err(e)?).map_err(e)?.cast().map_err(e)?;
    let oshape: Vec<i64> = out.Shape().map_err(e)?.into_iter().collect();
    let view = out.GetAsVectorView().map_err(e)?;
    let mut mask = vec![0f32; view.Size().map_err(e)? as usize];
    view.GetMany(0, &mut mask).map_err(e)?;
    let (mh, mw) = match oshape[..] {
        [.., a, b] if (a * b) as usize <= mask.len() => (a as u32, b as u32),
        _ => (h, w),
    };
    mask.truncate((mh * mw) as usize);
    // Stretch the answer to 0..1 (some models aren't exactly in that range).
    let (lo, hi) = mask.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    let span = (hi - lo).max(1e-6);
    let gray = image::GrayImage::from_fn(mw, mh, |x, y| image::Luma([(((mask[(y * mw + x) as usize] - lo) / span) * 255.0).round().clamp(0.0, 255.0) as u8]));
    let alpha = image::imageops::resize(&gray, img.width(), img.height(), image::imageops::FilterType::Triangle);
    let mut out = img.clone();
    for (p, a) in out.pixels_mut().zip(alpha.pixels()) {
        p[3] = ((p[3] as u32 * a[0] as u32 + 127) / 255) as u8;
    }
    Ok(out)
}

#[cfg(all(test, windows))]
mod tests {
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
        for gpu in [false, true] {
            let t = std::time::Instant::now();
            let out = super::remove(&img, &model, gpu).unwrap();
            let (middle, corner) = (out.get_pixel(200, 150)[3], out.get_pixel(10, 10)[3]);
            eprintln!("graphics card {gpu}: {} ms, middle {middle}, corner {corner}", t.elapsed().as_millis());
            assert!(middle > 200 && corner < 40, "middle {middle}, corner {corner}");
            assert_eq!(&out.get_pixel(200, 150).0[..3], &[230, 60, 40]);
        }
    }
}
