//! Small pictures along a video: made in the background for the times asked for, and only those are
//! kept. It knows nothing about what draws them.

use crate::frames::{still, Frames, STAYS};
use crate::icons::Room;
use gpui::RenderImage;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};

/// Times are told apart to the millisecond.
fn key(t: f64) -> i64 {
    (t * 1000.).round() as i64
}

pub struct Strip {
    ask: mpsc::Sender<Vec<i64>>,
    made: mpsc::Receiver<(i64, Option<Arc<RenderImage>>)>,
    /// The pictures there are; `None`: there's none to be had there.
    kept: HashMap<i64, Option<Arc<RenderImage>>>,
    wanted: Vec<i64>,
    gone: bool,
}

impl Strip {
    /// Pictures `height` pixels high.
    pub fn start(path: PathBuf, height: u32) -> Strip {
        let (ask, asked) = mpsc::channel::<Vec<i64>>();
        let (give, made) = mpsc::channel();
        std::thread::spawn(move || {
            let mut open: Option<Frames> = None;
            let mut list: Vec<i64> = Vec::new();
            let mut newest = None;
            loop {
                let next = match &open {
                    _ if newest.is_some() => newest.take(),
                    _ if !list.is_empty() => asked.try_recv().ok(),
                    None => asked.recv().ok(),
                    Some(_) => match asked.recv_timeout(STAYS) {
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            open = None;
                            continue;
                        }
                        next => next.ok(),
                    },
                };
                if let Some(newer) = next {
                    // (The newest list is the one that counts. The last one is made first, as it's popped.)
                    list = asked.try_iter().last().unwrap_or(newer);
                    list.reverse();
                } else if list.is_empty() {
                    break;
                }
                let Some(t) = list.pop() else { continue };
                if open.is_none() {
                    open = Frames::open(&path, &Room::of(height as f32 * 8., height as f32)).ok();
                }
                let Some(frames) = &mut open else { return };
                let picture = frames.at_while(t as f64 / 1000., still(&asked, &mut newest)).ok().and_then(|p| small(p, height));
                if newest.is_none() && give.send((t, picture)).is_err() {
                    break;
                }
            }
        });
        Strip { ask, made, kept: HashMap::new(), wanted: Vec::new(), gone: false }
    }

    /// The times pictures are wanted for now, in seconds. Those no longer wanted are given back, to
    /// be taken off the graphics card.
    pub fn want(&mut self, times: &[f64]) -> Vec<Arc<RenderImage>> {
        let wanted: Vec<i64> = times.iter().map(|&t| key(t)).collect();
        if wanted == self.wanted {
            return Vec::new();
        }
        self.wanted = wanted;
        let mut old = Vec::new();
        let wanted = &self.wanted;
        self.kept.retain(|t, picture| {
            let stays = wanted.contains(t);
            if !stays {
                old.extend(picture.take());
            }
            stays
        });
        let missing: Vec<i64> = self.wanted.iter().copied().filter(|t| !self.kept.contains_key(t)).collect();
        // (Also when there is none: what is still being made isn't wanted any more.)
        let _ = self.ask.send(missing);
        old
    }

    /// Take in what has been made.
    pub fn collect(&mut self) {
        loop {
            match self.made.try_recv() {
                // (One made for a view that's gone by now was never drawn: it just goes.)
                Ok((t, picture)) if self.wanted.contains(&t) => {
                    // (Made twice when the view changed meanwhile. The first one is on the graphics card already.)
                    self.kept.entry(t).or_insert(picture);
                }
                Ok(_) => {}
                Err(e) => {
                    self.gone = e == mpsc::TryRecvError::Disconnected;
                    return;
                }
            }
        }
    }

    /// Whether some are still to come.
    pub fn waits(&self) -> bool {
        !self.gone && self.wanted.iter().any(|t| !self.kept.contains_key(t))
    }

    pub fn get(&self, t: f64) -> Option<&Arc<RenderImage>> {
        self.kept.get(&key(t))?.as_ref()
    }

    /// All there are, to be taken off the graphics card when the strip goes.
    pub fn all(&mut self) -> Vec<Arc<RenderImage>> {
        self.wanted.clear();
        self.kept.drain().filter_map(|(_, p)| p).collect()
    }
}

fn small(p: crate::frames::Picture, height: u32) -> Option<Arc<RenderImage>> {
    let mut pixels = image::RgbaImage::from_raw(p.width, p.height, p.bgra)?;
    if p.height > height {
        let width = (u64::from(p.width) * u64::from(height) / u64::from(p.height)).max(1) as u32;
        pixels = image::imageops::thumbnail(&pixels, width, height);
    }
    Some(crate::icons::frames_to_show(vec![image::Frame::new(pixels)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture that comes a second time doesn't take the place of the one that is on the graphics card.
    #[test]
    fn the_first_picture_stays() {
        let ((ask, _asked), (give, made)) = (mpsc::channel(), mpsc::channel());
        let mut strip = Strip { ask, made, kept: HashMap::new(), wanted: vec![1000], gone: false };
        let picture = || Some(crate::icons::frames_to_show(vec![image::Frame::new(image::RgbaImage::new(2, 2))]));
        let first = picture();
        give.send((1000, first.clone())).unwrap();
        give.send((1000, picture())).unwrap();
        strip.collect();
        assert!(Arc::ptr_eq(strip.kept[&1000].as_ref().unwrap(), first.as_ref().unwrap()));
    }

    #[test]
    fn only_what_is_wanted_is_kept() {
        let _s = crate::mf::Session::start().unwrap();
        let file = std::env::temp_dir().join(format!("sharecrab-strip-{}.mp4", crate::naming::random_u64()));
        let writer = crate::mf::Writer::new(&file, 320, 180, 30, 1000, 0).unwrap();
        for n in 0..90i64 {
            writer.write(&[40, 90, 200, 255].repeat(320 * 180), n * 333_333, 333_333).unwrap();
        }
        writer.finish().unwrap();
        let mut strip = Strip::start(file.clone(), 45);
        let wait = |strip: &mut Strip| {
            for _ in 0..3000 {
                strip.collect();
                if !strip.waits() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(!strip.waits());
        };
        assert!(strip.want(&[0., 1., 2.]).is_empty());
        wait(&mut strip);
        let size = strip.get(1.).expect("a picture").size(0);
        assert_eq!((size.width.0, size.height.0), (80, 45));
        assert_eq!(strip.want(&[1., 1.5]).len(), 2);
        wait(&mut strip);
        assert!(strip.get(0.).is_none() && strip.get(1.).is_some() && strip.get(1.5).is_some());
        // The decoder closes when nothing is asked of it for a while, and is there again when it is.
        std::thread::sleep(STAYS + std::time::Duration::from_millis(300));
        assert!(strip.want(&[0., 1., 1.5, 2.5]).is_empty());
        wait(&mut strip);
        assert!(strip.get(0.).is_some() && strip.get(2.5).is_some());
        assert_eq!(strip.all().len(), 4);
        let _ = std::fs::remove_file(file);
    }
}
