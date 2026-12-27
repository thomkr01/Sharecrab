//! Reads the viewer's pictures: the one that's asked for, then the ones beside it, so that they're there
//! before the arrow key.

use super::files::{beside, plays};
use super::{Media, Viewer};
use crate::faults::{self, Code};
use crate::icons::Fitted;
use crate::picturefiles::{reading, Stop};
use gpui::{Context, Window};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How long pictures nobody asked for are kept after the last step.
const KEPT: Duration = Duration::from_secs(5);

/// The most that the likeliest next picture may take, unpacked: a photo of 64 megapixels.
const NEXT: u64 = 256 << 20;
/// The one on the other side is only kept when both take no more than this: two pictures as large as a 4K screen.
const BOTH: u64 = 64 << 20;

/// A file's size and time: another one is another picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stamp(u64, SystemTime);

impl Stamp {
    fn of(path: &Path) -> Option<Stamp> {
        let file = std::fs::metadata(path).ok()?;
        Some(Stamp(file.len(), file.modified().ok()?))
    }
}

/// The picture that's being read. One at a time: stepping fast doesn't pile up work.
struct Now {
    path: PathBuf,
    /// None: it was stopped.
    stop: Option<Stop>,
}

/// The pictures beside the shown one.
#[derive(Default)]
struct Kept {
    /// Which ones to have, the likelier first.
    wanted: Vec<PathBuf>,
    /// None: it can't be read, or takes too much room.
    there: Vec<(PathBuf, Option<(Stamp, Fitted)>)>,
}

impl Kept {
    /// Let go of all others.
    fn want(&mut self, wanted: Vec<PathBuf>) {
        self.there.retain(|(path, _)| wanted.contains(path));
        self.wanted = wanted;
        self.fit();
    }

    /// The next one to read, and how many bytes it may take.
    fn next(&self) -> Option<(&PathBuf, u64)> {
        let missing = |path: &&PathBuf| self.there.iter().all(|(there, _)| there != *path);
        self.wanted.iter().filter(missing).map(|path| (path, self.room(path))).find(|(_, room)| *room > 0)
    }

    /// How much there is for this one beside the likelier ones.
    fn room(&self, path: &Path) -> u64 {
        let likelier = self.wanted.iter().take_while(|w| *w != path);
        let taken = likelier.filter_map(|w| self.there.iter().find(|(there, _)| there == w)?.1.as_ref()).map(|(_, p)| p.bytes()).sum();
        if self.wanted.first().is_some_and(|w| w == path) { NEXT } else { BOTH.saturating_sub(taken) }
    }

    fn put(&mut self, path: PathBuf, picture: Option<(Stamp, Fitted)>) {
        self.there.retain(|(there, _)| *there != path);
        self.there.push((path, picture));
        self.fit();
    }

    /// One that there's no room for isn't kept.
    fn fit(&mut self) {
        for path in &self.wanted {
            let room = self.room(path);
            if let Some((_, picture)) = self.there.iter_mut().find(|(there, _)| there == path) {
                picture.take_if(|(_, p)| p.bytes() > room);
            }
        }
    }

    /// The picture, when the file is still as it was.
    fn take(&mut self, path: &Path, now: Option<Stamp>) -> Option<(Stamp, Fitted)> {
        let at = self.there.iter().position(|(there, _)| there == path)?;
        self.there.swap_remove(at).1.filter(|(stamp, _)| Some(*stamp) == now)
    }
}

#[derive(Default)]
pub(super) struct Pictures {
    /// The file chosen isn't the one that's still shown.
    pub waits: bool,
    now: Option<Now>,
    /// The shown one's file, as it was when it was read.
    shown: Option<(PathBuf, Stamp)>,
    kept: Kept,
    /// How often the chosen one was read again, as its file changed meanwhile.
    again: u8,
    /// The last step went back.
    pub back: bool,
    /// Lets go of what's kept when no step comes.
    rests: Option<gpui::Task<()>>,
}

impl Viewer {
    /// The chosen picture: at once when it was read ahead. True: it's shown.
    pub(super) fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let now = Stamp::of(&self.path);
        self.pictures.again = 0;
        // A step away and back before the other one was there.
        if self.pictures.shown.as_ref().is_some_and(|(path, stamp)| *path == self.path && Some(*stamp) == now) {
            self.pictures.waits = false;
            self.look_beside(window, cx);
            return true;
        }
        let picture = self.pictures.kept.take(&self.path, now);
        self.pictures.waits = picture.is_none();
        if let Some((stamp, picture)) = picture {
            self.chosen(Some(stamp), Media::Picture(picture), window, cx);
            return true;
        }
        self.read_on(window, cx);
        false
    }

    /// The chosen picture is there, or why it isn't.
    fn chosen(&mut self, stamp: Option<Stamp>, media: Media, window: &mut Window, cx: &mut Context<Self>) {
        self.pictures.waits = false;
        // The one before stays for a step back.
        let before = std::mem::replace(&mut self.pictures.shown, stamp.map(|s| (self.path.clone(), s)));
        if let (Some((path, stamp)), Media::Picture(old)) = (before, &self.media) {
            self.pictures.kept.want(vec![path.clone()]);
            self.pictures.kept.put(path, Some((stamp, old.clone())));
        }
        self.show(media);
        self.fitting = false;
        self.look_beside(window, cx);
        cx.notify();
    }

    fn look_beside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (path, back) = (self.path.clone(), self.pictures.back);
        let job = faults::background(cx.background_executor(), Code::Action, move || {
            let mut two = beside(&path).map_or(Vec::new(), Vec::from);
            if back {
                two.reverse();
            }
            two.dedup();
            // (Videos and GIFs play in a program of their own.)
            two.retain(|p| !plays(p));
            (path, two)
        });
        self.pictures.rests = Some(cx.spawn_in(window, async move |this, cx| {
            let Some((path, two)) = job.await else { return };
            let _ = this.update_in(cx, |view, window, cx| {
                if view.path == path {
                    view.pictures.kept.want(two);
                    view.read_on(window, cx);
                }
            });
            cx.background_executor().timer(KEPT).await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.pictures.kept = Kept::default();
                view.read_on(window, cx);
            });
        }));
    }

    /// Read the chosen picture, or else the next one to have. What is no longer wanted is stopped first.
    fn read_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ahead = !self.pictures.waits;
        let next = if ahead { self.pictures.kept.next().map(|(path, room)| (path.clone(), room)) } else { Some((self.path.clone(), 0)) };
        if let Some(now) = &mut self.pictures.now {
            if next.as_ref().map(|n| &n.0) != Some(&now.path) {
                now.stop = None;
            }
            return;
        }
        let Some((path, most)) = next else { return };
        let (stop, reading) = reading();
        self.pictures.now = Some(Now { path: path.clone(), stop: Some(stop) });
        let job = faults::background(cx.background_executor(), Code::Action, {
            let (path, here, room) = (path.clone(), self.here, self.room.clone());
            move || {
                let stamp = Stamp::of(&path);
                let picture = if ahead { reading.ahead(&path, most) } else { reading.picture(&path, here) }?;
                Ok((stamp.filter(|s| Some(*s) == Stamp::of(&path)), Fitted::new(picture, &room)))
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = job.await.unwrap_or_else(|| Err(faults::says(Code::Action)));
            let _ = this.update_in(cx, |view, window, cx| view.was_read(path, ahead, read, window, cx));
        })
        .detach();
    }

    fn was_read(&mut self, path: PathBuf, ahead: bool, read: Result<(Option<Stamp>, Fitted), String>, window: &mut Window, cx: &mut Context<Self>) {
        let stopped = self.pictures.now.take().is_none_or(|now| now.stop.is_none());
        match read {
            // Not one from before a change. (A file that changes all the time is shown all the same.)
            Ok((None, _)) if self.pictures.waits && self.path == path && self.pictures.again < 3 => self.pictures.again += 1,
            Ok((stamp, picture)) if self.pictures.waits && self.path == path => self.chosen(stamp, Media::Picture(picture), window, cx),
            // (One that was stopped, or is too large to be read ahead, is read again when it's chosen.)
            Err(why) if self.pictures.waits && self.path == path && !stopped && !ahead => self.chosen(None, Media::Note(why), window, cx),
            Ok((Some(stamp), picture)) if self.pictures.kept.wanted.contains(&path) => self.pictures.kept.put(path, Some((stamp, picture))),
            // (Not tried again and again.)
            _ if !stopped && self.pictures.kept.wanted.contains(&path) => self.pictures.kept.put(path, None),
            _ => {}
        }
        self.read_on(window, cx);
    }

    /// A video is chosen, or a file that is gone.
    pub(super) fn no_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pictures = Pictures { now: self.pictures.now.take(), back: self.pictures.back, ..Pictures::default() };
        self.read_on(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(megabytes: u32) -> Fitted {
        Fitted::plain(crate::icons::frames_to_show(vec![image::Frame::new(image::RgbaImage::new(512, 512 * megabytes))]))
    }

    fn stamp(n: u64) -> Stamp {
        Stamp(n, SystemTime::UNIX_EPOCH)
    }

    fn kept(wanted: [&str; 2]) -> Kept {
        Kept { wanted: wanted.map(PathBuf::from).into(), there: Vec::new() }
    }

    /// A picture that was changed since, as when something in it was hidden, isn't shown from before.
    #[test]
    fn a_changed_file_is_read_again() {
        let mut two = kept(["next", "before"]);
        for (now, there) in [(Some(stamp(1)), true), (Some(stamp(2)), false), (None, false)] {
            two.put("next".into(), Some((stamp(1), picture(1))));
            assert_eq!(two.take(Path::new("next"), now).is_some(), there);
            assert!(two.take(Path::new("next"), Some(stamp(1))).is_none(), "it's gone from here");
        }
        let file = std::env::temp_dir().join(format!("sharecrab-stamp-{}", crate::naming::random_u64()));
        std::fs::write(&file, "one").unwrap();
        let first = Stamp::of(&file);
        assert!(first.is_some() && first == Stamp::of(&file));
        std::fs::write(&file, "other").unwrap();
        assert_ne!(first, Stamp::of(&file));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(Stamp::of(&file), None);
    }

    /// The likelier one first, each read once. It may be a large photo; both together only take `BOTH`.
    #[test]
    fn no_more_is_kept_than_allowed() {
        let next = |two: &Kept| two.next().map(|(path, room)| (path.to_string_lossy().into_owned(), room >> 20));
        let mut two = kept(["next", "before"]);
        two.put("before".into(), Some((stamp(1), picture(40))));
        assert_eq!(next(&two), Some(("next".into(), 256)));
        two.put("next".into(), Some((stamp(1), picture(24))));
        assert_eq!(next(&two), None);
        assert!(two.there.iter().all(|(_, p)| p.is_some()), "just as much as allowed");
        two.put("next".into(), Some((stamp(1), picture(25))));
        assert!(next(&two).is_none() && two.take(Path::new("before"), Some(stamp(1))).is_none(), "and it isn't tried again");
        assert!(two.take(Path::new("next"), Some(stamp(1))).is_some());
        two.put("next".into(), None);
        two.want(vec!["after".into(), "next".into()]);
        assert_eq!((next(&two), two.there.len()), (Some(("after".into(), 256)), 1));
    }

    /// Of large photos only the likeliest is kept, and the other one isn't even read.
    #[test]
    fn one_large_photo_is_kept() {
        let mut two = kept(["next", "before"]);
        two.put("next".into(), Some((stamp(1), picture(200))));
        assert_eq!(two.next(), None);
        // A step on: what was shown is the one before now, and gives its room to the next one.
        two.want(vec!["shown".into()]);
        two.put("shown".into(), Some((stamp(1), picture(200))));
        two.want(vec!["next".into(), "shown".into()]);
        assert!(two.take(Path::new("shown"), Some(stamp(1))).is_none());
        two.put("next".into(), Some((stamp(1), picture(257))));
        assert!(two.take(Path::new("next"), Some(stamp(1))).is_none());
    }
}
