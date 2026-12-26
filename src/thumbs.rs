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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar};
use std::time::SystemTime;

pub enum Thumb {
    Ready(Pic),
    /// Why there is none.
    Failed(String),
}

pub struct Thumbs {
    map: HashMap<Key, Held>,
    /// Keep them as big as they're shown (the setting).
    pub sharp: bool,
    pixels: usize,
    turn: u64,
    /// Of the videos and iPhone photos whose picture was made or read.
    facts: HashMap<String, Facts>,
    asked: Arc<Waiting>,
    rx: Receiver<Made>,
}

/// A file's size and changed time.
pub type Stamp = (u64, SystemTime);

pub fn stamp(path: &str) -> Option<Stamp> {
    std::fs::metadata(path).and_then(|m| Ok((m.len(), m.modified()?))).ok()
}

struct Held {
    thumb: Thumb,
    /// The drawing of the window that showed it last.
    seen: u64,
    /// The file as it was read.
    was: Option<Stamp>,
}

/// A small picture as a thread made it, with its number in the queue.
struct Made {
    key: Key,
    number: u64,
    was: Option<Stamp>,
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
/// The most bytes that the small pictures take on the disk; the oldest go first.
const MOST_ON_DISK: u64 = 256 << 20;
/// After so many new ones it's looked at again.
const LOOK_AFTER: u64 = 8 << 20;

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
    // Never bigger than the picture itself; shrunk with a good filter.
    let (t, facts) = if video {
        let (picture, facts) = videothumb::read(path.as_ref()).ok_or("This video can't be read")?;
        (crate::picturefiles::shrunk(picture, side), Some(facts))
    } else {
        let (picture, (width, height)) = crate::picturefiles::small(path.as_ref(), side)?;
        (picture, own.then_some(Facts { seconds: 0.0, width, height }))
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
                let was = stamp(path);
                let before = cache_file(path, side);
                // (A file that breaks the reader has no picture. The next one gets its turn.)
                let made = crate::faults::caught(Code::Background, || make(path, side)).unwrap_or(Err("its reader stopped".into())).map(|t| (Pic::for_the_card(&t), before.as_deref().and_then(kept_facts)));
                let made = (stamp(path) == was).then_some(made);
                if made.is_none() {
                    // (One that is still being written is asked for again and again.)
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                let _ = done.send(Made { key, number, was, made });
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
pub fn forget_kept(path: &str, was: Option<Stamp>) -> bool {
    let Some((size, changed)) = was.or_else(|| stamp(path)) else { return false };
    crate::keptthumbs::forget_kept(&cache_dir(), path, size, changed);
    true
}

/// Those of these files that are another one now than when they were read, as they were then. (One that is gone
/// isn't among them.)
pub fn changed(mut held: Vec<(String, Option<Stamp>)>) -> Vec<(String, Option<Stamp>)> {
    held.retain(|(path, was)| stamp(path).is_some_and(|now| Some(now) != *was));
    held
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
    // (Looked at with the first one, and then now and then.)
    static WRITTEN: AtomicU64 = AtomicU64::new(LOOK_AFTER);
    if WRITTEN.fetch_add(buf.len() as u64, Relaxed) >= LOOK_AFTER {
        WRITTEN.store(0, Relaxed);
        crate::keptthumbs::make_room(&dir, MOST_ON_DISK);
    }
    Ok(())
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
        while let Ok(Made { key, number, was, made }) = self.rx.try_recv() {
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
            // (It can take the place of a lost one.)
            self.drop_one(&key, cx);
            self.map.insert(key, Held { thumb: t, seen: self.turn, was });
            self.make_room(cx);
        }
    }

    /// Those not shown for the longest time go first, and none that is on the screen.
    fn make_room(&mut self, cx: &mut gpui::App) {
        while self.pixels > MAX_PIXELS {
            let gone = self.map.iter().filter(|(_, h)| matches!(h.thumb, Thumb::Ready(_)) && h.seen < self.turn);
            let Some(gone) = gone.min_by_key(|(_, h)| h.seen).map(|(key, _)| key.clone()) else { return };
            self.drop_one(&gone, cx);
        }
    }

    fn drop_one(&mut self, key: &Key, cx: &mut gpui::App) {
        if let Some(Held { thumb: Thumb::Ready(old), .. }) = self.map.remove(key) {
            self.pixels = self.pixels.saturating_sub(pixels(&old));
            old.free(cx);
        }
    }

    /// The small picture for a file shown `shown` pixels wide. With sharp pictures on, one at least
    /// that big is made; meanwhile a smaller one already there stands in.
    pub fn get(&mut self, path: &str, shown: f32) -> Option<&Thumb> {
        let side = if self.sharp { SIZES.into_iter().find(|s| *s as f32 >= shown).unwrap_or(SIZES[3]) } else { MAX_SIDE };
        let mut key = (side, path.to_string());
        let there = self.map.get(&key).map(|h| &h.thumb);
        // One that the graphics card has no more is read again. Its smallest copy stands in.
        if there.is_none_or(|t| matches!(t, Thumb::Ready(pic) if pic.is_lost())) {
            let is_there = there.is_some();
            if self.asked.change(|q| q.ask(&key, videothumb::is_video(path.as_ref()))) {
                self.asked.more.notify_all();
            }
            if !is_there {
                key.0 = SIZES.into_iter().rev().find(|s| self.map.contains_key(&(*s, path.to_string())))?;
            }
        }
        let held = self.map.get_mut(&key)?;
        held.seen = self.turn;
        Some(&held.thumb)
    }

    /// Of which files there are some, each as it was read. `on_screen`: only those of the last drawing.
    pub fn held(&self, on_screen: bool) -> Vec<(String, Option<Stamp>)> {
        self.map.iter().filter(|(_, h)| !on_screen || h.seen == self.turn).map(|((_, path), h)| (path.clone(), h.was)).collect()
    }

    /// Sharecrab made this file smaller, and the picture in it is the same.
    pub fn shrunk(&mut self, path: &str, was: Stamp, bytes: u64) {
        for side in SIZES {
            if let Some(held) = self.map.get_mut(&(side, path.to_string())).filter(|h| h.was == Some(was)) {
                held.was = Some((bytes, was.1));
            }
        }
    }

    /// Whether one is held of this file as it was.
    pub fn is_of(&self, path: &str, was: &Option<Stamp>) -> bool {
        SIZES.iter().any(|s| self.map.get(&(*s, path.to_string())).is_some_and(|h| h.was == *was))
    }

    /// The small picture of a file that is shown already.
    pub fn shown(&self, path: &str) -> Option<&Pic> {
        SIZES.iter().find_map(|side| match &self.map.get(&(*side, path.to_string()))?.thumb {
            Thumb::Ready(pic) => Some(pic),
            Thumb::Failed(_) => None,
        })
    }

    /// Let go of all of them. They're read again from the disk when they're shown.
    pub fn clear(&mut self, cx: &mut gpui::App) {
        self.asked.change(Queue::stop);
        for (_, h) in self.map.drain() {
            if let Thumb::Ready(pic) = h.thumb {
                pic.free(cx);
            }
        }
        self.pixels = 0;
    }

    /// The person may have installed what was missing for these.
    pub fn try_photos_again(&mut self) {
        let again = |t: &Thumb| matches!(t, Thumb::Failed(why) if crate::os::photos::needs_a_part(why));
        self.map.retain(|_, h| !again(&h.thumb));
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
    use super::*;

    /// Another program saves over a picture: what was made of it before is told from the file as it is now.
    #[test]
    fn a_picture_saved_over_is_found() {
        let dir = std::env::temp_dir().join(format!("sharecrab-over-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let [same, over, gone] = ["same.png", "over.png", "gone.png"].map(|n| dir.join(n).to_string_lossy().into_owned());
        let mut thumbs = Thumbs::new(Wake::default());
        for (n, path) in [&same, &over, &gone].into_iter().enumerate() {
            std::fs::write(path, "before").unwrap();
            thumbs.map.insert((420, path.clone()), Held { thumb: Thumb::Failed(String::new()), seen: n as u64, was: stamp(path) });
        }
        assert!(changed(thumbs.held(false)).is_empty());
        let was = stamp(&over);
        std::fs::write(&over, "another one").unwrap();
        std::fs::remove_file(&gone).unwrap();
        assert_eq!(changed(thumbs.held(false)), [(over.clone(), was)]);
        // Only those on the screen are asked about again and again.
        thumbs.turn = 1;
        assert_eq!(thumbs.held(true), [(over, was)]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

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
