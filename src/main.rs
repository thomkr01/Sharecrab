#![windows_subsystem = "windows"]
//! Sharecrab: a small, fast screen capture and sharing tool.

mod analyze;
mod audio;
mod applog;
mod autostart;
mod backup;
#[cfg(windows)]
mod bgremove;
mod capture;
mod cloud;
mod clock;
#[cfg(windows)]
mod convert;
mod colorpick;
mod compare;
mod editor;
#[cfg(windows)]
mod dragout;
mod extras;
mod gamecap;
mod gifrec;
mod gpu;
mod history;
mod icons;
mod imgtools;
#[cfg(windows)]
mod install;
#[cfg(windows)]
mod inspect;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod livepick;
#[cfg(windows)]
mod mechcheck;
mod naming;
mod netmon;
mod nav;
mod ocr;
#[cfg(windows)]
mod opener;
mod rec_native;
#[cfg(windows)]
mod recbar;
mod record;
#[cfg(windows)]
mod rulerbar;
mod scroll;
#[cfg(windows)]
mod scrollui;
#[cfg(windows)]
mod screens;
mod settings;
mod sqlite_read;
mod squeeze;
mod stats;
mod stats_filter;
mod sharex_import;
mod tasks;
mod testimage;
mod thumbs;
mod toolpage;
mod ui;
mod updates;
mod mp4meta;
#[cfg(windows)]
mod toast;
mod upload;
#[cfg(windows)]
mod vidtools;
mod webcam;

use eframe::egui;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};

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
/// The name this copy shows: "SharecrabDev" for the builder's test build, so it can be told apart
/// from the installed Sharecrab (which is the release build, and keeps the plain name).
/// The version this build is: the release tag it was published as ("0.1-beta10", set by the
/// publishing script), else the one in Cargo.toml. One number everywhere: About, the installer,
/// Settings > Apps, the log.
pub const VERSION: &str = match option_env!("SHARECRAB_VERSION") {
    Some(v) if !v.is_empty() => v,
    _ => env!("CARGO_PKG_VERSION"),
};

pub const APP_NAME: &str = if cfg!(debug_assertions) { "SharecrabDev" } else { "Sharecrab" };

pub static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

pub static BENCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Started for the tray (--minimized): the window must stay hidden. eframe shows its window after
/// the first frame whatever it was told, so the app hides it again (see ui::App::logic).
pub static START_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn main() -> eframe::Result<()> {
    trace("process started");
    let args: Vec<String> = std::env::args().collect();
    // `--compare <report.md> [--start-sharex]`: run the ShareX comparison and write the report.
    // The test build only (not part of what's published).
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
    #[cfg(windows)]
    if let Some(r) = install_or_uninstall(&args) {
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
            "--screenshot" if i + 1 < args.len() => {
                shot = Some(PathBuf::from(&args[i + 1]));
                i += 1;
            }
            // Started with Windows: in the tray, unless "Start in the tray" is off (then the
            // window opens, centered).
            "--minimized" => minimized = minimized || settings::Settings::load().start_in_tray,
            // Always in the tray (the builder's own restarts of its test copy).
            "--tray" => minimized = true,
            _ => {}
        }
        i += 1;
    }

    #[cfg(windows)]
    // Started by the person: the running Sharecrab shows its window. Started for the tray, by
    // Windows or by an update: it stays out of sight (nothing may come up over a game).
    let quiet_start = minimized || args.iter().any(|a| a == "--after-update" || a == "--minimized" || a == "--tray");
    if shot.is_none() && !bench && native::signal_existing_instance(!quiet_start) {
        return Ok(());
    }
    // Nothing is installed without the person saying so ("Install now" on the About page).
    // Started again by an update, its downloads are cleared whether it worked or not.
    #[cfg(windows)]
    if shot.is_none() && !bench && args.iter().any(|a| a == "--after-update") {
        updates::clear();
    }

    let icon_size = 64;
    #[cfg(windows)]
    let icon_rgba = native::icon_rgba(icon_size);
    #[cfg(not(windows))]
    let icon_rgba = vec![0u8; (icon_size * icon_size * 4) as usize];

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([560.0, 380.0])
        .with_icon(egui::IconData { rgba: icon_rgba, width: icon_size, height: icon_size })
        .with_drag_and_drop(true);
    if shot.is_some() {
        // Checks must never steal focus or cover what the person is doing.
        viewport = viewport.with_active(false);
        // A check of the tray: the main window hidden, as when started with Windows.
        if std::env::var_os("SHARECRAB_PREVIEW_HIDDEN").is_some() {
            viewport = viewport.with_visible(false);
            START_HIDDEN.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        // Pictures at another window size, to check how pages fit ("1600x900").
        if let Some((w, h)) = std::env::var("SHARECRAB_PREVIEW_SIZE").ok().and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))) {
            viewport = viewport.with_inner_size([w, h]);
        }
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    } else if minimized {
        viewport = viewport.with_visible(false);
        START_HIDDEN.store(true, std::sync::atomic::Ordering::SeqCst);
    } else if args.iter().any(|a| a == "--after-update") {
        // Restarted by "Install now": open where the window was, at the same size.
        let mut s = settings::Settings::load();
        if let Some(p) = s.after_update_window.take().filter(|p| p.len() >= 5 && p[2] >= 200.0 && p[3] >= 150.0) {
            viewport = viewport.with_position([p[0], p[1]]).with_inner_size([p[2], p[3]]).with_maximized(p[4] > 0.5);
            s.save();
        }
    }
    // It always opens in the middle of the screen (once closed with X too: see native::show_main).
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        centered: shot.is_none() && !args.iter().any(|a| a == "--after-update"),
        ..Default::default()
    };

    let _ = STARTED.set(std::time::Instant::now());
    let mut settings = settings::Settings::load();
    applog::set_enabled(!settings.disable_logging && shot.is_none() && !bench);
    applog::catch_panics();
    applog::line("Sharecrab starting.");
    applog::line(&format!("Version: {}", crate::VERSION));
    applog::line(&format!("Build: {}", if cfg!(debug_assertions) { "Debug" } else { "Release" }));
    applog::line(&format!("Command line: {}", std::env::args().collect::<Vec<_>>().join(" ")));
    applog::line(&format!("Personal path: {}", settings::data_dir().display()));
    applog::line(&format!("Operating system: {}", applog::windows_version()));
    trace("settings loaded");
    if shot.is_none() && !bench {
        // First start: appear in Task Manager's Startup apps, switched on (starting in the tray).
        // After that only the program's path is kept current; the on/off choice is the person's.
        autostart::ensure_listed(!settings.autostart_listed);
        // Also once, before the hotkeys are registered: switch off Windows' "Print screen key
        // opens screen capture" so Print Screen reaches Sharecrab. Later changes are the person's
        // (Settings, or the same switch in Windows Settings).
        let claim = !settings.print_screen_claimed;
        if claim {
            autostart::set_print_screen_free(true);
        }
        if !settings.autostart_listed || claim {
            settings.autostart_listed = true;
            settings.print_screen_claimed = true;
            settings.save();
        }
    }
    let (tx, rx) = mpsc::channel();
    let shared = Arc::new(tasks::Shared {
        settings: Mutex::new(settings),
        tx: Mutex::new(tx),
        ctx: std::sync::OnceLock::new(),
    });
    // Tray icon and hotkeys first: right after sign-in Windows can take a while to get the
    // graphics going, and Print Screen should work during that time already.
    #[cfg(windows)]
    if shot.is_none() && !bench {
        native::spawn(shared.clone());
        updates::start(shared.clone());
    }
    trace("opening the window");
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            trace("window and graphics ready");
            let _ = shared.ctx.set(cc.egui_ctx.clone());
            Ok(Box::new(ui::App::new(cc, shared, rx, shot)))
        }),
    )
}

/// Installing from the download, and uninstalling (see install.rs). None: start normally.
#[cfg(windows)]
fn install_or_uninstall(args: &[String]) -> Option<eframe::Result<()>> {
    let has = |a: &str| args.iter().any(|x| x == a);
    let quiet = has("--quiet");
    let preview = std::env::var("SHARECRAB_PREVIEW_WINDOW").ok();
    let shot = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1)).map(PathBuf::from);
    let mode = match preview.as_deref() {
        Some("installer") if shot.is_some() => install::Mode::Install,
        Some("uninstaller") if shot.is_some() => install::Mode::Uninstall,
        _ if has("--uninstall") => {
            // The installed program can't delete itself: a temp copy does the work.
            if install::is_installed_copy() && install::uninstall_from_temp(args) {
                return Some(Ok(()));
            }
            if quiet {
                install::uninstall(&install::Places::standard(), false);
                return Some(Ok(()));
            }
            install::Mode::Uninstall
        }
        _ if has("--uninstall-now") => {
            if quiet {
                install::uninstall(&install::Places::standard(), false);
                install::remove_self_later();
                return Some(Ok(()));
            }
            let r = wizard(install::Mode::Uninstall, None);
            install::remove_self_later();
            return Some(r);
        }
        // A downloaded update installing itself quietly, then starting Sharecrab again.
        _ if has("--update") && !install::is_installed_copy() => {
            let places = install::Places::standard();
            let me = std::env::current_exe().ok()?;
            let r = install::install(&places, &install::Options::current(&places), &me);
            // The installed program is this file: remember which release it is.
            if let (Ok(_), Some(tag)) = (&r, updates::release_of_setup(&me)) {
                updates::remember_release(updates::own_sha256(), &tag);
                autostart::reg::set_string(install::UNINSTALL_KEY, "DisplayVersion", &tag);
            }
            applog::set_enabled(!settings::Settings::load().disable_logging);
            applog::line(&match &r {
                Ok(_) => format!("Updated to {}.", updates::release_of_setup(&me).unwrap_or_else(|| crate::VERSION.into())),
                Err(e) => format!("Update to {} failed: {e}", crate::VERSION),
            });
            let exe = places.exe();
            let mut cmd = std::process::Command::new(&exe);
            cmd.arg("--after-update");
            if has("--minimized") {
                cmd.arg("--minimized");
            }
            // Installed by itself: back in the tray.
            if has("--tray") {
                cmd.arg("--tray");
            }
            let _ = cmd.current_dir(exe.parent().unwrap_or(std::path::Path::new("."))).spawn();
            return Some(Ok(()));
        }
        _ if !has("--no-install") && install::offers_install(args) => {
            if quiet {
                let me = std::env::current_exe().ok()?;
                let r = install::install(&install::Places::standard(), &install::Options::default(), &me);
                return Some(r.map(|_| ()).map_err(|e| eframe::Error::AppCreation(e.into())));
            }
            install::Mode::Install
        }
        _ => return None,
    };
    Some(wizard(mode, shot))
}

#[cfg(windows)]
fn wizard(mode: install::Mode, shot: Option<PathBuf>) -> eframe::Result<()> {
    let icon_size = 64;
    let title = match mode {
        install::Mode::Install => "Install Sharecrab",
        install::Mode::Uninstall => "Uninstall Sharecrab",
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size([520.0, 440.0])
        .with_resizable(false)
        .with_icon(egui::IconData { rgba: native::icon_rgba(icon_size), width: icon_size, height: icon_size });
    if shot.is_some() {
        viewport = viewport.with_active(false).with_window_level(egui::WindowLevel::AlwaysOnBottom);
    }
    let options = eframe::NativeOptions { viewport, renderer: eframe::Renderer::Glow, centered: true, ..Default::default() };
    let dark = settings::Settings::load().dark_theme;
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            ui::apply_fonts(&cc.egui_ctx);
            ui::apply_theme(&cc.egui_ctx, dark);
            Ok(Box::new(install::Wizard::new(mode, shot)))
        }),
    )
}
