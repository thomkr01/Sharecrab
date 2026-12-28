//! The viewer: a window of the running Sharecrab for a picture opened there, else a program of its
//! own. That one never starts a second tray host, runs setup, or changes startup or hotkey preferences.

mod ahead;
mod alarm;
mod editing;
mod files;
mod look;
mod near;
mod photo;
mod program;
mod queue;
mod shown;
mod video;

pub use files::{known, supported_file, IMAGES, VIDEOS};
#[cfg(windows)]
pub use program::back_from_full;
pub use program::{run, Place, FULL, LARGE};

use crate::convert::Format;
use crate::faults::{self, Code};
use crate::frames::STAYS;
use crate::icons::{close_popup, menu_open, Fitted, Room};
use crate::sys::awake::{Awake, UNSEEN};
use crate::sys::viewplace::{place_now, say_it_closes};
use crate::timeline::Scrub;
use crate::videoedit::VideoEdit;
use crate::zoom::{self, Zoomed};
use look::Act;
use files::{is_gif, is_video, neighbour, plays};
use gpui::{Context, RenderImage, Window};
use crate::picturefiles::still;
use program::launch;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use shown::Shown;
use video::{card, last_time, Video};

/// The running Sharecrab, when this is it.
static HERE: std::sync::OnceLock<Arc<crate::tasks::Shared>> = std::sync::OnceLock::new();

/// From now on pictures open in this program: a new one takes far longer to start.
pub fn open_here(shared: Arc<crate::tasks::Shared>) {
    let _ = HERE.set(shared);
    crate::picturefiles::read_by_another();
}

/// A Sharecrab that was started with these arguments is a viewer (see `main`).
pub fn is_viewer(args: &[std::ffi::OsString]) -> bool {
    args.first().is_some_and(|a| a == "--view" || args.len() == 1 && known(Path::new(a)))
}

pub fn open_preferred(path: &Path) -> bool {
    if !crate::settings::has_internal_viewer() || !supported_file(path) {
        return false;
    }
    match HERE.get() {
        Some(app) if !plays(path) => {
            app.send(crate::tasks::Event::View(path.to_path_buf()));
            true
        }
        _ => launch(path, None).is_ok(),
    }
}

/// Open a picture of any kind the viewer knows in the running Sharecrab's editor, or start it.
fn edit(path: &Path) {
    if let Some(app) = HERE.get() {
        app.send(crate::tasks::Event::EditFile(path.to_path_buf()));
    } else if let Ok(exe) = crate::sys::files::program_now() {
        if crate::tasks::Started::new(std::process::Command::new(exe).arg("--edit").arg(path)).is_err() {
            faults::say("Couldn't open the editor.".into());
        }
    }
}

/// Into the Recycle Bin, all with one question at the most. Where there is none (a USB stick, a network folder),
/// Windows asks before it deletes for good. For each whether it's gone, and whether it was said why one stays.
pub fn recycle(paths: &[&Path], owner: isize) -> (Vec<bool>, bool) {
    // Its text goes from the search before, and once more after: Windows may ask something, and
    // meanwhile others may read and keep text.
    paths.iter().for_each(|path| crate::squeeze::forget(path));
    // (One that isn't there can stop the whole job, and a drive that isn't there says nothing about its files.)
    let was: Vec<bool> = paths.iter().map(|path| path.symlink_metadata().is_ok()).collect();
    let there: Vec<&Path> = paths.iter().zip(&was).filter(|(_, was)| **was).map(|(path, _)| *path).collect();
    let index = crate::textindex::Index::new();
    index.change(paths, || ());
    // A thread of its own: Windows may ask something there.
    let done = std::thread::scope(|s| s.spawn(|| faults::run(Code::Delete, || crate::sys::files::recycle(&there, owner))).join().ok().flatten());
    // (None: it broke off, and that was told.)
    let told = !matches!(done, Some(Ok(())));
    if let Some(Err(kept)) = done {
        faults::report_as(Code::Delete, kept.says, kept.why);
    }
    index.change(paths, || ());
    // (Some can be gone and others not.)
    let gone = |path: &Path| path.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) && crate::os::files::drive_there(path);
    (paths.iter().zip(was).map(|(path, was)| was && gone(path)).collect(), told)
}

/// The least height of the bar at the bottom.
const BAR: f32 = 60.;

pub const SIZE: (f32, f32) = (960., 640.);
pub const LEAST: (f32, f32) = (600., 390.);



pub const TITLE_END: &str = " — Sharecrab Viewer";

pub fn title(path: &Path) -> String {
    format!("{}{TITLE_END}", path.file_name().unwrap_or_default().to_string_lossy())
}

enum Media {
    Video(Video),
    Picture(Fitted),
    Note(String),
}

pub struct Viewer {
    path: PathBuf,
    /// In the running Sharecrab, not in a program of its own.
    here: bool,
    /// A program was started that takes this window's place.
    leaving: bool,
    /// Where the window was before it filled the screen.
    place: Place,
    /// A video is being edited.
    edit: Option<VideoEdit>,
    /// The player's time line is held.
    scrub: Option<Scrub>,
    /// While a video plays, the screen stays on.
    awake: Awake,
    /// It was asked to close with an edit that isn't saved: that's a question, or it's being saved.
    closes: bool,
    /// Esc or Cancel was pressed on an edit that isn't saved: the same question is asked, and the
    /// window stays.
    quits: bool,
    media: Media,
    /// How a still picture is looked at.
    look: Zoomed,
    /// Where the picture was pressed.
    pressed: crate::icons::geo::Pos2,
    /// Lets go of the decoder when the video has stood still for a while: with how many pictures were shown.
    rests: Option<(usize, gpui::Task<()>)>,
    /// What is read of the chosen picture and those beside it.
    pictures: ahead::Pictures,
    /// Draws the video when its next picture is due.
    alarm: Option<alarm::Alarm>,
    /// "Delete this file?" is being asked.
    asking: bool,
    /// What the title says in place of the file's name.
    says: Option<String>,
    /// The same over the picture, for full screen, where no title is: whether something failed. Until it's gone by itself.
    message: Option<(bool, gpui::Task<()>)>,
    /// The last click was on the picture itself.
    clicked: bool,
    /// Pictures no longer shown, to be taken off the graphics card.
    retired: Vec<Arc<RenderImage>>,
    /// For the picture, on the screen.
    room: Room,
    /// What's shown is being made for another room.
    fitting: bool,
    focus: gpui::FocusHandle,
    /// What the editor saved in last.
    format: Format,
    /// The sound was switched off, for the next video too.
    muted: bool,
}

impl Viewer {
    pub fn new(path: PathBuf, here: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        crate::sys::window::style_title_bar(crate::sys::window::hwnd_of(window), true);
        let this = cx.weak_entity();
        crate::sys::window::on_closing(window, cx, move |window, cx| this.update(cx, |view, cx| view.closing(window, cx)).unwrap_or(true));
        // (Until the window is laid out.)
        let (all, k) = (window.viewport_size(), window.scale_factor());
        let room = Room::of(f32::from(all.width) * k, (f32::from(all.height) - BAR) * k);
        let mut viewer = Self { path, here, leaving: false, place: Place::default(), edit: None, scrub: None, awake: Awake::new("A video plays", Some(UNSEEN)), closes: false, quits: false, rests: None, alarm: None, media: Media::Note(String::new()), look: Zoomed::filling(), pressed: Default::default(), pictures: Default::default(), asking: false, says: None, message: None, clicked: false, retired: Vec::new(), room, fitting: false, focus, format: Format::USUAL, muted: false };
        viewer.load(window, cx);
        viewer
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.clone();
        self.end_edit();
        self.scrub = None;
        window.set_window_title(&title(&path));
        (self.says, self.message) = (None, None);
        let there = path.is_file();
        if !there || plays(&path) {
            self.no_picture(window, cx);
        }
        // It takes this window's place, and closes it once it's there.
        if self.here && there && plays(&path) {
            let full = window.is_fullscreen();
            let place = if full { self.place } else { place_now(window) };
            let fills = if full { FULL } else if window.is_maximized() { LARGE } else { "" };
            if let Ok(mut other) = launch(&path, Some((crate::sys::window::hwnd_of(window), place, fills))) {
                self.leaving = true;
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
                    // Still here: it didn't come, and mustn't any more.
                    let _ = this.update(cx, |view, cx| {
                        let _ = other.kill();
                        view.leaving = false;
                        view.show(Media::Note("Couldn't open the file".into()));
                        cx.notify();
                    });
                })
                .detach();
            } else {
                self.show(Media::Note("Couldn't open the file".into()));
                cx.notify();
            }
            return;
        }
        let media = if !there {
            Media::Note("This file was moved or deleted".into())
        } else if plays(&path) {
            let mut video = Video::open(path.clone(), 0., &self.room, Arc::default(), card(window));
            video.muted = self.muted;
            if !is_gif(&path) {
                let length = video.length.clone();
                faults::spawn(Code::Action, move || crate::vidtools::length(&path).map(|t| length.set(t)));
            }
            Media::Video(video)
        } else {
            if self.choose(window, cx) {
                return;
            }
            // What was shown stays until the next picture is there; a video stops.
            match &self.media {
                Media::Video(_) => Media::Note(String::new()),
                _ => return,
            }
        };
        self.show(media);
        cx.notify();
    }

    fn show(&mut self, media: Media) {
        self.look.show_all();
        self.look.move_with(None);
        match std::mem::replace(&mut self.media, media) {
            Media::Picture(old) => self.retired.push(old.drawn().clone()),
            Media::Video(old) => self.retired.extend(old.frame.and_then(|f| f.uploaded())),
            Media::Note(_) => {}
        }
    }

    /// The still picture or animation that's shown. A video that plays has its next one soon.
    fn shown(&mut self) -> Option<&mut Fitted> {
        match &mut self.media {
            Media::Picture(p) => Some(p),
            Media::Video(v) if v.stands_still() => match &mut v.frame {
                Some(Shown::Memory(p, _)) => Some(p),
                _ => None,
            },
            _ => None,
        }
    }

    /// Make what's shown again when the window has another size. Until then the old one is stretched.
    fn refit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let room = self.room.clone();
        if self.fitting {
            return;
        }
        let Some(full) = self.shown().filter(|p| !p.fits(&room)).map(|p| p.full.clone()) else { return };
        self.fitting = true;
        let job = faults::background(cx.background_executor(), Code::Action, move || Fitted::new(full, &room));
        cx.spawn_in(window, async move |this, cx| {
            // (It stays stretched, and isn't tried for each picture that is drawn.)
            let Some(made) = job.await else { return };
            let _ = this.update(cx, |view, cx| {
                view.fitting = false;
                let old = view.shown().filter(|p| Arc::ptr_eq(&p.full, &made.full)).map(|p| std::mem::replace(p, made));
                view.retired.extend(old.map(|o| o.drawn().clone()));
                cx.notify();
            });
        })
        .detach();
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.leaving {
            return;
        }
        if let Some(path) = neighbour(&self.path, forward) {
            self.path = path;
            self.pictures.back = !forward;
            self.load(window, cx);
        }
    }

    /// Said in the title until another file is shown. (Some desktops draw no title: then Sharecrab's own bar has it.)
    fn say(&mut self, says: String, failed: bool, window: &mut Window, cx: &mut Context<Self>) {
        window.set_window_title(&says);
        self.says = Some(says);
        let over = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(crate::icons::message_stays(failed)).await;
            let _ = this.update(cx, |view, cx| {
                view.message = None;
                cx.notify();
            });
        });
        self.message = Some((failed, over));
        cx.notify();
    }

    /// The shown picture at its full size, from its file.
    fn copy(&self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let shown = path.clone();
        let copied = crate::tasks::copy_in_turn(move || still(&path));
        let job = faults::background(cx.background_executor(), Code::CopyPicture, copied);
        cx.spawn_in(window, async move |this, cx| {
            let done = match job.await.flatten() {
                Some(Ok(true)) => (false, "Copied to clipboard".into()),
                // (A text was copied since, and stays.)
                Some(Ok(false)) => return,
                Some(Err(e)) => (true, faults::noted(Code::CopyPicture, &format!("Couldn't copy: {e}"))),
                None => (true, faults::says(Code::CopyPicture)),
            };
            let (failed, says) = done;
            // (Another one can have its name there by now. That a copy failed is said all the same: something else would be pasted.)
            let _ = this.update_in(cx, |view, window, cx| match view.path == shown {
                true => view.say(says, failed, window, cx),
                false if failed => view.say(format!("{}: {says}", shown.file_name().unwrap_or_default().to_string_lossy()), true, window, cx),
                false => {}
            });
        })
        .detach();
    }

    fn answer(&mut self, delete: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.asking = false;
        window.focus(&self.focus, cx);
        cx.notify();
        if !delete {
            return;
        }
        // (One that ran out keeps its file open for a moment.)
        if let Media::Video(video) = &mut self.media {
            if video.ended {
                video.close();
            }
        }
        let (path, owner) = (self.path.clone(), crate::sys::window::hwnd_of(window));
        let job = faults::background(cx.background_executor(), Code::Delete, {
            let path = path.clone();
            move || {
                let gone = recycle(&[&path], owner).0 == [true];
                (gone, !gone && path.is_file())
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (gone, there) = job.await.unwrap_or((false, true));
            let _ = this.update_in(cx, |view, window, cx| {
                if view.path == path && !there {
                    view.path = neighbour(&path, true).filter(|_| gone).unwrap_or(path);
                    view.load(window, cx);
                }
            });
        })
        .detach();
    }

    /// The window's close button, or another program closes it. Whether it really goes.
    fn closing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(edit) = self.edit.as_ref().filter(|_| self.at_stake().is_some()) else { return true };
        // One that's being saved is finished without its window, which comes back when that fails.
        if edit.saving {
            if let Media::Video(video) = &mut self.media {
                video.rest();
            }
            self.set_closes(true, window);
            crate::sys::window::hide(crate::sys::window::hwnd_of(window));
            return false;
        }
        self.set_closes(true, window);
        crate::sys::window::raise_window(crate::sys::window::hwnd_of(window));
        cx.notify();
        false
    }

    fn set_closes(&mut self, on: bool, window: &Window) {
        self.closes = on;
        say_it_closes(crate::sys::window::hwnd_of(window), on);
    }

    /// The question about an edit that isn't saved: 0 stays, 1 closes without it, 2 saves it first.
    fn answer_close(&mut self, choice: usize, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        match choice {
            0 => {
                self.quits = false;
                self.set_closes(false, window);
            }
            1 if self.closes => window.remove_window(),
            1 => self.drop_edit(),
            _ => {
                self.quits = false;
                self.save_edit(Format::USUAL, window, cx);
            }
        }
        cx.notify();
    }

    /// The type the list marks and Enter takes.
    fn format(&self) -> Format {
        if self.format.possible(|| {}) { self.format } else { Format::USUAL }
    }

    /// A video that stands still lets go of its decoder: playing on opens one there. It stays only as
    /// long as somebody is likely to jump about. (A small video's takes little, and it can have to read the
    /// file from its start to play on.)
    fn video_rests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Media::Video(video) = &self.media {
            video.keep_awake();
        }
        let still = |view: &Self| matches!(&view.media, Media::Video(v) if (view.edit.is_some() || v.large()) && view.scrub.is_none() && v.stands_still() && !v.waiting && !v.closed);
        // (A step to a picture that is there already begins the time anew.)
        let shown = if let Media::Video(v) = &self.media { v.pictures } else { 0 };
        if !still(self) {
            self.rests = None;
        } else if self.rests.as_ref().is_none_or(|(before, _)| *before != shown) {
            self.rests = Some((shown, cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(STAYS).await;
                let _ = this.update(cx, |view, _| {
                    if let (true, Media::Video(video)) = (still(view), &mut view.media) {
                        video.view.rest();
                        video.close();
                    }
                });
            })));
        }
    }

    /// The player's time line is pressed, dragged or let go, at `to` seconds of `length`.
    fn scrubbed(&mut self, press: crate::icons::Press, to: f64, length: f64) {
        use crate::icons::Press;
        let Media::Video(video) = &mut self.media else { return };
        // Not past the end: there is no picture there.
        let to = to.min(last_time(length));
        match press {
            // (Like the 10 s buttons, the player goes on after the end. In the editor a press only chooses the place.)
            Press::Down => self.scrub = Some(video.hold(to, self.edit.is_none())),
            Press::Drag => {
                if let Some(scrub) = &mut self.scrub {
                    if to != scrub.at() {
                        video.drag();
                    }
                    scrub.move_to(to);
                }
            }
            Press::Up => {
                if let Some(mut scrub) = self.scrub.take() {
                    scrub.move_to(to);
                    video.release(scrub);
                }
            }
            Press::Over => {}
        }
    }

    /// A button was pressed.
    fn press(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        if self.leaving {
            return;
        }
        match (act, &mut self.media) {
            _ if self.edit.is_some() => self.edit_action(act),
            (Act::PlayPause, Media::Video(video)) => video.play_pause(),
            (Act::Mute, Media::Video(video)) => {
                video.mute();
                self.muted = video.muted;
            }
            (Act::Back, Media::Video(video)) => video.skip(-10.),
            (Act::Forward, Media::Video(video)) => video.skip(10.),
            (Act::PlayPause | Act::Mute | Act::Back | Act::Forward, _) => {}
            (Act::EditVideo, _) => self.start_edit(window, cx),
            (Act::EditPhoto, _) => edit(&self.path),
            (Act::FullScreen, _) => self.full_screen(window),
            (Act::FileLocation, _) => crate::tasks::show_in_folder(&self.path),
            // (The editor's: pressed in the moment it closed.)
            (Act::Split | Act::Delete | Act::Undo | Act::Redo | Act::Crop | Act::WholePicture | Act::SaveAs | Act::Cancel, _) => {}
        }
        cx.notify();
    }

    /// Fill the screen, or go back to the place before.
    fn full_screen(&mut self, window: &mut Window) {
        if self.leaving {
            return;
        }
        if !window.is_fullscreen() {
            self.place = place_now(window);
        }
        self.look.move_with(None);
        window.toggle_fullscreen();
    }

    /// The question about an edit that isn't saved is up: the window or the editor is to go.
    fn asks_to_close(&self) -> bool {
        (self.closes || self.quits) && self.edit.as_ref().is_some_and(|e| !e.saving)
    }

    /// Why the window can't just go, for Windows to show when it signs out or shuts down.
    fn at_stake(&self) -> Option<&'static str> {
        let edit = self.edit.as_ref().filter(|_| !self.leaving)?;
        if edit.saving {
            return Some("Your edited video is being saved.");
        }
        edit.list.changed().then_some("Your edited video isn't saved yet.")
    }

    /// Windows waits for what is at stake. One that's being saved needs no answer.
    fn hold_sign_out(&self, window: &Window) {
        crate::sys::window::hold_sign_out(crate::sys::window::hwnd_of(window), self.at_stake(), !self.edit.as_ref().is_some_and(|e| e.saving));
    }

    /// Windows signs out: a video that's being saved is finished, and an edit that isn't is kept.
    fn cut_off(&mut self, _: &mut Context<Self>) -> std::future::Ready<()> {
        // (Its saving has ended when no work is left.)
        if let Some(edit) = self.edit.as_ref().filter(|e| e.list.changed() && (!e.saving || crate::working::working())) {
            crate::keptedits::keep(&crate::settings::data_dir(), &self.path, edit.list.state());
        }
        crate::working::finish_work();
        std::future::ready(())
    }

    fn key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The file chosen isn't the one that's still shown.
        if self.leaving {
            return;
        }
        let k = &e.keystroke;
        let plain = !e.is_held && !k.modifiers.modified();
        if self.asking {
            match k.key.as_str() {
                "enter" if plain => self.answer(true, window, cx),
                "escape" if plain => self.answer(false, window, cx),
                _ => {}
            }
            return;
        }
        if self.asks_to_close() {
            match k.key.as_str() {
                "enter" if plain => self.answer_close(2, window, cx),
                "s" if k.modifiers.control && !e.is_held => self.answer_close(2, window, cx),
                "d" if plain => self.answer_close(1, window, cx),
                "escape" if plain => self.answer_close(0, window, cx),
                _ => {}
            }
            return;
        }
        if self.edit.is_some() {
            match k.key.as_str() {
                // The list of file types is open: Escape shuts it, Enter takes the marked one.
                "escape" if plain && menu_open(window) && close_popup(cx) => {}
                "enter" if plain && menu_open(window) && close_popup(cx) => self.save_edit(self.format(), window, cx),
                "escape" if plain && window.is_fullscreen() => self.full_screen(window),
                "escape" if plain => self.edit_action(Act::Cancel),
                "f11" | "f" if plain => self.full_screen(window),
                "space" if plain => self.edit_action(Act::PlayPause),
                "s" if plain => self.edit_action(Act::Split),
                "delete" | "backspace" if plain => self.edit_action(Act::Delete),
                "z" if k.modifiers.control && !k.modifiers.shift => self.edit_action(Act::Undo),
                "y" | "z" if k.modifiers.control => self.edit_action(Act::Redo),
                "left" if !k.modifiers.control => self.edit_step(if k.modifiers.shift { -10. } else { -1. }, e.is_held),
                "right" if !k.modifiers.control => self.edit_step(if k.modifiers.shift { 10. } else { 1. }, e.is_held),
                _ => {}
            }
            cx.notify();
            return;
        }
        // (Ctrl+Alt is AltGr: it types characters.)
        if let Some(key) = zoom::Key::of(&k.key).filter(|_| k.modifiers.control && !k.modifiers.alt) {
            self.zoom_key(key);
            return cx.notify();
        }
        match k.key.as_str() {
            "left" => self.step(false, window, cx),
            "right" => self.step(true, window, cx),
            "escape" if window.is_fullscreen() => self.full_screen(window),
            "f11" | "f" if plain => self.full_screen(window),
            // While the next picture is read, another one is still shown: neither key then.
            "delete" if plain && !self.pictures.waits => {
                self.asking = self.path.is_file();
                // (Gone already: it says so.)
                if self.asking { cx.notify() } else { self.load(window, cx) }
            }
            "c" if k.modifiers.control && !e.is_held && !self.pictures.waits && !is_video(&self.path) && !matches!(self.media, Media::Note(_)) => self.copy(window, cx),
            // While the time line is held: how the video goes on when it's let go.
            "space" if plain && self.scrub.is_some() => self.scrub.iter_mut().for_each(Scrub::pause_or_play),
            key => {
                if let Media::Video(video) = &mut self.media {
                    if key == "space" && plain {
                        video.play_pause();
                        cx.notify();
                    }
                }
            }
        }
    }
}
