//! The installed program, and leaving again.

pub use sharecrab_linux::install::{is_installed_copy, is_packed};
use crate::icons::{ask_buttons, ask_head, check, col, row, set_colours, set_gradients, set_theme};
use crate::sys::window;
use gpui::{prelude::*, px, size, App, Context, Entity, TitlebarOptions, Window, WindowBounds, WindowOptions};
use crate::sys::shutter::{play, ToCard, What};
use crate::takeover::{self, Shows, Updated};
use sharecrab_linux::install as system;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Puts the unpacked package in its place (install.sh). A Sharecrab that runs is replaced too: it ends,
/// with everything saved, and the new one starts.
pub fn install(folder: &Path) -> Result<(), String> {
    my_turn()?;
    let new = !system::is_installed();
    system::install(folder).map_err(|e| format!("Sharecrab couldn't be installed: {e:#}"))?;
    if !crate::native::installed_runs() {
        note(new, true);
        println!("Sharecrab is installed. Start it from the menu of your programs.");
        return Ok(());
    }
    println!("Sharecrab is installed.");
    // (The files are right already, so one that can't be closed doesn't stop the installation. Without a
    // desktop, as in a remote shell, the new one couldn't start.)
    if !has_desktop() {
        note(new, true);
        println!("{AGAIN}");
        return Ok(());
    }
    println!("The one that runs is closing\u{2026}");
    let goes_on = move |card: Option<ToCard>| {
        if let Some(card) = &card {
            card.wait_until_shown();
        }
        let ended = crate::native::end_running();
        // (It saves its settings when it ends.)
        note(new, card.is_none());
        let started = ended && card.map_or_else(|| system::start().is_ok(), start_under);
        println!("{}", if started { "The new Sharecrab runs." } else { AGAIN });
    };
    if crate::sys::over::can() {
        play(What::Install(crate::VERSION.into()), None, move |card| {
            goes_on(Some(card));
            None
        });
    } else {
        goes_on(None);
    }
    Ok(())
}

const AGAIN: &str = "Exit Sharecrab and start it again to use the new one. If it doesn't close, sign out and in again.";

fn has_desktop() -> bool {
    let named = ["WAYLAND_DISPLAY", "DISPLAY"].iter().any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()));
    named && sharecrab_linux::screens::list().is_ok_and(|all| !all.is_empty())
}

/// The installed Sharecrab starts under the shutter of this card, where the one before was.
fn start_under(mut card: ToCard) -> bool {
    card.closed();
    let started = system::start_with(&card.starts()).map(|mut new| {
        card.started(new.id());
        let (since, mut up) = (Instant::now(), None);
        while since.elapsed() < TURN {
            if up.is_none() && crate::native::installed_runs() {
                card.up();
                up = Some(Instant::now());
            }
            if up.is_some_and(|up| up.elapsed() >= STAYS) {
                return true;
            }
            if !matches!(new.try_wait(), Ok(None)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // (It can have ended because another one runs.)
        crate::native::installed_runs()
    });
    let runs = started.unwrap_or(false);
    if !runs {
        card.failed();
    }
    runs
}

/// How long the new one has to run before that is said.
const STAYS: Duration = Duration::from_secs(2);

/// What the installed Sharecrab does at its first start, told through the settings that are there. `shutter`: it
/// shows it itself.
fn note(new: bool, shutter: bool) {
    // (Without any, it finds out itself that it's new.)
    if !crate::settings::data_dir().exists() {
        return;
    }
    let mut s = crate::settings::Settings::load();
    s.shutter_next = shutter;
    // Kept settings can say that Sharecrab was listed to start with the desktop. Removing it took that
    // away, so the first start of a new installation lists it again.
    s.autostart_listed &= !new;
    s.save();
}

/// An installation and an update write the same files beside the program: one after the other, until this
/// program ends.
fn my_turn() -> Result<(), String> {
    let since = Instant::now();
    while !crate::updates::only_setup(&crate::updates::setup_name()) {
        if since.elapsed() > TURN {
            return Err("Sharecrab is being updated right now. Try again in a moment.".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

/// Longer than the other one waits for the Sharecrab that runs to end.
const TURN: Duration = Duration::from_secs(30);

/// Takes Sharecrab away, after a yes in a window unless it was given already.
pub fn uninstall(yes: bool) -> Result<(), String> {
    if yes {
        return remove(false);
    }
    crate::sys::run(|cx| {
        let s = crate::settings::Settings::load();
        set_theme(s.dark_theme);
        set_colours(&s.colour_theme, &s.custom_theme);
        set_gradients(s.gradients);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(window::middle(size(px(460.0), px(280.0)), cx))),
            titlebar: Some(TitlebarOptions { title: Some(LEAVE.into()), ..Default::default() }),
            is_resizable: false,
            ..Default::default()
        };
        let opened = cx.open_window(window::for_desktop(options), |window, cx| leaving(Stage::Asks, window, cx));
        cx.spawn(async move |cx| {
            if let Err(e) = opened.await {
                eprintln!("Sharecrab: the question couldn't be shown: {e}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}

/// `all`: its settings and history too.
fn remove(all: bool) -> Result<(), String> {
    // (Another copy that runs isn't removed. A second question isn't the running Sharecrab.)
    let is_running = |args: &Vec<_>| !crate::viewer::is_viewer(args) && !args.iter().any(|a| a == "--uninstall");
    let runs = system::program().is_ok_and(|exe| arguments_of(&exe).iter().any(is_running));
    if runs && !crate::native::end_running() {
        return Err("Sharecrab is still busy, with an upload for example, or it asks you something in its window. Finish that, then try again.".into());
    }
    take_away(all, |keep| system::uninstall(keep).map_err(|e| format!("Couldn't remove Sharecrab: {e:#}")))
}

/// Nothing of the person's goes before `uninstall` has worked: it stops at a "no" to the password question.
fn take_away(all: bool, uninstall: impl FnOnce(&[PathBuf]) -> Result<(), String>) -> Result<(), String> {
    // (A recording that broke off is kept like any other: its pictures are among the files for a while.)
    let keep = if all { Vec::new() } else { crate::unfinished::needed().unwrap_or_default() };
    uninstall(&keep)?;
    if all {
        crate::unfinished::give_up_all();
        // (The folder goes too when nothing else is in it.)
        let _ = std::fs::remove_dir(crate::settings::remove_own_files());
    }
    Ok(())
}

const LEAVE: &str = "Uninstall Sharecrab";

/// The question, and then what came of it.
struct Leaving {
    all: bool,
    stage: Stage,
}

enum Stage {
    Asks,
    Works,
    Done(Result<(), String>),
}

/// (The program ends with this window, and the removal with the program: it stays until that is done.)
fn leaving(stage: Stage, window: &mut Window, cx: &mut App) -> Entity<Leaving> {
    let view = cx.new(|_| Leaving { all: false, stage });
    let weak = view.downgrade();
    window::on_closing(window, cx, move |_, cx| weak.read_with(cx, |view, _| !matches!(view.stage, Stage::Works)).unwrap_or(true));
    view
}

impl Render for Leaving {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.stage {
            Stage::Asks => {
                let tick = cx.listener(|view, on: &bool, _, cx| {
                    view.all = *on;
                    cx.notify();
                });
                let answer = cx.listener(|view, yes: &bool, window, cx| {
                    if !yes {
                        return window.remove_window();
                    }
                    view.stage = Stage::Works;
                    cx.notify();
                    // (The running Sharecrab can take a while to end.)
                    let all = view.all;
                    let gone = cx.background_executor().spawn(async move { remove(all) });
                    cx.spawn(async move |view, cx| {
                        let gone = gone.await;
                        let _ = view.update(cx, |view, cx| {
                            view.stage = Stage::Done(gone);
                            cx.notify();
                        });
                    })
                    .detach();
                });
                col()
                    .child(ask_head("\u{E74D}", "Uninstall Sharecrab?", "Your pictures and recordings are kept."))
                    .child(row().justify_center().mt(px(10.0)).child(check("all", self.all, "Remove settings, history, logs and model", move |on, w, cx| tick(&on, w, cx))))
                    .child(ask_buttons(&[("Cancel", false), ("Uninstall", true)], move |k, w, cx| answer(&(k == 1), w, cx)))
            }
            Stage::Works => col().child(ask_head("\u{E74D}", "Removing Sharecrab\u{2026}", "")),
            Stage::Done(done) => {
                let (icon, title, says) = match done {
                    Ok(()) => ("\u{E930}", "Sharecrab is removed", "Your pictures and recordings were kept."),
                    Err(why) => ("\u{E783}", "Sharecrab is still installed", why.as_str()),
                };
                col().child(ask_head(icon, title, says.to_string())).child(ask_buttons(&[("Close", true)], |_, window, _| window.remove_window()))
            }
        };
        let page = crate::titlebar::sheet().flex().flex_col().justify_center().p(px(20.0)).child(body);
        window::framed(LEAVE, crate::titlebar::Bar::Other, page, window)
    }
}

/// After a "no" at the password question everything is still there, also what a next start can finish.
#[cfg(test)]
#[test]
fn a_no_keeps_a_gif_that_broke_off() {
    use crate::unfinished::{note, About, Gif};
    if crate::oldfiles::in_a_folder_of_its_own("sys::linux::install::a_no_keeps_a_gif_that_broke_off").is_none() {
        return;
    }
    let kept = crate::os::files::working_folder().join("sharecrab-gif-1.tmp");
    std::fs::write(&kept, b"pictures").unwrap();
    let gif = Some(Gif { kept: kept.to_string_lossy().into_owned(), dither: true, near: false, half: None });
    // (Its pictures are there, so the note stays.)
    drop(note(&About { path: "film.gif".into(), gif, ..Default::default() }));
    assert!(take_away(true, |_| Err("no".into())).is_err());
    assert!(kept.is_file());
}

/// Closing the window during the removal would stop it half way.
#[cfg(test)]
#[test]
fn the_window_stays_during_the_removal() {
    use crate::locks::Mutex;
    static LEFT: Mutex<Vec<bool>> = Mutex::new(Vec::new());
    gpui::Application::new_inaccessible(gpui_platform_linux::current_platform(true)).run(|cx| {
        cx.spawn(async |cx| {
            for stage in [Stage::Works, Stage::Asks, Stage::Done(Ok(()))] {
                let opened = cx.update(|cx| cx.open_window(WindowOptions::default(), |window, cx| leaving(stage, window, cx)));
                let opened = opened.await.unwrap();
                let hwnd = opened.update(cx, |_, window, _| window::hwnd_of(window)).unwrap();
                window::close_asked(hwnd, cx);
                LEFT.lock().unwrap().push(opened.update(cx, |_, _, _| ()).is_ok());
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    assert_eq!(*LEFT.lock().unwrap(), [true, false, false]);
}

/// What each running copy of this program file was started with, but this one.
pub fn arguments_of(exe: &Path) -> Vec<Vec<std::ffi::OsString>> {
    use std::os::unix::ffi::OsStringExt;
    let of = |id: u32| {
        // Each one ends with a zero byte, the program's name is the first.
        let line = std::fs::read(format!("/proc/{id}/cmdline")).ok()?;
        Some(line.strip_suffix(&[0]).unwrap_or(&line).split(|b| *b == 0).skip(1).map(|a| std::ffi::OsString::from_vec(a.to_vec())).collect())
    };
    copies_of(exe).into_iter().filter_map(of).collect()
}

/// The processes that run this program file, but this one.
pub fn copies_of(exe: &Path) -> Vec<u32> {
    use std::os::unix::ffi::OsStrExt;
    let exe = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    let me = std::process::id();
    // (Only the numbers are programs: "self" and "thread-self" there are this one again.)
    let programs = std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|p| p.file_name().to_str()?.parse().ok());
    let is_copy = |id: &u32| {
        let Ok(runs) = std::fs::read_link(format!("/proc/{id}/exe")) else { return false };
        // (Said behind the path of a program whose file was replaced.)
        let runs = runs.as_os_str().as_bytes();
        *id != me && runs.strip_suffix(b" (deleted)").unwrap_or(runs) == exe.as_os_str().as_bytes()
    };
    programs.filter(is_copy).collect()
}

#[cfg(test)]
#[test]
fn only_other_programs_are_found() {
    let mine: Vec<_> = std::env::args_os().skip(1).collect();
    let me = std::env::current_exe().unwrap();
    // (Other programs may sleep too, but not this long.)
    let mut other = std::process::Command::new("/bin/sleep").arg("61.25").spawn().unwrap();
    let right = || !arguments_of(&me).contains(&mine) && arguments_of(Path::new("/bin/sleep")).contains(&vec!["61.25".into()]);
    // (A program that is just starting has the name and arguments of the one that starts it, or none yet.)
    let since = Instant::now();
    let mut done = right();
    while !done && since.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
        done = right();
    }
    other.kill().unwrap();
    other.wait().unwrap();
    assert!(done, "it found itself, or not the other one");
}

/// Videos other copies play hold nothing here: a running program's file can be replaced.
pub fn held_by_videos() -> bool {
    false
}

pub fn close_videos() -> bool {
    true
}

// ---------------------------------------------------------------- update

/// How a downloaded package is named here: before its version and after it. The version that wrote it and the one that
/// it brings must agree on this, so it is the same name for a package that is packed with xz.
pub const SETUP: (&str, &str) = ("sharecrab-", SETUP_ENDS[1]);
/// The ends of its name on a release, in small letters, the best one first. (Version 0.5.0 only knows the last one.)
pub const SETUP_ENDS: [&str; 2] = if cfg!(target_arch = "aarch64") { ["-linux-aarch64.tar.xz", "-linux-aarch64.tar.gz"] } else { ["-linux-x86_64.tar.xz", "-linux-x86_64.tar.gz"] };
/// What a package can begin with.
pub const SETUP_STARTS: &[&[u8]] = &system::STARTS;
pub const NO_SETUP: &str = "the download isn't a package for Linux";

/// Unpacks a downloaded package, and starts the program in it.
pub fn starts(package: &Path) -> Result<std::process::Command, String> {
    // (The fingerprint was saved with it: `updates::download`.)
    let sum = std::fs::read_to_string(format!("{}.sha256", package.display())).map_err(|e| e.to_string())?;
    let folder = system::unpack(package, &sum).map_err(|e| format!("{e:#}"))?;
    let mut program = std::process::Command::new(folder.join("sharecrab"));
    if let Some(began) = crate::sys::cardpicture::since() {
        program.env(CARD_BEGAN, began.to_string());
    }
    Ok(program)
}

/// When the C and the waves of the card began to move that the Sharecrab before shows, in milliseconds since 1970: its update
/// goes on from there. (Version 0.5.0 doesn't tell it.)
const CARD_BEGAN: &str = "SHARECRAB_CARD_BEGAN";

pub fn card_began() -> Option<[Instant; 2]> {
    let began = std::env::var(CARD_BEGAN).ok()?.parse().ok()?;
    let ago = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH + Duration::from_millis(began)).ok()?;
    Some([Instant::now().checked_sub(ago)?; 2])
}

/// The installed Sharecrab, and the unpacked package that takes its place.
struct Taking {
    exe: PathBuf,
    folder: PathBuf,
    /// What shows it, if anything does.
    card: Option<ToCard>,
}

impl takeover::Place for Taking {
    fn exe(&self) -> &Path {
        &self.exe
    }
    fn prepare(&self) -> Result<(), String> {
        system::prepare(&self.folder).map_err(|e| format!("Couldn't copy Sharecrab into its folder: {e:#}"))
    }
    fn close(&self) -> Result<(), String> {
        if let Some(card) = &self.card {
            card.wait_until_shown();
        }
        if !crate::native::end_running() {
            return Err("Sharecrab is still busy, or it asks you something in its window.".into());
        }
        if let Some(card) = &self.card {
            card.closed();
        }
        Ok(())
    }
    fn put_in(&self) -> Result<(), String> {
        system::put_in(&self.folder).map_err(|e| format!("Couldn't put the new Sharecrab in its place: {e:#}"))
    }
    fn runs(&self) -> bool {
        crate::native::installed_runs()
    }
    fn settle(&self) -> Result<(), String> {
        system::settle().map_err(|e| format!("The desktop couldn't be told about the new Sharecrab: {e:#}"))
    }
}

/// The unpacked package that this program came with.
fn package() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// The program of a downloaded package puts itself beside the installed one.
pub fn prepare() -> Result<(), String> {
    my_turn()?;
    system::prepare(&package().ok_or("The package is gone.")?).map_err(|e| format!("{e:#}"))
}

/// The program of a downloaded package takes the installed one's place (see `takeover::update`). Asked for with
/// "Install now", without arguments: on a card, from which the new one's window comes.
pub fn update(args: &'static [&'static str]) -> Result<(), String> {
    let folder = package().ok_or("The package is gone.")?;
    let exe = system::program().map_err(|e| format!("{e:#}"))?;
    // (Its name without the version is the folder's in the package.)
    let from = PathBuf::from(format!("{}.tar.gz", folder.display()));
    let version = crate::updates::release_of_setup(&from).unwrap_or_else(|| crate::VERSION.into());
    let work = move |card: Option<ToCard>| {
        let taking = Taking { exe, folder, card: card.clone() };
        let done = match card {
            Some(card) => takeover::update(&taking, &from, args, card),
            None => takeover::update(&taking, &from, args, ()),
        };
        takeover::log(&from, &done);
        let _ = system::remove_unpacked();
        done
    };
    if !args.is_empty() || !crate::sys::over::can() {
        return match work(None) {
            Updated::Runs => Ok(()),
            Updated::PutBack(e) | Updated::Not(e) => Err(e),
        };
    }
    let (tell, told) = std::sync::mpsc::channel();
    let was = crate::settings::Settings::load().after_update_window;
    play(What::Update(version), was, move |card| {
        let (said, shown) = match work(Some(card)) {
            Updated::Runs => (Ok(()), None),
            Updated::PutBack(e) => (Err(e), None),
            Updated::Not(e) => (Err(e.clone()), Some(e)),
        };
        let _ = tell.send(said);
        shown
    });
    told.recv().unwrap_or_else(|_| Err("The update stopped.".into()))
}

/// An update that was stopped after its swap is brought to its end.
pub fn finish_update() {
    if let Ok(exe) = system::program() {
        takeover::finish(&Taking { exe, folder: PathBuf::new(), card: None });
    }
}

pub mod associations {
    //! Opening pictures and videos from the file manager: Sharecrab is offered for them, and the person
    //! chooses there, or in the desktop's settings.
    use crate::viewer::{IMAGES, VIDEOS};
    use sharecrab_linux::viewer;

    /// The desktop's names for the kinds of files the viewer opens.
    fn kinds() -> Vec<&'static str> {
        let mut all: Vec<_> = IMAGES.iter().chain(VIDEOS).flat_map(|ext| kinds_of(ext)).copied().collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// (As they stand in the list that desktops share, shared-mime-info.)
    fn kinds_of(ext: &str) -> &'static [&'static str] {
        match ext {
            "png" => &["image/png"],
            "apng" => &["image/apng", "image/vnd.mozilla.apng"],
            "jpg" | "jpeg" | "jfif" => &["image/jpeg"],
            "bmp" => &["image/bmp"],
            "gif" => &["image/gif"],
            "webp" => &["image/webp"],
            "tif" | "tiff" => &["image/tiff"],
            "ico" => &["image/vnd.microsoft.icon"],
            "tga" => &["image/x-tga"],
            "ppm" => &["image/x-portable-pixmap"],
            "pgm" => &["image/x-portable-graymap"],
            "pbm" => &["image/x-portable-bitmap"],
            "pam" | "pnm" => &["image/x-portable-anymap"],
            "qoi" => &["image/qoi"],
            "hdr" => &["image/vnd.radiance"],
            "exr" => &["image/x-exr"],
            "dds" => &["image/x-dds"],
            "svg" => &["image/svg+xml"],
            "avif" => &["image/avif"],
            "jxl" => &["image/jxl"],
            "mp4" | "m4v" => &["video/mp4"],
            "mov" => &["video/quicktime"],
            "mkv" => &["video/x-matroska"],
            "3gp" => &["video/3gpp"],
            "webm" => &["video/webm"],
            "wmv" => &["video/x-ms-wmv"],
            "avi" => &["video/vnd.avi", "video/x-msvideo"],
            "mpg" | "mpeg" => &["video/mpeg"],
            "m2ts" => &["video/mp2t"],
            // Desktops have no name for the others ("ff").
            _ => &[],
        }
    }

    pub fn registered() -> bool {
        viewer::is_offered()
    }

    pub fn needs_upgrade() -> bool {
        !viewer::is_offered_for(&kinds())
    }

    /// (Only the installed program can be started from the file manager.)
    pub fn toggle(on: bool) -> bool {
        if !super::is_installed_copy() {
            return true;
        }
        let done = viewer::offer(&if on { kinds() } else { Vec::new() });
        done.inspect_err(|e| crate::applog::line(&format!("Error: the viewer couldn't be offered for files: {e:#}"))).is_ok()
    }

    pub fn restore_guide() -> Option<String> {
        None
    }

    #[cfg(test)]
    #[test]
    fn each_kind_of_file_has_a_name() {
        let without: Vec<_> = IMAGES.iter().chain(VIDEOS).filter(|ext| kinds_of(ext).is_empty()).collect();
        assert_eq!(without, [&"ff"]);
    }
}
