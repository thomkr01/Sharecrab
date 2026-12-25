//! Small pictures for the grid, made on a background thread so the window never stalls.
//! Each one is kept on disk once made (lossless WebP in the data folder's Thumbnails), so
//! opening the history again reads a small file instead of decoding every full screenshot.
//! A video's is its first picture, with its length and size kept beside it. (An iPhone photo's
//! size is kept too: only Windows can tell it, and it's asked in another process.)

use crate::faults::Code;
use crate::icons::{Pic, Wake};
use crate::videothumb::{self, Facts};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{channel, Receiver, Sender};

pub enum Thumb {
    Ready(Pic),
    /// Why there is none.
    Failed(String),
}

pub struct Thumbs {
    map: HashMap<(u32, String), Thumb>,
    /// Keep them as big as they're shown (the setting).
    pub sharp: bool,
    order: VecDeque<(u32, String)>,
    pixels: usize,
    pending: HashSet<(u32, String)>,
    /// Of the videos and iPhone photos whose picture was made or read.
    facts: HashMap<String, Facts>,
    tx: Sender<(u32, String)>,
    /// Videos have a thread of their own: they're slow to read, and one at a time takes little memory.
    videos: Sender<(u32, String)>,
    rx: Receiver<Made>,
}

/// A small picture as a thread made it.
type Made = ((u32, String), Result<(Pic, Option<Facts>), String>);

/// The usual size of the small pictures, and the bigger ones kept for sharp gallery pictures.
const MAX_SIDE: u32 = 420;
const SIZES: [u32; 4] = [420, 840, 1280, 1920];
/// Pictures kept on the graphics card, counted in pixels (as many as 400 of the usual size).
const MAX_PIXELS: usize = 400 * 420 * 315;
/// Most small pictures kept on disk; the oldest go first.
const MAX_ON_DISK: usize = 3000;

/// The small picture for a file: from the disk cache when it's there and the file hasn't
/// changed since, otherwise made from the file and stored.
fn make(path: &str, side: u32) -> Result<image::RgbaImage, String> {
    let cached = cache_file(path, side);
    let video = videothumb::is_video(path.as_ref());
    let photo = !video && crate::imgtools::is_photo(path.as_ref());
    if let Some(c) = &cached {
        // (A video's or an iPhone photo's counts only with its facts.)
        if let Some(i) = (!(video || photo) || kept_facts(c).is_some()).then(|| image::open(c).ok()).flatten() {
            return Ok(i.to_rgba8());
        }
    }
    let (full, facts) = if video {
        let (picture, facts) = videothumb::read(path.as_ref()).ok_or("This video can't be read")?;
        (image::DynamicImage::from(picture), Some(facts))
    } else {
        let picture = crate::imgtools::open(std::path::Path::new(path))?;
        let facts = photo.then(|| Facts { seconds: 0.0, width: picture.width(), height: picture.height() });
        (image::DynamicImage::from(picture), facts)
    };
    // Never bigger than the picture itself; shrunk with a good filter.
    let t = if full.width() <= side && full.height() <= side { full } else { full.resize(side, side, image::imageops::FilterType::Lanczos3) }.into_rgba8();
    if let Some(c) = cached {
        if store(&c, &t).is_ok() {
            if let Some(facts) = facts {
                let _ = std::fs::write(c.with_extension("video"), facts.to_line());
            }
        }
        // The picture changed while it was read: this one would never be found again.
        if cache_file(path, side).as_ref() != Some(&c) {
            remove_kept(&c);
        }
    }
    Ok(t)
}

/// The facts kept beside a video's small picture.
fn kept_facts(picture: &std::path::Path) -> Option<Facts> {
    Facts::from_line(&std::fs::read_to_string(picture.with_extension("video")).ok()?)
}

fn remove_kept(picture: &std::path::Path) {
    let _ = std::fs::remove_file(picture);
    let _ = std::fs::remove_file(picture.with_extension("video"));
}

/// A thread that makes the small pictures asked for, one after the other.
fn maker(name: String, jobs: std::sync::Arc<std::sync::Mutex<Receiver<(u32, String)>>>, done: Sender<Made>, wake: Wake) {
    std::thread::Builder::new()
        .name(name)
        .spawn(move || loop {
            let job = jobs.lock().ok().and_then(|r| r.recv().ok());
            let Some((side, path)) = job else { break };
            // (A file that breaks the reader has no picture. The next one gets its turn.)
            let img = crate::faults::caught(Code::Background, || make(&path, side)).unwrap_or(Err("its reader stopped".into())).map(|t| (Pic::new(&t), cache_file(&path, side).and_then(|c| kept_facts(&c))));
            let _ = done.send(((side, path), img));
            wake.wake();
        })
        .ok();
}

fn cache_dir() -> std::path::PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join("sharecrab-test-thumbnails");
    }
    crate::settings::data_dir().join("Thumbnails")
}

/// Named after the file's path, size and time, so a changed file gets a new small picture.
fn cache_file(path: &str, side: u32) -> Option<std::path::PathBuf> {
    Some(cache_dir().join(name_of(path, &std::fs::metadata(path).ok()?, side)?))
}

fn name_of(path: &str, meta: &std::fs::Metadata, side: u32) -> Option<String> {
    Some(cache_name(path, meta.len(), meta.modified().ok()?, side))
}

fn cache_name(path: &str, size: u64, changed: std::time::SystemTime, side: u32) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    size.hash(&mut h);
    changed.hash(&mut h);
    side.hash(&mut h);
    // Those made before pictures were shown in their own colours aren't used any more.
    "colours".hash(&mut h);
    format!("{:016x}.webp", h.finish())
}

/// Delete the kept small pictures of a file that was there with this size and changed time.
pub fn forget_kept(path: &str, size: u64, changed: std::time::SystemTime) {
    for side in SIZES {
        remove_kept(&cache_dir().join(cache_name(path, size, changed, side)));
    }
}

/// Delete the kept small pictures that aren't of one of these files as it is now: they still show what
/// was redacted or deleted since.
pub fn keep_only(paths: &[String]) {
    let mut fit = HashSet::new();
    for p in paths {
        if let Ok(meta) = std::fs::metadata(p) {
            fit.extend(SIZES.into_iter().filter_map(|s| name_of(p, &meta, s)));
        }
    }
    for e in std::fs::read_dir(cache_dir()).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // (Only files named as they are here.)
        let ours = name.split_once('.').filter(|(n, end)| n.len() == 16 && n.bytes().all(|b| b.is_ascii_hexdigit()) && ["webp", "video", "tmp"].contains(end));
        if ours.is_some_and(|(n, end)| end == "tmp" || !fit.contains(&format!("{n}.webp"))) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn store(file: &std::path::Path, t: &image::RgbaImage) -> Result<(), String> {
    use image::ImageEncoder;
    let dir = cache_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut buf)
        .write_image(t.as_raw(), t.width(), t.height(), image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    // Write beside, then rename: a half-written file is never read as a picture.
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, &buf).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, file).map_err(|e| e.to_string())?;
    prune(&dir);
    Ok(())
}

/// Keep the cache from growing without end: drop the oldest beyond MAX_ON_DISK.
fn prune(dir: &std::path::Path) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static WRITES: AtomicUsize = AtomicUsize::new(0);
    if WRITES.fetch_add(1, Ordering::Relaxed) % 100 != 0 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = rd
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() <= MAX_ON_DISK {
        return;
    }
    files.sort();
    for (_, p) in files.iter().take(files.len() - MAX_ON_DISK) {
        let _ = std::fs::remove_file(p);
    }
}

fn pixels(p: &Pic) -> usize {
    p.size[0] as usize * p.size[1] as usize
}

impl Thumbs {
    pub fn new(wake: Wake) -> Thumbs {
        let (tx, job_rx) = channel::<(u32, String)>();
        let (videos, video_rx) = channel::<(u32, String)>();
        let (done_tx, rx) = channel();
        let job_rx = std::sync::Arc::new(std::sync::Mutex::new(job_rx));
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 4);
        for n in 0..workers {
            maker(format!("thumbnails-{n}"), job_rx.clone(), done_tx.clone(), wake.clone());
        }
        maker("video-thumbnails".into(), std::sync::Arc::new(std::sync::Mutex::new(video_rx)), done_tx, wake);
        Thumbs { map: HashMap::new(), sharp: false, order: VecDeque::new(), pixels: 0, pending: HashSet::new(), facts: HashMap::new(), tx, videos, rx }
    }

    /// A video's length and size, or an iPhone photo's size, once its small picture is there.
    pub fn facts(&self, path: &str) -> Option<Facts> {
        self.facts.get(path).copied()
    }

    /// Take in the ones made since the last time. Not `shown`: nobody looks, they're let go again.
    pub fn poll(&mut self, shown: bool, cx: &mut gpui::App) {
        while let Ok((key, img)) = self.rx.try_recv() {
            self.pending.remove(&key);
            if !shown {
                continue;
            }
            let t = match img {
                Ok((pic, facts)) => {
                    if let Some(facts) = facts {
                        self.facts.insert(key.1.clone(), facts);
                    }
                    self.pixels += pixels(&pic);
                    Thumb::Ready(pic)
                }
                Err(why) => Thumb::Failed(why),
            };
            self.map.insert(key.clone(), t);
            self.order.push_back(key);
            while self.pixels > MAX_PIXELS && self.order.len() > 1 {
                if let Some(Thumb::Ready(old)) = self.order.pop_front().and_then(|old| self.map.remove(&old)) {
                    self.pixels = self.pixels.saturating_sub(pixels(&old));
                    old.free(cx);
                }
            }
        }
    }

    /// The small picture for a file shown `shown` pixels wide. With sharp pictures on, one at least
    /// that big is made; meanwhile a smaller one already there stands in.
    pub fn get(&mut self, path: &str, shown: f32) -> Option<&Thumb> {
        let side = if self.sharp { SIZES.into_iter().find(|s| *s as f32 >= shown).unwrap_or(SIZES[3]) } else { MAX_SIDE };
        let key = (side, path.to_string());
        if !self.map.contains_key(&key) && !self.pending.contains(&key) {
            self.pending.insert(key.clone());
            let to = if videothumb::is_video(path.as_ref()) { &self.videos } else { &self.tx };
            let _ = to.send(key.clone());
        }
        if self.map.contains_key(&key) {
            return self.map.get(&key);
        }
        let other = SIZES.into_iter().rev().find(|s| self.map.contains_key(&(*s, path.to_string())))?;
        self.map.get(&(other, path.to_string()))
    }

    /// The small picture of a file that is shown already.
    pub fn shown(&self, path: &str) -> Option<&Pic> {
        SIZES.iter().find_map(|side| match self.map.get(&(*side, path.to_string()))? {
            Thumb::Ready(pic) => Some(pic),
            Thumb::Failed(_) => None,
        })
    }

    /// Let go of all of them. They're read again from the disk when they're shown.
    pub fn clear(&mut self, cx: &mut gpui::App) {
        for (_, t) in self.map.drain() {
            if let Thumb::Ready(pic) = t {
                pic.free(cx);
            }
        }
        self.order.clear();
        self.pixels = 0;
    }

    /// The person may have installed what was missing for these.
    pub fn try_photos_again(&mut self) {
        let again = |t: &Thumb| matches!(t, Thumb::Failed(why) if crate::sys::photos::needs_a_part(why));
        self.map.retain(|_, t| !again(t));
        self.order.retain(|key| self.map.contains_key(key));
    }

    pub fn forget(&mut self, path: &str, cx: &mut gpui::App) {
        self.facts.remove(path);
        for s in SIZES {
            if let Some(Thumb::Ready(old)) = self.map.remove(&(s, path.to_string())) {
                self.pixels = self.pixels.saturating_sub(pixels(&old));
                old.free(cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// The stored small pictures are lossless: read back, every pixel is the same.
    #[test]
    fn stored_thumbnails_are_lossless() {
        use image::ImageEncoder;
        let t = image::RgbaImage::from_fn(97, 61, |x, y| image::Rgba([(x * 7) as u8, (y * 13) as u8, ((x ^ y) * 3) as u8, 255]));
        let mut buf = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut buf)
            .write_image(t.as_raw(), t.width(), t.height(), image::ExtendedColorType::Rgba8)
            .unwrap();
        let back = image::load_from_memory(&buf).unwrap().to_rgba8();
        assert_eq!(back.as_raw(), t.as_raw());
    }
}
#[cfg(test)]
mod sizes {
    /// Sharper gallery pictures are really bigger (up to the picture's own size), and the usual
    /// size stays as it was.
    #[test]
    fn bigger_small_pictures() {
        let dir = std::env::temp_dir().join(format!("sharecrab-thumb-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("big.png");
        image::RgbaImage::from_fn(2000, 1000, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255])).save(&p).unwrap();
        let small = dir.join("small.png");
        image::RgbaImage::from_pixel(300, 200, image::Rgba([1, 2, 3, 255])).save(&small).unwrap();
        let path = p.to_string_lossy().to_string();
        assert_eq!(super::make(&path, 420).unwrap().dimensions(), (420, 210));
        assert_eq!(super::make(&path, 1280).unwrap().dimensions(), (1280, 640));
        let small = small.to_string_lossy().to_string();
        assert_eq!(super::make(&small, 1920).unwrap().dimensions(), (300, 200));
        // A picture that is redacted, deleted or taken from the history leaves no small picture behind.
        let kept = || std::fs::read_dir(super::cache_dir()).unwrap().count();
        let other = super::cache_dir().join("mine.webp");
        std::fs::write(&other, "x").unwrap();
        super::keep_only(&[path.clone(), small.clone()]);
        assert_eq!(kept(), 4);
        image::RgbaImage::new(2000, 1000).save(&p).unwrap();
        super::make(&path, 420).unwrap();
        assert_eq!(kept(), 5, "the old ones are still there");
        super::keep_only(&[path.clone(), small.clone()]);
        assert_eq!(kept(), 3);
        assert_eq!(super::make(&path, 420).unwrap().get_pixel(9, 9)[2], 0);
        // A file that moves away takes all its small pictures with it, and no others.
        let (one, meta) = (super::cache_file(&small, 420).unwrap(), std::fs::metadata(&small).unwrap());
        super::make(&small, 420).unwrap();
        super::make(&small, 1280).unwrap();
        super::forget_kept(&small, meta.len(), meta.modified().unwrap());
        assert!(!one.exists() && !super::cache_file(&small, 1280).unwrap().exists() && super::cache_file(&path, 420).unwrap().exists());
        std::fs::remove_file(&p).unwrap();
        super::keep_only(&[path]);
        assert!(kept() == 1 && other.is_file());
        let _ = std::fs::remove_dir_all(super::cache_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
