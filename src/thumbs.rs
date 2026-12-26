//! Small pictures for the grid, made on a background thread so the window never stalls.
//! Each one is kept on disk once made (lossless WebP in the data folder's Thumbnails), so
//! opening the history again reads a small file instead of decoding every full screenshot.
//! A video's is its first picture, with its length and size kept beside it. (An iPhone photo's
//! size is kept too: only Windows can tell it, and it's asked in another process.)

use crate::faults::Code;
use crate::icons::{Pic, Wake};
use crate::keptthumbs::{name_of, remove_kept, FOLDER, SIZES};
use crate::thumbqueue::{Key, Queue};
use crate::videothumb::{self, Facts};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Condvar};

pub enum Thumb {
    Ready(Pic),
    /// Why there is none.
    Failed(String),
}

pub struct Thumbs {
    /// Each with the drawing of the window that showed it last.
    map: HashMap<Key, (Thumb, u64)>,
    /// Keep them as big as they're shown (the setting).
    pub sharp: bool,
    pixels: usize,
    turn: u64,
    /// Of the videos and iPhone photos whose picture was made or read.
    facts: HashMap<String, Facts>,
    asked: Arc<Waiting>,
    rx: Receiver<Made>,
}

/// A small picture as a thread made it, with its number in the queue.
struct Made {
    key: Key,
    number: u64,
    /// None: the file changed while it was read.
    made: Option<Result<(Pic, Option<Facts>), String>>,
}

/// What the threads that make them wait for.
#[derive(Default)]
struct Waiting {
    queue: crate::locks::Mutex<Queue>,
    more: Condvar,
    ended: AtomicBool,
}

impl Waiting {
    fn change<T>(&self, how: impl FnOnce(&mut Queue) -> T) -> T {
        how(&mut self.queue.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// The next one to make, once there is one. None: that was all.
    fn next(&self, video: bool) -> Option<(Key, u64)> {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        while !self.ended.load(Relaxed) {
            if let Some(next) = queue.next(video) {
                return Some(next);
            }
            queue = self.more.wait(queue).unwrap_or_else(|e| e.into_inner());
        }
        None
    }
}

/// The usual size of the small pictures.
const MAX_SIDE: u32 = SIZES[0];
/// Pictures kept on the graphics card, counted in pixels (as many as 400 of the usual size).
const MAX_PIXELS: usize = 400 * 420 * 315;
/// Most small pictures kept on disk; the oldest go first.
const MAX_ON_DISK: usize = 3000;

/// The small picture for a file: from the disk cache when it's there and the file hasn't
/// changed since, otherwise made from the file and stored.
fn make(path: &str, side: u32) -> Result<image::RgbaImage, String> {
    let cached = cache_file(path, side);
    let video = videothumb::is_video(path.as_ref());
    let own = !video && crate::ownreaders::kind(path.as_ref()).is_some();
    if let Some(c) = &cached {
        // (A video's, and one that only Sharecrab's own readers read, count only with their facts.)
        if let Some(i) = (!(video || own) || kept_facts(c).is_some()).then(|| image::open(c).ok()).flatten() {
            return Ok(i.to_rgba8());
        }
    }
    let (full, facts) = if video {
        let (picture, facts) = videothumb::read(path.as_ref()).ok_or("This video can't be read")?;
        (picture, Some(facts))
    } else {
        let picture = crate::imgtools::open(std::path::Path::new(path))?;
        let facts = own.then(|| Facts { seconds: 0.0, width: picture.width(), height: picture.height() });
        (picture, facts)
    };
    // Never bigger than the picture itself; shrunk with a good filter.
    let t = if full.width() <= side && full.height() <= side {
        full
    } else {
        // (One core for each: more of them are made at once.)
        crate::shrink::within_on(1, &full, side, image::imageops::FilterType::Lanczos3)
    };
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

/// A thread that makes the small pictures asked for, one after the other. Videos have one of their own:
/// they're slow to read, and one at a time takes little memory.
fn maker(name: String, video: bool, asked: Arc<Waiting>, done: Sender<Made>, wake: Wake) {
    std::thread::Builder::new()
        .name(name)
        .spawn(move || {
            while let Some((key, number)) = asked.next(video) {
                let (side, path) = (key.0, key.1.as_str());
                let file = || cache_file(path, side);
                let before = file();
                // (A file that breaks the reader has no picture. The next one gets its turn.)
                let made = crate::faults::caught(Code::Background, || make(path, side)).unwrap_or(Err("its reader stopped".into())).map(|t| (Pic::new(&t), before.as_deref().and_then(kept_facts)));
                let made = (file() == before).then_some(made);
                if made.is_none() {
                    // (One that is still being written is asked for again and again.)
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                let _ = done.send(Made { key, number, made });
                wake.wake();
            }
        })
        .ok();
}

fn cache_dir() -> std::path::PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join("sharecrab-test-thumbnails");
    }
    crate::folders::data_dir().join(FOLDER)
}

/// Delete those on the disk that aren't of one of these files as it is now.
pub fn keep_only(paths: &[String]) {
    crate::keptthumbs::keep_only(&cache_dir(), paths);
}

/// Delete those of a file that was there with this size and changed time, or else as it is now. False: it is
/// gone, so nobody knows which they are.
pub fn forget_kept(path: &str, was: Option<(u64, std::time::SystemTime)>) -> bool {
    let now = || std::fs::metadata(path).and_then(|m| Ok((m.len(), m.modified()?))).ok();
    let Some((size, changed)) = was.or_else(now) else { return false };
    crate::keptthumbs::forget_kept(&cache_dir(), path, size, changed);
    true
}

/// Named after the file's path, size and time, so a changed file gets a new small picture.
fn cache_file(path: &str, side: u32) -> Option<std::path::PathBuf> {
    Some(cache_dir().join(name_of(path, &std::fs::metadata(path).ok()?, side)?))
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
        let (done, rx) = channel();
        let asked = Arc::new(Waiting::default());
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 4);
        for n in 0..workers {
            maker(format!("thumbnails-{n}"), false, asked.clone(), done.clone(), wake.clone());
        }
        maker("video-thumbnails".into(), true, asked.clone(), done, wake);
        Thumbs { map: HashMap::new(), sharp: false, pixels: 0, turn: 0, facts: HashMap::new(), asked, rx }
    }

    /// The window is drawn again: what it asks for from now on is on the screen.
    pub fn begin(&mut self) {
        self.turn += 1;
        self.asked.change(Queue::begin);
    }

    /// A video's length and size, or an iPhone photo's size, once its small picture is there.
    pub fn facts(&self, path: &str) -> Option<Facts> {
        self.facts.get(path).copied()
    }

    /// Take in the ones made since the last time. Not `shown`: nobody looks, they're let go again.
    pub fn poll(&mut self, shown: bool, cx: &mut gpui::App) {
        while let Ok(Made { key, number, made }) = self.rx.try_recv() {
            let wanted = self.asked.change(|q| q.done(&key, number));
            let Some(made) = made.filter(|_| wanted && shown) else { continue };
            let t = match made {
                Ok((pic, facts)) => {
                    if let Some(facts) = facts {
                        self.facts.insert(key.1.clone(), facts);
                    }
                    self.pixels += pixels(&pic);
                    Thumb::Ready(pic)
                }
                Err(why) => Thumb::Failed(why),
            };
            self.map.insert(key, (t, self.turn));
            self.make_room(cx);
        }
    }

    /// Those not shown for the longest time go first, and none that is on the screen.
    fn make_room(&mut self, cx: &mut gpui::App) {
        while self.pixels > MAX_PIXELS {
            let gone = self.map.iter().filter(|(_, (t, seen))| matches!(t, Thumb::Ready(_)) && *seen < self.turn);
            let Some(gone) = gone.min_by_key(|(_, (_, seen))| *seen).map(|(key, _)| key.clone()) else { return };
            self.drop_one(&gone, cx);
        }
    }

    fn drop_one(&mut self, key: &Key, cx: &mut gpui::App) {
        if let Some((Thumb::Ready(old), _)) = self.map.remove(key) {
            self.pixels = self.pixels.saturating_sub(pixels(&old));
            old.free(cx);
        }
    }

    /// The small picture for a file shown `shown` pixels wide. With sharp pictures on, one at least
    /// that big is made; meanwhile a smaller one already there stands in.
    pub fn get(&mut self, path: &str, shown: f32) -> Option<&Thumb> {
        let side = if self.sharp { SIZES.into_iter().find(|s| *s as f32 >= shown).unwrap_or(SIZES[3]) } else { MAX_SIDE };
        let mut key = (side, path.to_string());
        if !self.map.contains_key(&key) {
            if self.asked.change(|q| q.ask(&key, videothumb::is_video(path.as_ref()))) {
                self.asked.more.notify_all();
            }
            key.0 = SIZES.into_iter().rev().find(|s| self.map.contains_key(&(*s, path.to_string())))?;
        }
        let (thumb, seen) = self.map.get_mut(&key)?;
        *seen = self.turn;
        Some(thumb)
    }

    /// The small picture of a file that is shown already.
    pub fn shown(&self, path: &str) -> Option<&Pic> {
        SIZES.iter().find_map(|side| match &self.map.get(&(*side, path.to_string()))?.0 {
            Thumb::Ready(pic) => Some(pic),
            Thumb::Failed(_) => None,
        })
    }

    /// Let go of all of them. They're read again from the disk when they're shown.
    pub fn clear(&mut self, cx: &mut gpui::App) {
        self.asked.change(Queue::stop);
        for (_, (t, _)) in self.map.drain() {
            if let Thumb::Ready(pic) = t {
                pic.free(cx);
            }
        }
        self.pixels = 0;
    }

    /// The person may have installed what was missing for these.
    pub fn try_photos_again(&mut self) {
        let again = |t: &Thumb| matches!(t, Thumb::Failed(why) if crate::os::photos::needs_a_part(why));
        self.map.retain(|_, (t, _)| !again(t));
    }

    /// The file changed or goes: what was made of it before isn't shown any more, nor what is being made now.
    pub fn forget(&mut self, path: &str, cx: &mut gpui::App) {
        self.facts.remove(path);
        self.asked.change(|q| q.forget(path));
        for s in SIZES {
            self.drop_one(&(s, path.to_string()), cx);
        }
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        // (Under the lock: no thread is between its look and its wait.)
        self.asked.change(|_| self.asked.ended.store(true, Relaxed));
        self.asked.more.notify_all();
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
        let one = super::cache_file(&small, 420).unwrap();
        super::make(&small, 420).unwrap();
        super::make(&small, 1280).unwrap();
        assert!(super::forget_kept(&small, None));
        assert!(!one.exists() && !super::cache_file(&small, 1280).unwrap().exists() && super::cache_file(&path, 420).unwrap().exists());
        std::fs::remove_file(&p).unwrap();
        assert!(!super::forget_kept(&path, None));
        super::keep_only(&[path]);
        assert!(kept() == 1 && other.is_file());
        let _ = std::fs::remove_dir_all(super::cache_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
