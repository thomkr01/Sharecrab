//! What is asked of the part that writes a video, and what it answers. The same on every system; the
//! writing itself is in `rec_native::mf`.

/// Which kind of video is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    /// H.264 (H.265 above 4096 pixels a side), MP4.
    H264,
    /// H.265 / HEVC, MP4.
    Hevc,
    /// AV1, MP4 (only with a graphics card that makes it).
    Av1,
    /// Windows Media Video 9 with Windows Media Audio, WMV.
    #[cfg(windows)]
    Wmv,
    /// VP9 with Opus, WebM: what's recorded where H.264 can't be.
    #[cfg(target_os = "linux")]
    Vp9,
}

/// This program makes no H.264: it records WebM. (A build for Linux without the feature `h264`.)
pub const WEBM_ONLY: bool = cfg!(all(target_os = "linux", not(feature = "h264")));

/// How the names of recordings end.
pub const RECORDED: &str = by_kind("mp4", "webm");

/// The one of two texts that fits what this program records.
pub const fn by_kind(mp4: &'static str, webm: &'static str) -> &'static str {
    if WEBM_ONLY { webm } else { mp4 }
}

/// H.264 ends at 4096 pixels a side; bigger recordings are H.265.
pub fn too_big_for_h264(w: u32, h: u32) -> bool {
    w.max(h) > 4096 || w as u64 * h as u64 > 9_437_184
}

/// Why nothing is made of a part that starts after a video's end.
pub const ENDS_BEFORE: &str = "The video ends before that.";

/// A name `makes` gives its short video; `clean_working_files` removes one that was left behind.
pub const TRIED: (&str, &str) = ("sharecrab-can-", ".mp4");

/// What makes a kind of video on this PC. A yes is found out once. A no is asked again after a
/// while: the encoder may only have been busy.
pub struct Maker {
    find: fn() -> Option<String>,
    known: std::sync::Mutex<Option<(Option<String>, std::time::Instant)>>,
    asking: std::sync::atomic::AtomicBool,
}

impl Maker {
    pub const fn of(find: fn() -> Option<String>) -> Maker {
        Maker { find, known: std::sync::Mutex::new(None), asking: std::sync::atomic::AtomicBool::new(false) }
    }

    /// The last answer, and whether it still counts.
    fn last(&self) -> (Option<Option<String>>, bool) {
        match &*self.known.lock().unwrap_or_else(|e| e.into_inner()) {
            Some((name, at)) => (Some(name.clone()), name.is_some() || at.elapsed() < std::time::Duration::from_secs(60)),
            None => (None, false),
        }
    }

    pub fn name(&self) -> Option<String> {
        if let (Some(name), true) = self.last() {
            return name;
        }
        let name = (self.find)();
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        // (Another question may have found it meanwhile.)
        if let Some((Some(found), _)) = &*known {
            return Some(found.clone());
        }
        *known = Some((name.clone(), std::time::Instant::now()));
        name
    }

    /// The last answer without waiting: None while the first is being found out. `then` runs when
    /// there's a new one.
    pub fn ask(&'static self, then: impl FnOnce() + Send + 'static) -> Option<Option<String>> {
        use std::sync::atomic::Ordering::SeqCst;
        let (name, counts) = self.last();
        if !counts && !self.asking.swap(true, SeqCst) {
            std::thread::spawn(move || {
                self.name();
                self.asking.store(false, SeqCst);
                then();
            });
        }
        name
    }
}

/// What `transcode` made.
pub struct Transcoded {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub kbps: u32,
    /// 100 ns.
    pub length: i64,
    pub sound: bool,
    pub encoder: String,
}

/// What else `transcode` changes. Times are the source's, in 100 ns.
#[derive(Default)]
pub struct Edit {
    /// The part of the picture that's kept (see `videoedit::crop_pixels`).
    pub crop: Option<[f32; 4]>,
    /// The parts that are saved, one right after the other, in order: from, to, and the sound
    /// tracks that are silent there (a bit each). None: all from the start asked for.
    pub parts: Vec<(i64, i64, u32)>,
    /// How loud each sound track is (1 = as it is, which is also what a track not named here gets).
    pub volumes: Vec<f32>,
    /// How far it is, and whether it's to stop.
    pub look: Look,
}

/// Where what's saved of `parts` begins, in the source and counted from the beginning of the parts: with its first
/// `picture`, or with `sound` that comes before that one. (What neither has isn't kept: the times of a piece of a
/// longer video can begin much later than 0.)
pub fn begins(parts: &[(i64, i64, u32)], picture: (i64, i64), sound: Option<i64>) -> (i64, i64) {
    let mut before = 0;
    for &(from, end, _) in parts {
        let Some(at) = sound.map(|s| s.max(from)) else { break };
        if at < end {
            let new = before + at - from;
            return if new < picture.1 { (at, new) } else { picture };
        }
        before += end - from;
    }
    picture
}

impl Edit {
    /// The parts that are saved: the ones named here, or all from `start` to `end` (end <= start: to the end).
    pub fn saved(&self, start: i64, end: i64) -> Vec<(i64, i64, u32)> {
        if self.parts.is_empty() { vec![(start, if end > start { end } else { i64::MAX }, 0)] } else { self.parts.clone() }
    }

    /// When the last picture of `parts` ends in what's saved, whose own time would be over at `last`. It begins
    /// `first` after the beginning of the parts: times in what's saved are counted from there.
    pub fn over(&self, parts: &[(i64, i64, u32)], first: i64, last: i64) -> i64 {
        let all = parts.iter().map(|p| p.1 - p.0).sum::<i64>().saturating_sub(first);
        // (An edit's last picture stays to the end of its part, however long it was to stay.)
        if self.parts.is_empty() { last.min(all) } else { all }
    }
}

/// How far the making of a video is, and whether it's to stop. First its file can be looked through for
/// the size of its pictures (see `playback::largest`), which takes seconds in one of several GB.
#[derive(Clone, Default)]
pub struct Look {
    /// In percent, and 1 more; from `SAVING` on for what is saved. 0: nothing yet.
    at: std::sync::Arc<std::sync::atomic::AtomicU32>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Woken when there's more to say.
    wake: crate::icons::Wake,
}

const SAVING: u32 = 1000;

impl Look {
    pub fn waking(wake: crate::icons::Wake) -> Look {
        Look { wake, ..Default::default() }
    }

    pub fn says(&self) -> Option<String> {
        match self.at.load(std::sync::atomic::Ordering::Relaxed) {
            0 => None,
            SAVING => Some("Saving\u{2026}".into()),
            at if at > SAVING => Some(format!("Saving\u{2026} {} %", at - SAVING - 1)),
            at => Some(format!("Looking for the largest picture\u{2026} {} %", at - 1)),
        }
    }

    /// Ends the work: this look, and what is made after it (see `goes_on`).
    pub fn stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// An error once the work is to stop. Asked at each picture while a file is made.
    pub fn goes_on(&self) -> Result<(), String> {
        if self.stopped() { Err("Cancelled.".into()) } else { Ok(()) }
    }

    fn set(&self, at: u32) {
        if self.at.swap(at, std::sync::atomic::Ordering::Relaxed) != at {
            self.wake.wake();
        }
    }

    /// The look through the file is so far (None: at its end). Not when it's to stop.
    pub fn go(&self, part: Option<f64>) -> Result<(), String> {
        let Some(part) = part else {
            self.saved(0, 1);
            return Ok(());
        };
        self.set((part.clamp(0., 1.) * 100.) as u32 + 1);
        self.goes_on()
    }

    /// So much of `all` is saved (0: how much that is isn't known).
    pub fn saved(&self, done: i64, all: i64) {
        self.set(if all > 0 { SAVING + 1 + (done as f64 / all as f64 * 100.).clamp(0., 100.) as u32 } else { SAVING });
    }
}

/// Where the time `t` of the source comes in what `parts` save, and what's silent there.
pub fn place(parts: &[(i64, i64, u32)], t: i64) -> Option<(i64, u32)> {
    let mut before = 0i64;
    for &(from, to, silent) in parts {
        if t < from {
            break;
        }
        if t < to {
            return Some((before + (t - from), silent));
        }
        before = before.saturating_add(to - from);
    }
    None
}

/// Which of a video's pictures `parts` save, and when. A picture that's on screen where a part
/// begins is shown from there on, also when it was made before the part: on a screen that stands
/// still, the next one can be half a second away. Without parts every picture is as it is.
pub struct Shown<P> {
    parts: Vec<(i64, i64, u32)>,
    /// The first part whose beginning hasn't been passed.
    next: usize,
    before: Option<P>,
}

/// Times are rounded to 100 ns: a picture within 1 ms of a part's edge counts as on it.
pub const EDGE: i64 = 10_000;

impl<P: Clone> Shown<P> {
    pub fn new(parts: &[(i64, i64, u32)]) -> Shown<P> {
        Shown { parts: parts.to_vec(), next: 0, before: None }
    }

    /// The next picture is from `time` in the source (no picture and i64::MAX: there are no
    /// more). What to show: each picture, its time in the source and in what's saved.
    pub fn at(&mut self, time: i64, picture: Option<P>) -> Vec<(P, i64, i64)> {
        if self.parts.is_empty() {
            return picture.map(|p| (p, time, time)).into_iter().collect();
        }
        let mut show = Vec::new();
        while let Some(&(from, ..)) = self.parts.get(self.next) {
            if time.saturating_add(EDGE) < from {
                break;
            }
            if time > from.saturating_add(EDGE) {
                if let (Some(p), Some((new, _))) = (&self.before, place(&self.parts, from)) {
                    show.push((p.clone(), from, new));
                }
            }
            self.next += 1;
        }
        if let Some(p) = picture {
            if let Some((new, _)) = place(&self.parts, time.saturating_add(EDGE)) {
                show.push((p.clone(), time, new - EDGE));
            }
            self.before = Some(p);
        }
        show
    }
}

/// Says it before the work begins when a video made of `from` has no room: where it's made (`to`), or
/// beside `from`, where it goes then. `part` is how much of `from` it's made of (1 = all), and `most` how many
/// bytes it can take when that's known.
pub fn has_room(from: &std::path::Path, to: &std::path::Path, part: f64, most: Option<u64>) -> Result<(), String> {
    // (An encoder needs its whole rate only where a lot moves, and then `from` is large as well. One that
    // needs more after all still says it when the drive is full: better than to refuse what would fit.)
    let own = (std::fs::metadata(from).map_or(0, |m| m.len()) as f64 * part.clamp(0., 1.)) as u64;
    let bytes = most.map_or(own, |most| most.min(own));
    [to, from].iter().filter_map(|f| f.parent()).try_for_each(|folder| crate::tasks::has_room(folder, bytes))
}

/// What `transcode` makes.
#[derive(Clone, Copy)]
pub enum Kind {
    /// With an encoder of Windows', at so many bits per pixel.
    Windows(Codec, f64),
    /// WebM (VP9 and Opus) at this quality: 1 (best) to 255.
    WebM(u8),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_encoder_is_asked_again_later() {
        static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
        let maker = Maker::of(|| (!BUSY.load(std::sync::atomic::Ordering::SeqCst)).then(|| "card".into()));
        assert_eq!(maker.name(), None);
        BUSY.store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(maker.name(), None, "asked again at once");
        maker.known.lock().unwrap().as_mut().unwrap().1 = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(61)).unwrap();
        assert_eq!(maker.name().as_deref(), Some("card"));
        BUSY.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(maker.name().as_deref(), Some("card"), "a yes stays");
    }

    /// All of a video ends where its last picture does.
    #[test]
    fn a_whole_video_ends_with_its_last_picture() {
        let all = Edit::default();
        assert_eq!(all.over(&all.saved(0, 0), 0, 80_000_000), 80_000_000);
        assert_eq!(all.over(&all.saved(0, 22_000_000), 0, 25_000_000), 22_000_000);
        assert_eq!(all.over(&all.saved(0, 22_000_000), 5_000_000, 25_000_000), 17_000_000);
    }

    #[test]
    fn what_is_saved_begins_with_the_first_thing_in_it() {
        let whole = [(0, i64::MAX, 0)];
        assert_eq!(begins(&whole, (0, 0), Some(0)), (0, 0));
        assert_eq!(begins(&whole, (140, 140), Some(0)), (0, 0));
        assert_eq!(begins(&whole, (600, 600), Some(590)), (590, 590));
        assert_eq!(begins(&whole, (600, 600), Some(610)), (600, 600));
        assert_eq!(begins(&whole, (600, 600), None), (600, 600));
        // From the start on, and in a later part.
        assert_eq!(begins(&[(20, 200, 0)], (140, 120), Some(0)), (20, 0));
        assert_eq!(begins(&[(0, 50, 0), (100, 200, 0)], (140, 90), Some(120)), (120, 70));
    }

    #[test]
    fn a_part_starts_with_the_picture_on_screen() {
        let ms = |t: i64| t * 10_000;
        let mut shown = Shown::new(&[(0, ms(100), 0), (ms(250), ms(300), 0), (ms(320), ms(330), 0), (ms(400), i64::MAX, 0)]);
        let mut all = Vec::new();
        for (name, time) in [('a', 0), ('b', 90), ('c', 200), ('d', 360), ('e', 400)] {
            all.extend(shown.at(ms(time), Some(name)));
        }
        all.extend(shown.at(i64::MAX, None));
        // 'c' is on screen where the second and third parts begin, though neither has one of its own.
        let want = [('a', 0, 0), ('b', 90, 90), ('c', 250, 100), ('c', 320, 150), ('e', 400, 160)];
        assert_eq!(all, want.map(|(p, source, new)| (p, ms(source), ms(new))));
        // Cut short of the last picture, the part still has one.
        let mut shown = Shown::new(&[(ms(50), ms(80), 0)]);
        assert!(shown.at(0, Some('a')).is_empty());
        assert_eq!(shown.at(i64::MAX, None), [('a', ms(50), 0)]);
    }
}
