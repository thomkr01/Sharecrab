//! Replay as the settings want it: one film of the main screen, or one of each screen. A film for each
//! keeps every screen sharp in its own size, screens can come and go, and one that fails takes no other
//! with it.

use super::{save_all, Plan, Replay, Saved, Saver, State, World, PATIENCE};
use crate::capture::Rect;
use crate::naming::NameInfo;
use crate::settings::Hotkey;
use crate::sys::replay as own;
use crate::tasks::{Event, Shared};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A screen that isn't told for a moment, as while another one is plugged in, keeps its film for so long.
const GONE: Duration = Duration::from_secs(3);

struct Film {
    /// Its name. None: the main screen, whichever that is.
    screen: Option<String>,
    /// How the person knows it, when there are several: counted from left to right.
    number: Option<usize>,
    replay: Replay,
    seen: Instant,
}

/// The films of one plan. Dropping it switches them all off, which takes a moment, and nothing they kept is
/// left.
pub struct Films<W: World = own::Pc> {
    pc: W,
    /// The main screen's first.
    films: Vec<Film>,
    /// Films of screens that are gone, until they have ended.
    leaving: Vec<Replay>,
    /// The screens at the last look.
    told: Vec<(Rect, String)>,
}

/// The number of each screen: from left to right, then from top to bottom.
fn numbers(screens: &[(Rect, String)]) -> Vec<usize> {
    let place = |i: usize| (screens[i].0.x, screens[i].0.y, i);
    let all = 0..screens.len();
    all.clone().map(|i| 1 + all.clone().filter(|other| place(*other) < place(i)).count()).collect()
}

impl<W: World> Films<W> {
    fn new(pc: W) -> Films<W> {
        Films { pc, films: Vec::new(), leaving: Vec::new(), told: Vec::new() }
    }

    /// A film for each screen that has none, and none for one that's gone. The others go on.
    fn follow(&mut self, plan: &Plan) {
        self.leaving.retain(|r| !r.ended());
        if !plan.all_screens {
            if self.films.is_empty() {
                self.start(plan, None);
            }
            return;
        }
        // (None at all: nobody tells it now, or all are off. What's kept stays.)
        let screens = self.pc.screens();
        if screens.is_empty() {
            // (They can come back one after the other.)
            self.films.iter_mut().for_each(|f| f.seen = Instant::now());
            return;
        }
        // One that gave up has another try when the screens are others.
        if screens != self.told {
            self.films.retain(|f| !matches!(f.replay.state(), State::Over(_)));
        }
        for (_, name) in &screens {
            if !self.pc.can_film(name) {
                continue;
            }
            match self.films.iter_mut().find(|f| f.screen.as_ref() == Some(name)) {
                Some(film) => film.seen = Instant::now(),
                None => self.start(plan, Some(name.clone())),
            }
        }
        let gone: Vec<_> = self.films.extract_if(.., |f| f.seen.elapsed() > GONE).collect();
        for gone in gone {
            gone.replay.leave();
            self.leaving.push(gone.replay);
        }
        // Those that may come back stand behind the others.
        let place = |f: &Film| screens.iter().position(|s| Some(&s.1) == f.screen.as_ref());
        self.films.sort_by_key(|f| place(f).unwrap_or(usize::MAX));
        let (numbers, several) = (numbers(&screens), self.films.len().max(screens.len()) > 1);
        let mut more = screens.len();
        for film in &mut self.films {
            let number = place(film).map(|i| numbers[i]).unwrap_or_else(|| {
                more += 1;
                more
            });
            film.number = several.then_some(number);
        }
        self.told = screens;
    }

    fn start(&mut self, plan: &Plan, screen: Option<String>) {
        // (One that doesn't start is tried again at the next look.)
        if let Ok(replay) = Replay::on(plan.clone(), self.pc.of(screen.clone())) {
            self.films.push(Film { screen, number: None, replay, seen: Instant::now() });
        }
    }

    /// Replay can't go on: the person said no to the desktop, or no film is left.
    fn over(&self) -> Option<String> {
        let over = |f: &Film| if let State::Over(why) = f.replay.state() { Some(why) } else { None };
        let all: Option<Vec<_>> = self.films.iter().map(over).collect();
        self.pc.over().or_else(|| all?.into_iter().next())
    }

    /// How many films keep what's on their screen.
    fn on(&self) -> usize {
        self.films.iter().filter(|f| f.replay.state() == State::On).count()
    }

    /// What the tray tells.
    fn tip(&self, seconds: u32, mic: Option<bool>) -> String {
        let states: Vec<_> = self.films.iter().map(|f| f.replay.state()).collect();
        tip(&states, seconds, mic)
    }

    fn saver(&self) -> Savers {
        Savers(self.films.iter().map(|f| (f.number, f.replay.saver())).collect())
    }
}

impl<W: World> Films<W> {
    /// Switches them all off. The person's word against all films, when it came just before.
    pub fn finish(mut self) -> Option<String> {
        self.end();
        self.pc.over()
    }

    fn end(&mut self) {
        // All at once, so ending them takes no longer than one.
        self.films.iter().for_each(|f| f.replay.leave());
        let until = Instant::now() + PATIENCE;
        self.films.iter_mut().map(|f| &mut f.replay).chain(&mut self.leaving).for_each(|r| r.end(until));
    }
}

impl<W: World> Drop for Films<W> {
    fn drop(&mut self) {
        self.end();
    }
}

/// A clip of each screen (see `Films::saver`), with the number of its screen when there are several.
pub struct Savers(Vec<(Option<usize>, Saver)>);

/// What one press saved.
pub struct Clips {
    pub saved: Vec<Saved>,
    /// Why there's no clip of a screen, with its number.
    pub missing: Vec<(Option<usize>, String)>,
    /// These screens can't be seen now, so their clips end earlier than the others.
    pub early: Vec<usize>,
}

impl Savers {
    /// The sizes of what's kept now.
    pub fn sizes(&self) -> Vec<(u32, u32)> {
        self.0.iter().map(|(_, s)| s.size().unwrap_or_default()).collect()
    }

    /// The last seconds of each screen as a video. `to` has a path for each, and its screen's number goes
    /// behind the name.
    pub fn save(&self, to: Vec<PathBuf>) -> Clips {
        self.save_or(to, &crate::tasks::other_folders())
    }

    fn save_or(&self, to: Vec<PathBuf>, others: &[PathBuf]) -> Clips {
        let films: Vec<_> = self.0.iter().zip(to).map(|((number, saver), to)| (saver, named(to, *number))).collect();
        let mut clips = Clips { saved: Vec::new(), missing: Vec::new(), early: Vec::new() };
        if films.is_empty() {
            clips.missing.push((None, crate::faults::NOT_YET[1].into()));
        }
        // (As it is now: writing takes a moment.)
        let waits: Vec<_> = self.0.iter().filter(|(_, s)| s.waiting().is_some()).filter_map(|(number, _)| *number).collect();
        let some_wait = waits.len() < self.0.len();
        for ((number, saver), done) in self.0.iter().zip(save_all(&films, others)) {
            match done {
                Ok(saved) => {
                    clips.saved.push(saved);
                    clips.early.extend(number.filter(|n| some_wait && waits.contains(n)));
                }
                // (One that never began has its own reason.)
                Err(why) => clips.missing.push((*number, saver.waiting().filter(|_| saver.size().is_none()).unwrap_or(why))),
            }
        }
        clips
    }
}

/// This path with the number of a screen behind the name.
fn named(path: PathBuf, screen: Option<usize>) -> PathBuf {
    let Some(number) = screen else { return path };
    let mut name = path.file_stem().unwrap_or_default().to_os_string();
    name.push(format!(" screen {number}."));
    name.push(path.extension().unwrap_or_default());
    path.with_file_name(name)
}

/// Replay as a system's helper thread keeps it: it looks every second, while replay is on.
#[derive(Default)]
pub struct Host {
    /// Replay while it runs, and what it was started with.
    on: Option<(Plan, Films)>,
    /// What the settings wanted at the last look.
    wanted: Option<Plan>,
}

impl Host {
    /// See `off`.
    pub fn end_when_over(&mut self, shared: &Shared) {
        let Some(why) = self.on.as_ref().and_then(|(_, films)| films.over()) else { return };
        self.on = None;
        off(shared, why);
    }

    /// Start replay, stop it or start it anew, as the settings want it, but only when it `may` (never
    /// beside a recording). Every start loses what was kept, so without `at_once` it waits until a
    /// setting (a volume that's being dragged) stays the same for a second. Whether it keeps what's on
    /// the screen, and what the tray tells about it.
    pub fn look(&mut self, shared: &Shared, at_once: bool, may: bool) -> (bool, String) {
        self.end_when_over(shared);
        let wanted = Plan::of(&shared.settings());
        let settled = at_once || wanted.is_none() || wanted == self.wanted;
        self.wanted = wanted.clone();
        let on = wanted.is_some();
        // (Another plan: what was kept goes first.)
        if let Some((_, films)) = self.on.take_if(|(plan, _)| !may || settled && wanted.as_ref() != Some(plan)) {
            if let Some(why) = films.finish() {
                off(shared, why);
                return (false, String::new());
            }
        }
        if let (None, Some(plan)) = (&self.on, wanted.filter(|_| may)) {
            self.on = Some((plan, Films::new(own::Pc::default())));
        }
        if let Some((plan, films)) = &mut self.on {
            films.follow(plan);
        }
        let tip = match &self.on {
            Some((plan, films)) => films.tip(plan.seconds, plan.mic.is_some().then(crate::audio::microphone_open)),
            None if on => "Replay waits until the recording is saved".into(),
            None => String::new(),
        };
        (self.on.as_ref().is_some_and(|(_, films)| films.on() > 0), tip)
    }

    /// Replay, when it ran. It ends when this is dropped, which takes a moment, and nothing it kept is
    /// left.
    pub fn take(&mut self) -> Option<Films> {
        self.on.take().map(|on| on.1)
    }

    /// There are films, also when they only wait.
    #[cfg(target_os = "linux")]
    pub fn runs(&self) -> bool {
        self.on.is_some()
    }

    /// It hears the microphone now.
    pub fn listens(&self) -> bool {
        self.on.as_ref().is_some_and(|(plan, _)| plan.mic.is_some()) && crate::audio::microphone_open()
    }

    pub fn saver(&self) -> Option<Savers> {
        self.on.as_ref().map(|(_, films)| films.saver())
    }
}

/// The person said no to the desktop: the setting goes off too, and they are told why.
pub fn off(shared: &Shared, why: String) {
    if let Ok(mut s) = shared.settings.lock() {
        s.replay = false;
        // (Under the lock: else an older copy could be written after it.)
        s.save();
    }
    shared.send(Event::Failed(why));
}

/// What a recording tells when it ends replay.
pub const MAKES_WAY: &str = "Replay stops for the recording, and starts again after it.";

/// Save what replay keeps, if it's on. `front` says what's in front, for the clip's name.
pub fn save(shared: &Arc<Shared>, saver: Option<Savers>, front: fn() -> NameInfo) {
    match saver {
        Some(saver) => {
            crate::record::save_replay(shared.clone(), saver, front());
        }
        None => shared.send(Event::Failed(
            if shared.settings().replay { "Replay is stopped until the recording is saved: there is nothing to save." } else { "Replay is off. Settings \u{203A} Screen recording switches it on." }.into(),
        )),
    }
}

/// The tray menu's switch: only the setting. (`free`: see `Settings::set_replay`.)
pub fn switch(shared: &Shared, on: bool, free: fn(&Hotkey) -> bool) {
    let on = {
        let Ok(mut s) = shared.settings.lock() else { return };
        s.set_replay(on, free);
        s.save();
        s.replay
    };
    shared.send(Event::Status(if on { "Replay is on." } else { "Replay is off. What it kept is gone." }.into()));
}

/// What films in these states keep. `mic`: whether the wanted microphone is really open; None when none is
/// wanted.
fn tip(films: &[State], seconds: u32, mic: Option<bool>) -> String {
    let on = films.iter().filter(|s| **s == State::On).count();
    let waits = films.iter().find_map(|s| if let State::Waiting(why) | State::Over(why) = s { Some(why) } else { None });
    let with = match (on, waits, mic) {
        (0, None, _) if films.is_empty() => return "Replay couldn't start".into(),
        (0, None, _) => return "Replay starts".into(),
        (0, Some(why), _) => return format!("Replay waits. {}", sentence(why)),
        (_, _, None) => "",
        (_, _, Some(true)) => ", microphone listening",
        (_, _, Some(false)) => " without the microphone",
    };
    let of = if on < films.len() { format!(" for {on} of {} screens", films.len()) } else { String::new() };
    format!("Replay on{of}{with}: last {seconds} s")
}

/// With a capital letter.
pub fn sentence(why: &str) -> String {
    let mut why = why.chars();
    why.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default() + why.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::tests::{files, folder, plan, until, watch, Fake};

    #[test]
    fn the_tip_tells_what_replay_does() {
        let waits = |why: &str| State::Waiting(why.into());
        let one = |state, seconds, mic| tip(&[state], seconds, mic);
        assert_eq!(one(State::On, 30, None), "Replay on: last 30 s");
        assert_eq!(one(State::On, 60, Some(true)), "Replay on, microphone listening: last 60 s");
        assert_eq!(one(State::On, 15, Some(false)), "Replay on without the microphone: last 15 s");
        // (Whatever the flag says for a moment: nothing is kept then.)
        assert_eq!(one(waits("The PC is locked."), 30, Some(true)), "Replay waits. The PC is locked.");
        assert_eq!(one(waits("no graphics card"), 30, None), "Replay waits. No graphics card");
        // Several screens: how many are kept, when it isn't all of them.
        assert_eq!(tip(&[State::On, State::On], 30, None), "Replay on: last 30 s");
        assert_eq!(tip(&[waits("dark"), State::On, State::Starting], 30, Some(true)), "Replay on for 1 of 3 screens, microphone listening: last 30 s");
        assert_eq!(tip(&[State::Starting, waits("dark")], 30, None), "Replay waits. Dark");
        assert_eq!(tip(&[State::Starting, State::Starting], 30, None), "Replay starts");
        assert_eq!(tip(&[], 30, None), "Replay couldn't start");
    }

    #[test]
    fn screens_are_counted_from_left_to_right() {
        let at = |x, y| (Rect { x, y, w: 800, h: 600 }, String::new());
        assert_eq!(numbers(&[at(0, 0), at(800, 0), at(-800, 300)]), [2, 3, 1]);
        assert_eq!(numbers(&[at(0, 600), at(0, 0)]), [2, 1]);
        assert_eq!(numbers(&[at(0, 0), at(0, 0)]), [1, 2]);
        assert_eq!(named("/x/a.b.mp4".into(), Some(2)), PathBuf::from("/x/a.b screen 2.mp4"));
        assert_eq!(named("/x/a.mp4".into(), None), PathBuf::from("/x/a.mp4"));
    }

    fn all(seconds: u32) -> Plan {
        Plan { all_screens: true, ..plan(seconds) }
    }

    /// Two screens of different sizes give two clips of the same time, each in its own size and with the sound.
    #[test]
    fn each_screen_has_its_clip() {
        let pc = Fake::with(&[("1", 0, 640, 360), ("2", -802, 802, 600)]);
        let mut films = Films::new(pc);
        films.follow(&all(3));
        until("the start", || films.on() == 2);
        std::thread::sleep(Duration::from_secs(5));
        films.follow(&all(3));
        assert_eq!(films.films.len(), 2, "nothing starts twice");
        let dir = folder();
        let to = dir.join("a").with_extension(crate::movie::RECORDED);
        let clips = save(&films.saver(), &to);
        let sizes: Vec<_> = clips.saved.iter().map(|s| (s.width, s.height)).collect();
        // The main screen's comes first, and the one to the left of it is number 1.
        assert_eq!((sizes, clips.missing.len()), (vec![(640, 360), (802, 600)], 0));
        let end = |name: &str| name.replace("mp4", crate::movie::RECORDED);
        assert_eq!(files(&dir), [end("a screen 1.mp4"), end("a screen 2.mp4")]);
        for clip in &clips.saved {
            let s = watch(&clip.path);
            println!("{s:.3?}");
            assert!((2.98..6.0).contains(&s.length) && s.flashes.len() >= 3 && s.apart < 0.04, "{s:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn save(savers: &Savers, to: &std::path::Path) -> Clips {
        loop {
            let clips = savers.save_or(vec![to.into(); savers.0.len()], &[]);
            // (Only one save goes at a time, and other tests save too.)
            if !clips.missing.iter().any(|(_, why)| why == crate::faults::NOT_YET[0]) {
                return clips;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// One that can't be read costs only its own clip, and is named.
    #[test]
    fn a_screen_that_fails_takes_no_other_with_it() {
        let pc = Fake::with(&[("1", 0, 640, 360), ("2", 640, 640, 360)]);
        pc.screen_of("2").break_it(true);
        let mut films = Films::new(pc.clone());
        films.follow(&all(3));
        until("one screen", || films.on() == 1 && films.tip(3, None).contains("1 of 2 screens"));
        let dir = folder();
        let mut clips = None;
        until("something to save", || !clips.insert(save(&films.saver(), &dir.join("a.mp4"))).saved.is_empty());
        let clips = clips.unwrap();
        assert_eq!(clips.missing, [(Some(2), "no graphics card".to_string())]);
        assert_eq!((clips.saved.len(), clips.saved[0].path.file_stem().unwrap().to_str()), (1, Some("a screen 1")));
        assert_eq!(films.over(), None);
        pc.screen_of("2").break_it(false);
        until("the other one", || films.on() == 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Screens come and go while replay runs. The others keep what they have.
    #[test]
    fn screens_come_and_go() {
        let pc = Fake::with(&[("1", 0, 640, 360)]);
        let mut films = Films::new(pc.clone());
        films.follow(&all(3));
        until("the start", || films.on() == 1);
        assert_eq!(films.films[0].number, None, "one screen needs no number");
        let first = films.films[0].replay.kept_now();
        pc.plug_in("2", 640, 802, 600);
        films.follow(&all(3));
        until("the second one", || films.on() == 2);
        assert_eq!(films.films.iter().map(|f| f.number).collect::<Vec<_>>(), [Some(1), Some(2)]);
        // The second one is the main screen now.
        pc.make_main("2");
        films.follow(&all(3));
        assert_eq!(films.films.iter().map(|f| f.screen.as_deref()).collect::<Vec<_>>(), [Some("2"), Some("1")]);
        let second = films.films[0].replay.kept_now();
        // For a moment none is told, then only one.
        let told = pc.unplug_all();
        films.films.iter_mut().for_each(|f| f.seen -= GONE);
        films.follow(&all(3));
        assert_eq!(films.films.len(), 2);
        pc.plug_back(told);
        pc.unplug("2");
        // The other one is at another place now.
        pc.move_to("1", 300);
        films.follow(&all(3));
        assert_eq!(films.films.len(), 2, "it can come back at once");
        films.films.iter_mut().for_each(|f| f.seen -= GONE);
        films.follow(&all(3));
        assert_eq!(films.films.iter().map(|f| (f.screen.as_deref(), f.number)).collect::<Vec<_>>(), [(Some("1"), None)]);
        until("letting go of the memory", || second.strong_count() == 0);
        std::thread::sleep(Duration::from_millis(500));
        assert!(first.strong_count() > 0, "the first one never started anew");
        drop(films);
        until("letting go of the rest", || first.strong_count() == 0);
    }

    /// A screen that can't be read now holds up no other clip, and the person is told that its own is older.
    #[test]
    fn a_dark_screen_holds_up_no_other() {
        let pc = Fake::with(&[("1", 0, 640, 360), ("2", 640, 640, 360)]);
        let mut films = Films::new(pc.clone());
        films.follow(&all(15));
        until("the start", || films.on() == 2);
        std::thread::sleep(Duration::from_secs(3));
        pc.screen_of("1").darken(true);
        until("the dark screen", || films.on() == 1);
        std::thread::sleep(Duration::from_secs(1));
        let dir = folder();
        let from = Instant::now();
        let clips = save(&films.saver(), &dir.join("a.mp4"));
        println!("saved in {:.2} s", from.elapsed().as_secs_f64());
        assert_eq!((clips.saved.len(), clips.missing.len(), &clips.early[..]), (2, 0, &[1][..]));
        let [dark, lit] = [0, 1].map(|i| watch(&clips.saved[i].path));
        println!("{dark:.3?}\n{lit:.3?}");
        // It never waits for the dark one, whose time stands still.
        assert!(lit.length > dark.length + 1.5 && lit.apart < 0.04 && dark.apart < 0.04);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_a_screen_a_press_says_so() {
        let pc = Fake::with(&[("1", 0, 640, 360)]);
        pc.unplug("1");
        let mut films = Films::new(pc);
        films.follow(&all(3));
        assert_eq!(films.tip(3, None), "Replay couldn't start");
        assert_eq!(films.saver().save_or(Vec::new(), &[]).missing, [(None, crate::faults::NOT_YET[1].to_string())]);
    }

    /// Only the main screen, and whichever that is, without a word about the others.
    #[test]
    fn the_main_screen_alone_has_one_film() {
        let pc = Fake::with(&[("1", 0, 640, 360), ("2", 640, 802, 600)]);
        let mut films = Films::new(pc.clone());
        films.follow(&plan(3));
        until("the start", || films.on() == 1);
        pc.make_main("2");
        films.follow(&plan(3));
        until("the other main screen", || films.saver().sizes() == [(802, 600)]);
        assert_eq!((films.films.len(), films.films[0].number), (1, None));
    }
}
