//! Any picture of a video, from a decoder that stays open. `Frames` answers on the thread that asks;
//! `Follower` does it on a thread of its own, for a wanted time that keeps changing.

use crate::icons::Room;
use crate::mf;
use std::path::PathBuf;
use std::sync::mpsc;

/// How long a decoder that nobody asks for pictures stays open while a video stands still. A large video's
/// takes hundreds of megabytes, and opening it again a fifth of a second.
pub const STAYS: std::time::Duration = std::time::Duration::from_secs(2);
/// Read on rather than jump when the wanted picture is this near (100 ns): a jump starts at a key
/// picture, which lies some way back.
const NEAR: i64 = 20_000_000;
/// Times are rounded: a picture within 1 ms of the wanted time counts as on it.
const SAME: i64 = 10_000;

pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// Solid B,G,R,X rows.
    pub bgra: Vec<u8>,
    /// Where it starts in the video, in seconds.
    pub time: f64,
    /// The size of the video's pictures in the file.
    pub whole: (u32, u32),
}

pub struct Frames {
    /// The picture read last, with its time. (Before the decoder, which gives its memory back once
    /// nothing uses it.)
    last: Option<(i64, mf::Still)>,
    /// The one before it, if it was read since the last jump.
    earlier: Option<(i64, mf::Still)>,
    video: mf::Stills,
    /// The time of the one before it, or where the reading started.
    before: i64,
    /// How it was opened: the file, whether with the graphics card, and for which size.
    opened: (PathBuf, bool, Room),
    /// (The last field: the decoder is gone by then.)
    _after: AfterUse,
}

/// Gives freed memory back to the system when it goes.
struct AfterUse;

impl Drop for AfterUse {
    fn drop(&mut self) {
        crate::os::pc::give_memory_back();
    }
}

#[derive(Debug, PartialEq)]
enum Way {
    Keep,
    Read,
    Jump,
}

/// How to get to the first picture at or after `want`, when the last two read start at `before` and
/// `last` (all in 100 ns).
fn way(before: i64, last: Option<i64>, want: i64) -> Way {
    match last {
        Some(last) if before < want - SAME && last >= want - SAME => Way::Keep,
        Some(last) if last < want - SAME && want - last <= NEAR => Way::Read,
        // (Just opened, it stands at the start: some files can't jump.)
        None if before == i64::MIN && want <= SAME => Way::Read,
        _ => Way::Jump,
    }
}

impl Frames {
    /// Pictures no larger than `room`, where the graphics card can make them so.
    pub fn open(path: &std::path::Path, room: &Room) -> Result<Frames, String> {
        Self::on(path, true, room)
    }

    /// For a picture or two: without the graphics card, which takes longer to get ready and more memory.
    pub fn plain(path: &std::path::Path) -> Result<Frames, String> {
        Self::on(path, false, &Room::default())
    }

    fn on(path: &std::path::Path, card: bool, room: &Room) -> Result<Frames, String> {
        Ok(Frames { video: mf::Stills::open(path, card, room)?, last: None, earlier: None, before: i64::MIN, opened: (path.into(), card, room.clone()), _after: AfterUse })
    }

    /// The picture that is on the screen at `at` seconds, as a player that jumps there shows it: a video can
    /// stand still for long. (Before its first one, that one.)
    pub fn at(&mut self, at: f64) -> Result<Picture, String> {
        self.at_while(at, || true)
    }

    /// The same as long as `wanted`: a file without an index can take long.
    pub fn at_while(&mut self, at: f64, wanted: impl FnMut() -> bool) -> Result<Picture, String> {
        let want = (at.max(0.0) * 1e7) as i64;
        self.find(want, wanted)?;
        self.made(self.last.as_ref().filter(|l| l.0 <= want + SAME).or(self.earlier.as_ref()).or(self.last.as_ref()))
    }

    fn made(&self, picture: Option<&(i64, mf::Still)>) -> Result<Picture, String> {
        let (time, still) = picture.ok_or("Past the end of the video")?;
        let (width, height, bgra) = self.video.picture(still)?;
        Ok(Picture { width, height, bgra, time: *time as f64 / 1e7, whole: self.video.whole_size() })
    }

    /// Reads up to the first picture at or after `want` (100 ns).
    fn find(&mut self, want: i64, mut wanted: impl FnMut() -> bool) -> Result<(), String> {
        match way(self.before, self.last.as_ref().map(|l| l.0), want) {
            Way::Keep => {}
            how => {
                let mut jumped = how == Way::Jump && self.video.jump(want).is_ok();
                // (A file without an index can only be read on, or again from its beginning.)
                if how == Way::Jump && !jumped && self.last.as_ref().is_none_or(|l| l.0 >= want - SAME) {
                    (self.last, self.earlier) = (None, None);
                    let (path, card, room) = &self.opened;
                    // (It may stand anywhere, unless it opens again.)
                    self.before = i64::MIN + 1;
                    self.video = mf::Stills::open(path, *card, room)?;
                    self.before = i64::MIN;
                    self.video.jump(want)?;
                    jumped = true;
                }
                if jumped {
                    (self.last, self.earlier) = (None, None);
                    // (At the start there's nothing earlier to have missed.)
                    self.before = if want <= SAME { i64::MIN } else { want - SAME - 1 };
                }
                while let Some((sample, time)) = self.video.read()? {
                    if let Some(earlier) = self.last.replace((time, sample)) {
                        self.before = earlier.0;
                        self.earlier = Some(earlier);
                    }
                    if time >= want - SAME {
                        break;
                    }
                    if !wanted() {
                        return Err("no longer wanted".into());
                    }
                }
            }
        }
        Ok(())
    }
}

/// For `at_while`: until something newer is `asked` for, which is then `next`, or nobody asks any more. What
/// takes less than half a second is made in any case, so that some are shown while the times keep changing.
pub fn still<'a, T>(asked: &'a mpsc::Receiver<T>, next: &'a mut Option<T>) -> impl FnMut() -> bool + 'a {
    let since = std::time::Instant::now();
    move || {
        since.elapsed().as_millis() < 500
            || match asked.try_recv() {
                Ok(newer) => {
                    *next = Some(newer);
                    false
                }
                Err(why) => why == mpsc::TryRecvError::Empty,
            }
    }
}

/// Pictures for a time that keeps changing, as while a timeline is dragged: the newest wanted one is
/// made, and those overtaken meanwhile are left out. Dropping it ends its thread and frees the decoder.
pub struct Follower {
    wanted: mpsc::Sender<f64>,
    made: mpsc::Receiver<(f64, Option<Picture>)>,
    /// The time asked for last, and whether it's been answered.
    asked: std::cell::Cell<Option<f64>>,
    /// The video can't be read this way.
    gone: std::cell::Cell<bool>,
}

impl Follower {
    pub fn start(path: PathBuf, room: &Room) -> Follower {
        let (wanted, asked) = mpsc::channel::<f64>();
        let (give, made) = mpsc::channel();
        let (w, h) = room.get();
        std::thread::spawn(move || {
            let Ok(mut frames) = Frames::open(&path, &Room::of(w as f32, h as f32)) else { return };
            let mut next = None;
            while let Some(mut at) = next.take().or_else(|| asked.recv().ok()) {
                while let Ok(newer) = asked.try_recv() {
                    at = newer;
                }
                let made = frames.at_while(at, still(&asked, &mut next)).ok();
                if next.is_none() && give.send((at, made)).is_err() {
                    break;
                }
            }
        });
        Follower { wanted, made, asked: Default::default(), gone: Default::default() }
    }

    pub fn want(&self, at: f64) {
        self.asked.set(Some(at));
        let _ = self.wanted.send(at);
    }

    /// The newest picture made since the last call.
    pub fn newest(&self) -> Option<Picture> {
        let mut newest = None;
        loop {
            match self.made.try_recv() {
                Ok((at, picture)) => {
                    if self.asked.get() == Some(at) {
                        self.asked.set(None);
                    }
                    newest = picture.or(newest);
                }
                Err(e) => {
                    self.gone.set(e == mpsc::TryRecvError::Disconnected);
                    return newest;
                }
            }
        }
    }

    /// The picture asked for last is still to come.
    pub fn waits(&self) -> bool {
        self.asked.get().is_some() && !self.gone.get()
    }

    /// The video can't be read this way: no pictures will come.
    pub fn gone(&self) -> bool {
        self.gone.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_on_when_near_and_jumps_when_not() {
        assert_eq!(way(i64::MIN, None, 0), Way::Read);
        assert_eq!(way(i64::MIN, None, 20_000_000), Way::Jump);
        assert_eq!(way(i64::MIN, Some(0), 0), Way::Keep);
        // Between two pictures: the later one is the answer, and still is.
        assert_eq!(way(0, Some(333_333), 100_000), Way::Keep);
        assert_eq!(way(0, Some(333_333), 333_333), Way::Keep);
        assert_eq!(way(0, Some(333_333), 0), Way::Jump);
        assert_eq!(way(0, Some(333_333), 666_666), Way::Read);
        assert_eq!(way(0, Some(333_333), 40_000_000), Way::Jump);
    }

    #[test]
    fn a_follower_gives_the_newest_picture_or_says_it_cannot() {
        let none = Follower::start(std::env::temp_dir().join("sharecrab-no-such-video.mp4"), &Room::default());
        none.want(0.0);
        for _ in 0..500 {
            none.newest();
            if none.gone() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(none.gone() && !none.waits());
    }

    /// Ten seconds of pictures that each have their own brightness: any of them is found, forwards
    /// and backwards.
    #[test]
    fn any_picture_is_found() {
        let _s = mf::Session::start().unwrap();
        let file = std::env::temp_dir().join(format!("sharecrab-frames-{}.mp4", crate::naming::random_u64()));
        let writer = mf::Writer::new(&file, 320, 180, 30, 2000, 0).unwrap();
        let shade = |n: i64| 20 + (n % 40 * 5) as u8;
        for n in 0..300i64 {
            writer.write(&[shade(n), shade(n), shade(n), 255].repeat(320 * 180), n * 333_333, 333_333).unwrap();
        }
        writer.finish().unwrap();
        let mut frames = Frames::open(&file, &Room::of(160.0, 90.0)).unwrap();
        for n in [0i64, 1, 2, 90, 91, 45, 299, 7, 150, 210] {
            let picture = frames.at(n as f64 * 0.0333333).unwrap();
            assert!((picture.time - n as f64 * 0.0333333).abs() < 0.002, "{n}: {}", picture.time);
            assert!(picture.bgra[0].abs_diff(shade(n)) <= 6, "{n}: {} is not {}", picture.bgra[0], shade(n));
        }
        // Between two pictures the earlier one is on the screen, after a jump and when reading on.
        for (at, is) in [(5.01, 150), (5.05, 151), (1.02, 30)] {
            let time = frames.at(at).unwrap().time;
            assert!((time - is as f64 * 0.0333333).abs() < 0.002, "{at}: {time}");
        }
        // After the end: the last one.
        assert!((frames.at(60.0).unwrap().time - 299.0 * 0.0333333).abs() < 0.002);
        assert!(frames.at(3.0).is_ok());
        drop(frames);
        let _ = std::fs::remove_file(file);
    }

    /// The decoder gave no answer at the beginning, and then the file couldn't be opened for a moment.
    #[test]
    fn a_video_that_did_not_open_again_starts_at_the_right_place() {
        use crate::testvideos::*;
        let _s = mf::Session::start().unwrap();
        let file = temp("opened-again");
        let looks: Vec<Look> = (0..90).map(|_| Look { colours: &[[60, 160, 80]], ..HD }).collect();
        exact_pictures(&file, 320, 240, PLAIN, &looks);
        // (Without an index no used one can jump.)
        let mkv = as_mkv(&file, &[]);
        let mut frames = Frames::plain(&mkv).unwrap();
        frames.at(2.5).unwrap();
        (frames.last, frames.earlier, frames.before) = (None, None, i64::MIN);
        let missing = std::mem::replace(&mut frames.opened.0, mkv.with_extension("missing"));
        assert!(frames.at(2.0).is_err());
        frames.opened.0 = missing;
        assert!(frames.at(0.0).unwrap().time < 0.01);
        drop(frames);
        [file, mkv].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }
}
