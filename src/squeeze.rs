//! Smaller PNGs with oxipng: the capture is saved at once as before, then squeezed again quietly
//! in the background (one low-priority thread, nothing while a fullscreen game is in front) and
//! swapped in only if it's smaller, the file hasn't been touched since, and the new file decodes
//! (with the `image` crate's own decoder) to exactly the same pixels.

use crate::tasks::{Event, Shared};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The smaller PNG, if there is one, with exactly the same pixels.
pub fn smaller(png: &[u8]) -> Option<Vec<u8>> {
    let out = oxipng::optimize_from_memory(png, &options()).ok()?;
    if out.len() >= png.len() {
        return None;
    }
    let (a, b) = (image::load_from_memory(png).ok()?, image::load_from_memory(&out).ok()?);
    // 8-bit only: the comparison below is 8-bit (and nothing here makes 16-bit pictures).
    if matches!(a.color(), image::ColorType::Rgb16 | image::ColorType::Rgba16 | image::ColorType::L16 | image::ColorType::La16) {
        return None;
    }
    (a.to_rgba8().as_raw() == b.to_rgba8().as_raw()).then_some(out)
}

fn options() -> oxipng::Options {
    let mut o = oxipng::Options::from_preset(1);
    o.filters = [oxipng::FilterStrategy::NONE, oxipng::FilterStrategy::SUB, oxipng::FilterStrategy::Bigrams].into_iter().collect();
    // Level 9 is the highest the Rust compressor has.
    o.deflater = oxipng::Deflater::Libdeflater { compression: 9 };
    o.timeout = Some(Duration::from_secs(20));
    o
}

static QUEUE: Mutex<Option<Sender<(u64, PathBuf)>>> = Mutex::new(None);

/// Squeeze a just-saved PNG when there's time.
pub fn later(shared: &Arc<Shared>, id: u64, path: &Path) {
    let Ok(mut q) = QUEUE.lock() else { return };
    let tx = q.get_or_insert_with(|| {
        let (tx, rx) = std::sync::mpsc::channel::<(u64, PathBuf)>();
        let (shared, again) = (shared.clone(), tx.clone());
        let _ = std::thread::Builder::new().name("squeeze".into()).spawn(move || {
            lowest_priority();
            for (id, path) in rx {
                // Let pasting and uploading go first; never compete with a game.
                std::thread::sleep(Duration::from_secs(3));
                while crate::gamecap::fullscreen_foreground().is_some() {
                    std::thread::sleep(Duration::from_secs(5));
                }
                // In the editor, or being uploaded or moved: later.
                let Some(_alone) = crate::tasks::InUse::alone(&path) else {
                    let _ = again.send((id, path));
                    continue;
                };
                if let Some(bytes) = squeeze_file(&path) {
                    shared.send(Event::Shrunk { id, bytes });
                }
            }
        });
        tx
    });
    let _ = tx.send((id, path.to_path_buf()));
}

/// Returns the new size when the file was made smaller.
fn squeeze_file(path: &Path) -> Option<u64> {
    let before = std::fs::metadata(path).ok()?;
    let png = std::fs::read(path).ok()?;
    let out = smaller(&png)?;
    let tmp = path.with_extension("png.tmp");
    std::fs::write(&tmp, &out).ok()?;
    // Edited, renamed or replaced meanwhile? Then it's left alone.
    let now = std::fs::metadata(path).ok();
    let same = now.is_some_and(|n| n.len() == before.len() && n.modified().ok() == before.modified().ok());
    if !same || std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    // Keep the capture's own time.
    if let (Ok(f), Ok(t)) = (std::fs::OpenOptions::new().write(true).open(path), before.modified()) {
        let _ = f.set_modified(t);
    }
    Some(out.len() as u64)
}

fn lowest_priority() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smaller_with_the_same_pixels() {
        let img = crate::testimage::make();
        let mut png = Vec::new();
        crate::tasks::png_bytes(&img, false, &mut png).unwrap();
        let out = smaller(&png).expect("smaller");
        eprintln!("{} KB -> {} KB", png.len() / 1024, out.len() / 1024);
        assert_eq!(image::load_from_memory(&out).unwrap().to_rgba8().as_raw(), img.as_raw());
        let p = std::env::temp_dir().join(format!("sharecrab-sq-{}.png", crate::naming::random_u64()));
        std::fs::write(&p, &png).unwrap();
        assert_eq!(squeeze_file(&p), Some(out.len() as u64));
        std::fs::write(&p, b"not a png").unwrap();
        assert_eq!(squeeze_file(&p), None);
        let _ = std::fs::remove_file(&p);
    }

    /// Real screenshots, read only (cargo test -- --ignored squeeze_real).
    #[test]
    #[ignore]
    fn squeeze_real_screenshots() {
        let mut files: Vec<PathBuf> = crate::history::load().iter().filter(|i| i.path.ends_with(".png") && i.exists()).map(|i| PathBuf::from(&i.path)).collect();
        files.reverse();
        files.truncate(24);
        let pngs: Vec<Vec<u8>> = files
            .iter()
            .filter_map(|f| image::open(f).ok())
            .map(|i| {
                let mut b = Vec::new();
                crate::tasks::png_bytes(&i.to_rgba8(), false, &mut b).unwrap();
                b
            })
            .collect();
        let total: usize = pngs.iter().map(|p| p.len()).sum();
        eprintln!("{} pictures, {} KB as saved now", pngs.len(), total / 1024);
        use oxipng::{Deflater, FilterStrategy as F, Options};
        let mk = |f: Vec<F>, c: u8| {
            let mut o = Options::from_preset(1);
            o.filters = f.into_iter().collect();
            o.deflater = Deflater::Libdeflater { compression: c };
            o
        };
        for (name, o) in [
            ("used here", options()),
            ("bigrams 9", mk(vec![F::Bigrams], 9)),
            ("none+sub+entropy+bigrams 9", mk(vec![F::NONE, F::SUB, F::Entropy, F::Bigrams], 9)),
            ("preset 1 (10)", Options::from_preset(1)),
            ("preset 2 (11)", Options::from_preset(2)),
        ] {
            let t = std::time::Instant::now();
            let n: usize = pngs.iter().map(|p| oxipng::optimize_from_memory(p, &o).map(|x| x.len().min(p.len())).unwrap_or(p.len())).sum();
            eprintln!("{name}: {} KB ({:.1} % smaller), {:.0} ms each", n / 1024, 100.0 - n as f64 * 100.0 / total as f64, t.elapsed().as_millis() as f64 / pngs.len() as f64);
        }
    }
}
