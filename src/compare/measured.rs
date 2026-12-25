//! How large and how good a video becomes, by encoding given pictures and reading them back.

use crate::rec_native::mf;

/// Encode given RGBA frames and look at the result: bytes, and the average brightness PSNR
/// (brightness only, so no colour-standard guess is involved). `sharex`: ShareX's encoder set-up.
pub fn encode_and_measure(frames: &[image::RgbaImage], fps: u32, kbps: u32, sharex: bool) -> Option<(u64, f64)> {
    let (w, h) = frames.first()?.dimensions();
    let out = std::env::temp_dir().join(format!("sharecrab-measure-{}.mp4", crate::naming::random_u64()));
    let run = || -> Result<(u64, f64), String> {
        let _s = mf::Session::start()?;
        let wr = mf::Writer::set_up(&out, w, h, fps, kbps, 0, if sharex { mf::SHAREX } else { mf::OURS })?;
        let d = 10_000_000 / fps as i64;
        for (i, f) in frames.iter().enumerate() {
            let px: Vec<u8> = f.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
            wr.write(&px, i as i64 * d, d)?;
        }
        wr.finish()?;
        let size = std::fs::metadata(&out).map_err(|e| e.to_string())?.len();
        let (mut k, mut sum) = (0usize, 0.0f64);
        mf::decode(&out, |rgba, _, _, _| {
            if let Some(f) = frames.get(k) {
                let y = |p: &[u8]| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                let (mut e, mut c) = (0f64, 0f64);
                for (a, b) in rgba.chunks_exact(4).zip(f.as_raw().chunks_exact(4)).step_by(3) {
                    e += (y(a) - y(b)).powi(2);
                    c += 1.0;
                }
                sum += 10.0 * (65025.0 / (e / c).max(1e-9)).log10();
            }
            k += 1;
        })?;
        if k < frames.len() {
            return Err(format!("{k} of {} frames came back", frames.len()));
        }
        Ok((size, sum / frames.len() as f64))
    };
    let r = run();
    let _ = std::fs::remove_file(&out);
    r.ok()
}
