#![windows_subsystem = "windows"]
//! Sharecrab: a small, fast screen capture and sharing tool.

mod action;
mod actions;
mod analyze;
mod area;
mod audio;
mod applog;
mod backup;
mod bgremove;
mod capture;
mod cloud;
mod codes;
mod colours;
mod clock;
mod convert;
mod colorpick;
#[cfg(windows)]
mod compare;
mod cutlist;
mod dates;
mod editor;
mod encode;
mod every;
use editor::photo_edit;
use sharecrab_cores as cores;
/// The parts that each system has its own of.
use sys::{autostart, dragout, install, native, opener, toast};
use os::locks;
use os::ping;
/// The parts that only Windows has.
#[cfg(windows)]
use sys::{livepick, mechcheck, recbar, screens, scrollui};
#[cfg(windows)]
use install::setup;
#[cfg(windows)]
mod release_check {
    //! Exercise the packaged executable without opening windows or changing settings.
    use crate::{playback, scroll::Stitch};
    use image::{imageops::crop_imm, Rgba, RgbaImage};
    use std::ffi::OsStr;
    use std::path::Path;

    pub fn check() -> i32 {
        let mut args = std::env::args_os().skip(2);
        if args.next().as_deref() != Some(OsStr::new(crate::VERSION))
            || args.next().as_deref() != option_env!("SHARECRAB_REPO").map(OsStr::new)
        {
            return 10;
        }
        // Started by a setup: it holds the very program that was meant.
        if args.next().is_some_and(|sum| !sum.eq_ignore_ascii_case(crate::updates::own_sha256())) { return 17; }
        if !crate::ui::capture_review::self_check() { return 14; }
        // From its very start the program sees every screen's own pixels (build.rs). Set later, the
        // helper's window could be made before it, and captures came out too small and zoomed in.
        let own_pixels = unsafe {
            use windows_sys::Win32::UI::HiDpi::{GetAwarenessFromDpiAwarenessContext, GetThreadDpiAwarenessContext, DPI_AWARENESS_PER_MONITOR_AWARE};
            GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext()) == DPI_AWARENESS_PER_MONITOR_AWARE
        };
        if !own_pixels { return 15; }
        let page = RgbaImage::from_fn(144, 300, |x, y| {
            Rgba([x as u8, y as u8, (y / 4) as u8, 255])
        });
        let frame = |y| crop_imm(&page, 0, y, 144, 150).to_image();
        let mut stitched = Stitch::new(frame(75));
        for y in [0, 60, 120, 150] {
            if stitched.add(frame(y)).is_none() {
                return 11;
            }
        }
        if stitched.finish() != page {
            return 12;
        }
        for ext in ["mp4", "mkv"] {
            let input = format!("tests/media/b-frames.{ext}");
            let (mut frames, mut samples) = (0, 0);
            let result = playback::play(Path::new(&input), 0., |_, output| {
                match output {
                    playback::Output::Picture {width: 160, height: 96, ..} => frames += 1,
                    playback::Output::Sound(audio) => samples += audio.samples.len(),
                    _ => {}
                }
                true
            });
            if result.is_err() || frames != 24 || samples < 46000 {
                return 13;
            }
        }
        if !crate::textread::check() { return 16; }
        0
    }
}
use install::associations;
mod extras;
mod faults;
mod fetch;
mod folders;
mod frames;
mod frozen;
mod gamecap;
mod held;
mod geo;
mod glass;
mod gifrec;
mod gpu;
mod hardware;
mod history;
mod hosts;
mod icons;
mod imgtools;
mod inspect;
mod jpegcodes;
mod keptedits;
mod keeper;
#[cfg(any(windows, test))]
mod keypictures;
mod keptthumbs;
mod letters;
mod kinds;
mod logreport;
mod mf;
mod monitortest;
mod movefiles;
mod namecount;
mod naming;
mod netmon;
mod newer;
mod pace;
mod photos;
mod picturefiles;
mod plaintext;
mod pngfile;
mod playback;
mod nav;
mod ocr;
mod os;
mod outgoing;
#[cfg(test)]
mod oldfiles;
mod onscreen;
mod overlays;
mod ownreaders;
mod rec_native;
mod replay;
mod safecopy;
mod rescue;
mod restored;
mod savefile;
mod record;
#[cfg(test)]
mod rules;
mod scroll;
mod scrollcap;
mod setsearch;
mod settings;
mod shares;
mod shutter;
mod shrink;
mod signs;
mod sqlite_read;
#[cfg(windows)]
mod soundtracks;
mod squeeze;
mod speaker;
mod sound;
mod strip;
mod stats;
mod stats_filter;
mod stepnumbers;
mod style;
mod sums;
mod sys;
mod tables;
mod sharex_import;
mod takeover;
mod tasks;
mod testimage;
mod textindex;
mod textread;
mod textsearch;
mod thumbqueue;
mod thumbs;
mod timeline;
mod titlebar;
mod toolpage;
mod traymenu;
mod ui;
mod updates;
mod movie;
mod mixfirst;
mod mp4file;
#[cfg(windows)]
mod reading;
mod mp4meta;
mod marks;
mod matroska;
mod mkvcues;
mod mp4read;
mod unfinished;
mod units;
mod upload;
mod videothumb;
#[cfg(test)]
mod oddvideos;
#[cfg(test)]
#[cfg_attr(not(windows), allow(dead_code))]
mod testvideos;
mod videoedit;
mod vidtools;
mod viewer;
mod waves;
mod webcam;
mod webpfile;
mod working;
mod zoom;

use crate::locks::Mutex;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};

/// With SHARECRAB_TRACE set: write how long each start-up step took to sharecrab-start.log in
/// the temp folder (for finding slow starts). Does nothing otherwise.
pub fn trace(step: &str) {
    use std::sync::OnceLock;
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    let start = *START.get_or_init(std::time::Instant::now);
    if std::env::var_os("SHARECRAB_TRACE").is_none() {
        return;
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("sharecrab-start.log")) {
        let _ = writeln!(f, "{:>7} ms  {step}", start.elapsed().as_millis());
    }
}

/// Start-up timing run for the ShareX comparison: hidden, no tray or hotkeys, closes after the
/// first frame.
/// When this process started (for the log's start-up time).
/// The name this copy shows: "DevSharecrab" for the builder's test build, so it can be told apart
/// from the installed Sharecrab (which is the release build, and keeps the plain name).
/// The version this build is: the release tag it was published as ("0.1-beta10", set by the
/// publishing script), else the one in Cargo.toml. One number everywhere: About, the installer,
/// Settings > Apps, the log.
pub const VERSION: &str = match option_env!("SHARECRAB_VERSION") {
    Some(v) if !v.is_empty() => v,
    _ => env!("CARGO_PKG_VERSION"),
};

pub const APP_NAME: &str = if cfg!(debug_assertions) { "DevSharecrab" } else { "Sharecrab" };

pub static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

pub static BENCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How a run ends: what went wrong is printed, and the exit code isn't 0.
type Ended = Result<(), String>;

fn main() -> Ended {
    settings::ask(settings::System { offers: sys::offers, key_free: native::hotkey_free });
    // (Until it's known that this is Sharecrab itself, and not one of its windows with a program of its own.)
    rescue::watch_over(true);
    #[cfg(target_os = "linux")]
    sys::start();
    icons::in_program(icons::Program {
        theme: || {
            let saved = settings::Settings::load();
            (saved.colour_theme, saved.custom_theme, saved.colour_blind)
        },
        open: tasks::open_url,
    });
    #[cfg(windows)]
    if let Some(code) = native::adminkeys::command() {
        std::process::exit(code);
    }
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-review-input")) {
        std::process::exit(ui::capture_review::check_input());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--capture-review")) {
        ui::capture_review::run();
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--read-text")) {
        textread::serve();
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--read-qr")) {
        extras::serve_qr();
        return Ok(());
    }
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(sys::bgremove::RUN_MODEL)) {
        std::env::args_os().nth(2).into_iter().for_each(|model| sys::bgremove::serve(&PathBuf::from(model)));
        return Ok(());
    }
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--release-check")) {
        std::process::exit(release_check::check());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--view")) {
        if let Some(path) = std::env::args_os().nth(2) {
            let more = |i| std::env::args_os().nth(i).and_then(|a| a.into_string().ok()).unwrap_or_default();
            viewer::run(PathBuf::from(path), more(3).parse().ok(), &more(4), more(5) == viewer::FULL);
        }
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--decode")) {
        return std::env::args_os().nth(2).map_or(Ok(()), |path| picturefiles::decode_for_other(&PathBuf::from(path), std::env::args_os().skip(3)).map_err(|e| e.to_string()));
    }
    // A file manager can also launch an executable directly with a single file argument.
    if std::env::args_os().len() == 2 {
        if let Some(path) = std::env::args_os().nth(1).map(PathBuf::from).filter(|p| viewer::known(p)) {
            viewer::run(path, None, "", false);
            return Ok(());
        }
    }
    // `--edit <picture>` (the viewer's Edit): opened in the running Sharecrab's editor, or in this one.
    let edit = (std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--edit"))).then(|| std::env::args_os().nth(2)).flatten().map(PathBuf::from);
    if edit.as_ref().is_some_and(|p| native::edit_in_running(p)) {
        return Ok(());
    }
    trace("process started");
    // (A name can be in letters that no text can have.)
    let args: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    // `--compare <report.md> [--start-sharex]`: run the ShareX comparison and write the report.
    // The test build only (not part of what's published).
    #[cfg(windows)]
    if let Some(i) = args.iter().position(|a| cfg!(debug_assertions) && a == "--compare") {
        let out = args.get(i + 1).filter(|a| !a.starts_with("--")).map(PathBuf::from).unwrap_or_else(|| settings::data_dir().join("ShareX comparison.md"));
        let report = compare::run(args.iter().any(|a| a == "--start-sharex"), args.iter().any(|a| a == "--on-screen"), &|_| {});
        let _ = std::fs::write(&out, report.markdown());
        return Ok(());
    }
    // `--check-mechanics <report.md>`: measure the build against ShareX's values (mechanics.json).
    #[cfg(windows)]
    if let Some(i) = args.iter().position(|a| a == "--check-mechanics") {
        let out = args.get(i + 1).map(PathBuf::from).unwrap_or_else(|| settings::data_dir().join("MECHANICS-CHECK.md"));
        let sheet = args.get(i + 2).map(PathBuf::from);
        let r = mechcheck::run(sheet.as_deref());
        let _ = std::fs::write(&out, r.markdown());
        if let Some(sheet) = sheet {
            let _ = r.annotate(&sheet);
        }
        return Ok(());
    }
    // An update starts a new program once with this before it takes the old one's place.
    if args.iter().any(|a| a == "--version") {
        println!("{APP_NAME} {VERSION}");
        return Ok(());
    }
    if let Some(r) = edit.is_none().then(|| install_or_uninstall(&args)).flatten() {
        return r;
    }
    let bench = args.iter().any(|a| a == "--bench-start");
    BENCH.store(bench, std::sync::atomic::Ordering::SeqCst);
    if bench {
        // The comparison closes this copy once timed; never linger if it doesn't.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(20));
            std::process::exit(0);
        });
    }
    let mut shot: Option<PathBuf> = None;
    let mut minimized = bench;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--screenshot" if cfg!(windows) && i + 1 < args.len() => {
                shot = Some(PathBuf::from(&args[i + 1]));
                i += 1;
            }
            // Started with Windows: in the tray, unless "Start in the tray" is off (then the
            // window opens, centered). After an update installed by itself, the window opens
            // to say what's new, unless a game is already in front.
            "--minimized" => {
                let s = settings::Settings::load();
                let news = s.update_installed.is_some() && gamecap::fullscreen_foreground().is_none();
                minimized = minimized || (s.start_in_tray && !news);
            }
            // Always in the tray (the builder's own restarts of its test copy).
            "--tray" => minimized = true,
            _ => {}
        }
        i += 1;
    }

    if let Some(says) = action::unknown_word(&args) {
        // (There is no console to print it to.)
        #[cfg(windows)]
        sys::last_word(&says);
        return Err(says);
    }
    let asked = action::asked_action(&args);
    // No window comes with a command.
    minimized |= asked.is_some();
    if edit.is_some() {
        minimized = true; // Only the editor's window comes up.
    }
    // Started by the person: the running Sharecrab shows its window. Started for the tray, by
    // Windows or by an update: it stays out of sight (nothing may come up over a game).
    let quiet_start = minimized || args.iter().any(|a| a == "--after-update" || a == "--minimized" || a == "--tray");
    if shot.is_none() && !bench {
        if let Err(says) = rescue::wait_for_the_old(&args, quiet_start && edit.is_none(), asked.is_some()) {
            sys::last_word(&says);
            return Err(says);
        }
    }
    let runs = if shot.is_none() && !bench { native::signal_existing_instance(!quiet_start) } else { Ok(false) };
    if runs.inspect_err(|says| _ = sys::last_word(says))? {
        // That copy can still be starting: the picture or the command waits for it.
        let told = || edit.as_ref().is_none_or(|p| native::edit_in_running(p)) && asked.is_none_or(native::run_in_running);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while !told() {
            if std::time::Instant::now() > until {
                let says = format!("The {} that runs doesn't answer. Close it in its tray menu, or end it, and try again.", APP_NAME);
                sys::last_word(&says);
                return Err(says);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        return Ok(());
    }
    // Nothing is installed without the person saying so ("Install now" on the About page).
    // Started again by an update, its downloads are cleared whether it worked or not.
    if shot.is_none() && !bench && args.iter().any(|a| a == "--after-update") {
        updates::clear();
    }
    if shot.is_none() && !bench {
        updates::tidy();
    }

    // It always opens in the middle of the screen (once closed with X too: see native::show_main).
    let mut opens = ui::Opens::Centered;
    if if shot.is_some() { std::env::var_os("SHARECRAB_PREVIEW_HIDDEN").is_some() } else { minimized } {
        opens = ui::Opens::Hidden;
    } else if shot.is_none() && args.iter().any(|a| a == "--after-update") {
        // Restarted by "Install now": open where the window was, at the same size.
        let mut s = settings::Settings::load();
        if let Some(p) = s.after_update_window.take().filter(|p| p.len() >= 5 && p[2] >= 200.0 && p[3] >= 150.0) {
            opens = ui::Opens::At(p, s.after_update_page.take());
            s.save();
        }
    }

    if let Some(under) = sys::under::Under::from_arguments(&args).filter(|_| !matches!(opens, ui::Opens::Hidden)) {
        opens = ui::Opens::Under(under, if let ui::Opens::At(_, page) = opens { page } else { None });
    }

    let _ = STARTED.set(std::time::Instant::now());
    // (On Windows the setup shows the shutter of a first start.)
    #[cfg(target_os = "linux")]
    if shot.is_none() && !bench {
        sys::shutter::first_start(!matches!(opens, ui::Opens::Hidden), matches!(opens, ui::Opens::Under(..)));
    }
    #[cfg(target_os = "linux")]
    sys::files::keep_private();
    let mut settings = settings::Settings::load();
    if shot.is_none() && !bench {
        history::take_over(&sys::files::working_folder().join("Sharecrab").join("history.jsonl"), &history::path());
    }
    settings::set_internal_viewer(settings.internal_viewer);
    applog::set_enabled(!settings.disable_logging && shot.is_none() && !bench);
    rescue::watch_over(false);
    applog::line("Sharecrab starting.");
    applog::line(&format!("Version: {}", crate::VERSION));
    applog::line(&format!("Build: {}", if cfg!(debug_assertions) { "Debug" } else { "Release" }));
    applog::line(&format!("Command line: {}", args.join(" ")));
    applog::line(&format!("Personal path: {}", settings::data_dir().display()));
    applog::line(&format!("Operating system: {}", os::pc::name()));
    trace("settings loaded");
    // (Not the test build: starting with Windows and Print Screen stay the installed one's.)
    if shot.is_none() && !bench && !cfg!(debug_assertions) {
        // First start: appear in Task Manager's Startup apps, switched on (starting in the tray).
        // After that only the program's path is kept current; the on/off choice is the person's.
        let listed = autostart::ensure_listed(!settings.autostart_listed);
        // Also once, before the hotkeys are registered: switch off Windows' "Print screen key
        // opens screen capture" so Print Screen reaches Sharecrab. Later changes are the person's
        // (Settings, or the same switch in Windows Settings).
        let claim = cfg!(windows) && !settings.print_screen_claimed;
        #[cfg(windows)]
        if claim {
            autostart::set_print_screen_free(true);
        }
        if settings.autostart_listed != listed || claim {
            settings.autostart_listed = listed;
            settings.print_screen_claimed |= claim;
            settings.save();
        }
    }
    let (tx, rx) = mpsc::channel();
    let shared = Arc::new(tasks::Shared {
        settings: Mutex::new(settings),
        tx: Mutex::new(tx),
        wake: Default::default(),
    });
    tasks::is_shared(&shared);
    if shot.is_none() && !bench {
        // (Not work to finish at the end: a folder in the network can take its time.)
        let s = shared.settings();
        std::thread::spawn(move || {
            if s.replay_hotkey_added {
                replay::clean_up(&s);
            }
            let mut dirs = tasks::latest_folders(&s);
            dirs.extend([folders::data_dir(), safecopy::dir()]);
            dirs.iter().for_each(|dir| tasks::clean_half_saved(dir));
        });
    }
    if let (true, Some(v)) = (args.iter().any(|a| a == "--after-update"), shared.settings().update_failed) {
        faults::report(faults::Code::Update, format!("Sharecrab {v} couldn't be installed."));
    }
    let mut left = shared.settings.lock().map(|mut s| std::mem::take(&mut s.at_next_start)).unwrap_or_default();
    if shot.is_none() && !bench {
        if !left.is_empty() {
            shared.settings().save();
        }
        rescue::left_over().into_iter().for_each(|f| shared.send(tasks::Event::Fault(f)));
        // (A video's drive can take its time.)
        std::thread::spawn(move || {
            left.extend(keptedits::news(&settings::data_dir()));
            left.extend(settings::unsaid());
            if !left.is_empty() {
                faults::say(left.join(" "));
            }
        });
    }
    // Tray icon and hotkeys first: right after sign-in Windows can take a while to get the
    // graphics going, and Print Screen should work during that time already.
    if shot.is_none() && !bench {
        native::spawn(shared.clone());
        let to = shared.clone();
        working::spawn_as(faults::Code::Record, move || {
            record::finish_broken_off(&to);
            if let Some(needed) = unfinished::needed() {
                tasks::clean_working_files(&sys::files::working_folder(), &needed);
            }
        });
        updates::start(shared.clone(), !minimized);
        viewer::open_here(shared.clone());
        if let Some(action) = asked {
            native::run(action, false);
        }
    }
    if let Some(p) = edit {
        shared.send(tasks::Event::EditFile(p));
    }
    trace("opening the window");
    crate::sys::run(move |cx| ui::start(cx, shared, rx, shot, opens));
    Ok(())
}

/// `--install <unpacked package>`, `--uninstall [--yes]`, `--quit`, and what an update runs. None: start normally.
#[cfg(target_os = "linux")]
fn install_or_uninstall(args: &[String]) -> Option<Ended> {
    let has = |a: &str| args.iter().any(|x| x == a);
    // The card and the shutter beside a first start.
    if sys::shutter::is_beside(args).is_some() {
        return Some(Ok(()));
    }
    if has("--quit") {
        return Some(if native::end_running() { Ok(()) } else { Err("Sharecrab is still running.".into()) });
    }
    if let Some(folder) = args.iter().position(|a| a == "--install").and_then(|i| args.get(i + 1)) {
        return Some(install::install(folder.as_ref()));
    }
    // The program of a downloaded update, still in its unpacked package.
    if has("--prepare") && !install::is_installed_copy() {
        return Some(install::prepare());
    }
    if has("--update") && !install::is_installed_copy() {
        if !updates::only_setup(&updates::setup_name()) {
            return Some(Ok(()));
        }
        applog::set_enabled(!settings::Settings::load().disable_logging);
        return Some(install::update(if has("--tray") { &["--tray"] } else { &[] }));
    }
    has("--uninstall").then(|| install::uninstall(has("--yes")))
}

/// Installing from the download, and uninstalling (see install.rs). None: start normally.
#[cfg(windows)]
fn install_or_uninstall(args: &[String]) -> Option<Ended> {
    let has = |a: &str| args.iter().any(|x| x == a);
    let quiet = has("--quiet");
    let preview = std::env::var("SHARECRAB_PREVIEW_WINDOW").ok();
    let shot = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1)).map(PathBuf::from);
    let mode = match preview.as_deref() {
        Some("installer" | "installing" | "installed" | "setup-flow") if shot.is_some() => install::Mode::Install,
        Some("uninstaller" | "uninstall-blocked" | "uninstalled") if shot.is_some() => install::Mode::Uninstall,
        Some("update-installing") if shot.is_some() => {
            setup::run_update("0.4.3".into(), |_| takeover::Updated::Runs, shot);
            return Some(Ok(()));
        }
        _ if has("--uninstall") => {
            // The installed program can't delete itself: a temp copy does the work.
            if install::is_installed_copy() && sys::uninstallcopy::uninstall_from_temp(args) {
                return Some(Ok(()));
            }
            let listed = || install::is_installed_copy() && autostart::reg::get_string(&install::Places::standard().uninstall_key, "DisplayVersion").is_some();
            let was = listed();
            let done = if quiet { install::uninstall(&install::Places::standard(), false).map(drop) } else { wizard(install::Mode::Uninstall, shot) };
            // (No copy in the temp folder could be made, so this one did the work. It goes too, when it was uninstalled.)
            if was && !listed() {
                sys::uninstallcopy::remove_self_later();
            }
            return Some(done);
        }
        _ if has("--uninstall-now") => {
            if quiet {
                let result = install::uninstall(&install::Places::standard(), false);
                sys::uninstallcopy::remove_self_later();
                return Some(result.map(|_| ()).map_err(|e| e.to_string()));
            }
            let r = wizard(install::Mode::Uninstall, None);
            sys::uninstallcopy::remove_self_later();
            return Some(r);
        }
        // A downloaded update puts its program beside the installed one, which runs on.
        _ if has("--prepare") && !install::is_installed_copy() => {
            let me = std::env::current_exe().ok()?;
            return Some(install::prepare(&install::Places::standard(), &me));
        }
        // It takes the installed one's place. Asked for with "Install now": on the update card.
        // Installed by itself: unseen, and back in the tray.
        _ if has("--update") && !install::is_installed_copy() => {
            if !updates::only_setup(&updates::setup_name()) {
                return Some(Ok(()));
            }
            let me = std::env::current_exe().ok()?;
            let (tray, args) = (has("--tray"), ["--minimized", "--tray"].into_iter().filter(|a| has(a)).collect::<Vec<_>>());
            if tray {
                update_from(&me, &args, ());
            } else {
                let version = updates::release_of_setup(&me).unwrap_or_else(|| crate::VERSION.into());
                setup::run_update(version, move |shows| update_from(&me, &args, shows), None);
            }
            return Some(Ok(()));
        }
        _ if !has("--no-install") && install::offers_install(args) => {
            if quiet {
                let me = std::env::current_exe().ok()?;
                let p = install::Places::standard();
                let r = install::install(&p, &install::Options::current(&p), &me);
                return Some(r.map(|_| ()).map_err(|e| e.to_string()));
            }
            install::Mode::Install
        }
        _ => return None,
    };
    Some(wizard(mode, shot))
}

/// The downloaded update `me` takes the installed Sharecrab's place.
#[cfg(windows)]
fn update_from(me: &std::path::Path, args: &[&str], shows: impl takeover::Shows) -> takeover::Updated {
    applog::set_enabled(!settings::Settings::load().disable_logging);
    let done = install::update(&install::Places::standard(), me, args, shows);
    takeover::log(me, &done);
    done
}

#[cfg(windows)]
fn wizard(mode: install::Mode, shot: Option<PathBuf>) -> Ended {
    setup::run(mode, shot);
    Ok(())
}
