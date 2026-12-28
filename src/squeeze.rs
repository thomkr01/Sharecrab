//! Smaller PNGs with oxipng: the capture is saved at once as before, then squeezed again quietly
//! in the background (one low-priority thread, nothing while a fullscreen game is in front) and
//! swapped in only if it's smaller, the file hasn't been touched since, and the new file decodes
//! (with the `image` crate's own decoder) to exactly the same pixels.

use crate::locks::Mutex;
use crate::tasks::{Event, Shared};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::Arc;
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
    // (In the same form, as mostly, they are compared as they are.)
    let same = if a.color() == b.color() { a.as_bytes() == b.as_bytes() } else { a.into_rgba8() == b.into_rgba8() };
    same.then_some(out)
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
            crate::os::pc::step_back();
            for (id, path) in rx {
                // Let pasting and uploading go first; never compete with a game.
                std::thread::sleep(Duration::from_secs(3));
                while crate::gamecap::fullscreen_foreground().is_some() {
                    std::thread::sleep(Duration::from_secs(5));
                }
                // In the editor, or being uploaded or moved: later.
                let Some(_alone) = crate::working::InUse::alone(&path) else {
                    let _ = again.send((id, path));
                    continue;
                };
                if let Some((bytes, was)) = squeeze_file(&path, || ()) {
                    shared.send(Event::Shrunk { id, bytes, was });
                }
            }
        });
        tx
    });
    let _ = tx.send((id, path.to_path_buf()));
}

/// Returns the new size when the file was made smaller, and its size and time before. `checked`: for a test, just before the file
/// gets its place.
fn squeeze_file(path: &Path, checked: impl FnOnce()) -> Option<(u64, (u64, std::time::SystemTime))> {
    let time = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    let png = std::fs::read(path).ok()?;
    let out = smaller(&png)?;
    let tmp = path.with_extension("png.tmp");
    // (With the capture's own time, and on the drive before it takes the place of a good file.)
    let made = std::fs::File::create(&tmp).and_then(|mut f| f.write_all(&out).and_then(|()| f.set_modified(time)).and_then(|()| f.sync_all()));
    let placed = made.is_ok() && {
        // Edited, renamed or replaced meanwhile? Then it's left alone: what was redacted may not come
        // back. Nor can that happen between this look and the rename.
        let _only = crate::os::files::Placing::start(path);
        let same = std::fs::read(path).is_ok_and(|now| now == png);
        checked();
        same && crate::savefile::when_free(crate::savefile::SHORT_WAIT, crate::os::files::used, || crate::os::files::put_over(&tmp, path)).is_ok()
    };
    if !placed {
        forget(path);
        return None;
    }
    Some((out.len() as u64, (png.len() as u64, time)))
}

/// What was left beside a picture when Sharecrab ended while it made it smaller: it still shows what is
/// redacted or deleted now.
pub fn forget(path: &Path) {
    // (A virus scanner can read a new file for a moment.)
    let _ = crate::savefile::when_free(crate::savefile::SHORT_WAIT, crate::os::files::used, || std::fs::remove_file(path.with_extension("png.tmp")));
}

/// Whether a file is what `squeeze_file` had until then: beside its picture, with the picture's own time or broken off.
pub fn left_behind(file: &Path) -> bool {
    let Some(picture) = file.file_name().and_then(|n| n.to_str()?.strip_suffix(".png.tmp")).map(|name| file.with_file_name(format!("{name}.png"))) else { return false };
    let time = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let broken = || std::fs::read(file).is_ok_and(|all| all.is_empty() || all.starts_with(b"\x89PNG") && !all.ends_with(b"IEND\xae\x42\x60\x82"));
    time(&picture).is_some_and(|at| time(file) == Some(at) || broken())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smaller_with_the_same_pixels() {
        let img = crate::testimage::make();
        let mut png = Vec::new();
        crate::encode::png_bytes(&img, false, &mut png).unwrap();
        let out = smaller(&png).expect("smaller");
        eprintln!("{} KB -> {} KB", png.len() / 1024, out.len() / 1024);
        assert_eq!(image::load_from_memory(&out).unwrap().to_rgba8().as_raw(), img.as_raw());
        let p = std::env::temp_dir().join(format!("sharecrab-sq-{}.png", crate::naming::random_u64()));
        std::fs::write(&p, &png).unwrap();
        let was = (png.len() as u64, std::fs::metadata(&p).unwrap().modified().unwrap());
        assert_eq!(squeeze_file(&p, || ()), Some((out.len() as u64, was)));
        std::fs::write(&p, b"not a png").unwrap();
        assert_eq!(squeeze_file(&p, || ()), None);
        let _ = std::fs::remove_file(&p);
    }

    /// A picture that is redacted at the last moment stays redacted.
    #[test]
    fn never_over_a_newer_picture() {
        let p = std::env::temp_dir().join(format!("sharecrab-sq-new-{}.png", crate::naming::random_u64()));
        let mut png = Vec::new();
        crate::encode::png_bytes(&crate::testimage::make(), false, &mut png).unwrap();
        std::fs::write(&p, &png).unwrap();
        let mut editor = None;
        squeeze_file(&p, || {
            let p = p.clone();
            editor = Some(std::thread::spawn(move || crate::savefile::write_whole(&p, b"redacted").unwrap()));
            std::thread::sleep(Duration::from_millis(300));
        });
        editor.unwrap().join().unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"redacted");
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
                crate::encode::png_bytes(&i.to_rgba8(), false, &mut b).unwrap();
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
