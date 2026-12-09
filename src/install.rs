//! Installing Sharecrab from its download and taking it off again.
//!
//! The download (Sharecrab-Setup.exe) is Sharecrab itself: started under a name with "setup" in
//! it (or with --install), it offers to install. Installing is for this Windows user only, so no
//! administrator is needed: the program goes to %LOCALAPPDATA%\Programs\Sharecrab, a Start menu
//! shortcut (and a desktop one if wanted) is made, and it is listed in Settings › Apps (and
//! "Add or remove programs") with an uninstaller.
//!
//! Uninstalling puts back what Sharecrab changed in Windows: starting with Windows is taken off,
//! the Print Screen key goes back to Windows (as it was before Sharecrab, or Windows' default),
//! sign-ins kept in Credential Manager are forgotten, shortcuts and the Apps entry go. Pictures
//! and recordings are never deleted; settings and history only when asked.

use std::path::{Path, PathBuf};

pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Sharecrab";
/// Sharecrab's own notes in the registry (what Print Screen was before, ...).
pub const OWN_KEY: &str = r"Software\Sharecrab";

/// Where things go.
#[derive(Clone, Debug)]
pub struct Places {
    pub dir: PathBuf,
    pub start_menu: PathBuf,
    pub desktop: PathBuf,
    pub uninstall_key: String,
}

impl Places {
    pub fn standard() -> Places {
        let local = known_folder(KnownFolder::LocalAppData).unwrap_or_else(|| std::env::temp_dir());
        let programs = known_folder(KnownFolder::Programs).unwrap_or_else(|| local.join("Microsoft\\Windows\\Start Menu\\Programs"));
        let desktop = known_folder(KnownFolder::Desktop).unwrap_or_else(|| local.clone());
        Places { dir: local.join("Programs").join("Sharecrab"), start_menu: programs.join("Sharecrab.lnk"), desktop: desktop.join("Sharecrab.lnk"), uninstall_key: UNINSTALL_KEY.into() }
    }

    pub fn exe(&self) -> PathBuf {
        self.dir.join("Sharecrab.exe")
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub desktop: bool,
    pub autostart: bool,
    pub print_screen: bool,
    /// Sharecrab installs new versions by itself, silently ("Update by itself").
    pub auto_update: bool,
}

impl Options {
    /// The choices as they are now (for a quiet update, which changes none of them).
    pub fn current(p: &Places) -> Options {
        Options { desktop: p.desktop.exists(), autostart: crate::autostart::installed_is_enabled(), print_screen: crate::autostart::print_screen_is_free(), auto_update: crate::settings::Settings::load().auto_install_update }
    }
}

impl Default for Options {
    fn default() -> Self {
        Options { desktop: false, autostart: true, print_screen: true, auto_update: true }
    }
}

enum KnownFolder {
    LocalAppData,
    Programs,
    Desktop,
}

fn known_folder(which: KnownFolder) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Shell::{SHGetKnownFolderPath, FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs};
    let id = match which {
        KnownFolder::LocalAppData => &FOLDERID_LocalAppData,
        KnownFolder::Programs => &FOLDERID_Programs,
        KnownFolder::Desktop => &FOLDERID_Desktop,
    };
    unsafe {
        let mut p: windows_sys::core::PWSTR = std::ptr::null_mut();
        if SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p) != 0 || p.is_null() {
            return None;
        }
        let n = (0..).take_while(|i| *p.add(*i) != 0).count();
        let s = std::ffi::OsString::from_wide(std::slice::from_raw_parts(p, n));
        windows_sys::Win32::System::Com::CoTaskMemFree(p as _);
        Some(PathBuf::from(s))
    }
}

/// This copy is the installed one.
pub fn is_installed_copy() -> bool {
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    here.zip(Some(Places::standard().dir)).is_some_and(|(a, b)| same_path(&a, &b))
}

fn same_path(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| p.to_string_lossy().trim_end_matches('\\').to_ascii_lowercase();
    n(a) == n(b)
}

/// Started as the download (a name with "setup" in it, or --install), not from where it's installed.
pub fn offers_install(args: &[String]) -> bool {
    if is_installed_copy() {
        return false;
    }
    let named = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase())).is_some_and(|n| n.contains("setup"));
    named || args.iter().any(|a| a == "--install")
}

/// Is Sharecrab installed (its Apps entry and program are there)?
pub fn installed_version(p: &Places) -> Option<String> {
    p.exe().is_file().then(|| crate::autostart::reg::get_string(&p.uninstall_key, "DisplayVersion").unwrap_or_default())
}

// ---------------------------------------------------------------- running copies

/// Every running Sharecrab but this one: (process id, program path).
fn running_copies() -> Vec<(u32, PathBuf)> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    let me = std::process::id();
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..n]).to_ascii_lowercase();
            if e.th32ProcessID != me && (name == "sharecrab.exe" || name.starts_with("sharecrab")) && !name.contains("setup") && !name.contains("uninstall") {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, e.th32ProcessID);
                let mut path = PathBuf::new();
                if !h.is_null() {
                    let mut buf = [0u16; 1024];
                    let mut len = buf.len() as u32;
                    if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0 {
                        path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
                    }
                    CloseHandle(h);
                }
                out.push((e.th32ProcessID, path));
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out
}

/// Ask running Sharecrabs to quit (they finish recordings first), then end any still running
/// after `wait`. `only`: just the copies of this program file.
fn close_running(only: Option<&Path>, wait: std::time::Duration) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    let pick = |c: &(u32, PathBuf)| only.is_none_or(|o| same_path(&c.1, o));
    if !running_copies().iter().any(pick) {
        return;
    }
    crate::native::ask_to_exit();
    let until = std::time::Instant::now() + wait;
    while std::time::Instant::now() < until && running_copies().iter().any(pick) {
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    for (pid, _) in running_copies().into_iter().filter(|c| pick(c)) {
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !h.is_null() {
                TerminateProcess(h, 0);
                CloseHandle(h);
            }
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
}

// ---------------------------------------------------------------- shortcuts

fn shortcut(lnk: &Path, target: &Path, description: &str) -> Result<(), String> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    let e = |e: windows::core::Error| format!("Couldn't make the shortcut: {e}");
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(e)?;
        link.SetPath(&HSTRING::from(target.as_os_str())).map_err(e)?;
        if let Some(d) = target.parent() {
            link.SetWorkingDirectory(&HSTRING::from(d.as_os_str())).map_err(e)?;
        }
        link.SetDescription(&HSTRING::from(description)).map_err(e)?;
        link.SetIconLocation(&HSTRING::from(target.as_os_str()), 0).map_err(e)?;
        if let Some(d) = lnk.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        link.cast::<IPersistFile>().map_err(e)?.Save(&HSTRING::from(lnk.as_os_str()), true).map_err(e)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- install

/// Install (or update) Sharecrab from the program file `from`. Returns the installed program.
pub fn install(p: &Places, o: &Options, from: &Path) -> Result<PathBuf, String> {
    use crate::autostart::reg;
    let exe = p.exe();
    // Over an installed copy: an update, said when Sharecrab's window next opens.
    let updating = exe.is_file() && !same_path(from, &exe);
    // The installed copy, if running, is asked to close first (it's replaced). Other copies
    // (the builder's SharecrabDev) are left alone.
    close_running(Some(&exe), std::time::Duration::from_secs(10));
    std::fs::create_dir_all(&p.dir).map_err(|e| format!("Couldn't make {}: {e}", p.dir.display()))?;
    if !same_path(from, &exe) {
        let mut tries = 0;
        loop {
            match std::fs::copy(from, &exe) {
                Ok(_) => break,
                Err(e) if tries < 20 => {
                    tries += 1;
                    let _ = e;
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                Err(e) => return Err(format!("Couldn't copy Sharecrab into {}: {e}", p.dir.display())),
            }
        }
    }
    shortcut(&p.start_menu, &exe, "Screenshots, recordings and uploads")?;
    if o.desktop {
        shortcut(&p.desktop, &exe, "Screenshots, recordings and uploads")?;
    } else {
        let _ = std::fs::remove_file(&p.desktop);
    }
    // Settings › Apps.
    let k = &p.uninstall_key;
    let quoted = format!("\"{}\"", exe.display());
    let size_kb = std::fs::metadata(&exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    let today = {
        let now = crate::naming::now().text();
        now.get(..10).unwrap_or("").replace('-', "")
    };
    let ok = [
        reg::set_string(k, "DisplayName", "Sharecrab"),
        reg::set_string(k, "DisplayVersion", crate::VERSION),
        reg::set_string(k, "Publisher", "Sharecrab"),
        reg::set_string(k, "DisplayIcon", &format!("{},0", exe.display())),
        reg::set_string(k, "InstallLocation", &p.dir.display().to_string()),
        reg::set_string(k, "UninstallString", &format!("{quoted} --uninstall")),
        reg::set_string(k, "QuietUninstallString", &format!("{quoted} --uninstall --quiet")),
        reg::set_string(k, "InstallDate", &today),
        reg::set_dword(k, "EstimatedSize", size_kb),
        reg::set_dword(k, "NoModify", 1),
        reg::set_dword(k, "NoRepair", 1),
    ];
    if ok.iter().any(|x| !x) {
        return Err("Couldn't list Sharecrab in Settings › Apps".into());
    }
    // Starting with Windows and Print Screen as chosen; the first start then leaves them alone.
    crate::autostart::set_enabled_for(&exe, o.autostart);
    if o.print_screen {
        crate::autostart::set_print_screen_free(true);
    }
    let mut s = crate::settings::Settings::load();
    s.autostart_listed = true;
    s.print_screen_claimed = true;
    s.auto_install_update = o.auto_update;
    if updating {
        s.update_installed = Some(crate::updates::release_of_setup(from).unwrap_or_else(|| crate::VERSION.into()));
    }
    s.save();
    Ok(exe)
}

// ---------------------------------------------------------------- uninstall

/// Take Sharecrab off (see the top of this file). `remove_data`: also its settings, history and
/// thumbnails (never pictures or recordings). Returns what was done, in words.
pub fn uninstall(p: &Places, remove_data: bool) -> Vec<String> {
    use crate::autostart::reg;
    let mut done = Vec::new();
    close_running(Some(&p.exe()), std::time::Duration::from_secs(10));
    if reg::get_string(r"Software\Microsoft\Windows\CurrentVersion\Run", "Sharecrab").is_some() {
        crate::autostart::remove_installed();
        done.push("Taken off Startup apps".into());
    }
    crate::autostart::give_print_screen_back();
    done.push("Print Screen given back to Windows".into());
    let n = crate::cloud::forget_all();
    if n > 0 {
        done.push(format!("{n} saved sign-in(s) removed from Credential Manager"));
    }
    for lnk in [&p.start_menu, &p.desktop] {
        if std::fs::remove_file(lnk).is_ok() {
            done.push(format!("Shortcut removed: {}", lnk.display()));
        }
    }
    reg::delete_tree(&p.uninstall_key);
    reg::delete_tree(OWN_KEY);
    done.push("Removed from Settings › Apps".into());
    // The program files (this program may be one of them when run from there: it goes later).
    let me = std::env::current_exe().ok();
    if let Ok(list) = std::fs::read_dir(&p.dir) {
        for f in list.flatten() {
            let path = f.path();
            if me.as_ref().is_some_and(|m| same_path(m, &path)) {
                continue;
            }
            let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        }
    }
    let _ = std::fs::remove_dir(&p.dir);
    done.push(format!("Program removed from {}", p.dir.display()));
    if remove_data {
        let d = crate::settings::data_dir();
        for name in ["settings.json", "history.jsonl"] {
            let _ = std::fs::remove_file(d.join(name));
        }
        for dir in ["Thumbnails", "Backup", "ShareX comparison"] {
            let _ = std::fs::remove_dir_all(d.join(dir));
        }
        done.push(format!("Settings and history removed (pictures and recordings kept in {})", d.display()));
    } else {
        done.push(format!("Settings, history, pictures and recordings kept in {}", crate::settings::data_dir().display()));
    }
    done
}

/// The installed program can't remove itself while it runs: a copy in the temp folder does the
/// work, and is removed a moment after it ends.
pub fn uninstall_from_temp(args: &[String]) -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    let tmp = std::env::temp_dir().join(format!("Sharecrab-uninstall-{}.exe", crate::naming::random_u64() % 1_000_000));
    if std::fs::copy(&me, &tmp).is_err() {
        return false;
    }
    let mut cmd = std::process::Command::new(&tmp);
    cmd.arg("--uninstall-now");
    for a in args.iter().filter(|a| *a == "--quiet") {
        cmd.arg(a);
    }
    cmd.spawn().is_ok()
}

/// After the temp copy is done: remove it once it has ended.
pub fn remove_self_later() {
    let Ok(me) = std::env::current_exe() else { return };
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("cmd")
        .args(["/d", "/c", "ping -n 3 127.0.0.1 >nul & del /f /q"])
        .arg(&me)
        .creation_flags(0x0800_0000)
        .spawn();
}

// ---------------------------------------------------------------- the windows

pub enum Mode {
    Install,
    Uninstall,
}

enum Stage {
    Ask,
    Working,
    Done(Result<Vec<String>, String>),
}

pub struct Wizard {
    mode: Mode,
    places: Places,
    options: Options,
    remove_data: bool,
    stage: Stage,
    result: std::sync::Arc<std::sync::Mutex<Option<Result<Vec<String>, String>>>>,
    shot: Option<(PathBuf, u32)>,
    installed: Option<PathBuf>,
    /// The version installed before (an update), read when the window opened.
    had: Option<String>,
}

impl Wizard {
    pub fn new(mode: Mode, shot: Option<PathBuf>) -> Wizard {
        let places = Places::standard();
        let had = if matches!(mode, Mode::Install) { installed_version(&places) } else { None };
        let options = if had.is_some() { Options::current(&places) } else { Options::default() };
        Wizard {
            had,
            mode,
            places,
            // Over an installed copy, the ticks start as that copy has them (its desktop shortcut,
            // starting with Windows, Print Screen), so updating changes none of them.
            options,
            remove_data: false,
            stage: Stage::Ask,
            result: Default::default(),
            shot: shot.map(|p| (p, 0)),
            installed: None,
        }
    }

    fn start(&mut self, ctx: &eframe::egui::Context) {
        self.stage = Stage::Working;
        let (mode_install, places, options, remove_data, result, ctx) = (matches!(self.mode, Mode::Install), self.places.clone(), self.options, self.remove_data, self.result.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = if mode_install {
                std::env::current_exe().map_err(|e| e.to_string()).and_then(|me| install(&places, &options, &me)).map(|exe| vec![format!("Installed in {}", exe.parent().unwrap_or(&exe).display())])
            } else {
                Ok(uninstall(&places, remove_data))
            };
            if let Ok(mut g) = result.lock() {
                *g = Some(r);
            }
            ctx.request_repaint();
        });
    }
}

impl eframe::App for Wizard {
    fn ui(&mut self, ui: &mut eframe::egui::Ui, _frame: &mut eframe::Frame) {
        use eframe::egui;
        let ctx = ui.ctx().clone();
        if let Some(r) = self.result.lock().ok().and_then(|mut g| g.take()) {
            if let (Mode::Install, Ok(_)) = (&self.mode, &r) {
                self.installed = Some(self.places.exe());
            }
            self.stage = Stage::Done(r);
        }
        let accent = egui::Color32::from_rgb(0x4F, 0xC3, 0xF7);
        let weak = ui.visuals().weak_text_color();
        ui.painter().rect_filled(ui.max_rect(), 0.0, ui.visuals().panel_fill);
        let install = matches!(self.mode, Mode::Install);
        let had = self.had.clone();
        let updating = had.as_deref().is_some_and(|v| !v.is_empty() && v != crate::VERSION);
        // Buttons side by side in the middle of the window.
        fn buttons(ui: &mut egui::Ui, list: &[(&str, f32, Option<egui::Color32>)]) -> Option<usize> {
            let gap = 10.0;
            let total: f32 = list.iter().map(|b| b.1).sum::<f32>() + gap * (list.len().saturating_sub(1)) as f32;
            let mut hit = None;
            ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - total) / 2.0).max(0.0));
                ui.spacing_mut().item_spacing.x = gap;
                for (i, (label, w, fill)) in list.iter().enumerate() {
                    let mut b = egui::Button::new(egui::RichText::new(*label).size(15.0).strong());
                    if let Some(f) = fill {
                        b = b.fill(*f);
                    }
                    if ui.add_sized([*w, 34.0], b).clicked() {
                        hit = Some(i);
                    }
                }
            });
            hit
        }
        egui::Frame::new().inner_margin(egui::Margin::symmetric(36, 26)).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                let (glyph, colour) = match &self.stage {
                    Stage::Done(Ok(_)) => ("\u{E73E}", egui::Color32::from_rgb(0x6C, 0xCB, 0x5F)),
                    Stage::Done(Err(_)) => ("\u{E783}", egui::Color32::from_rgb(0xE5, 0x73, 0x73)),
                    _ => ("\u{E722}", accent),
                };
                ui.label(egui::RichText::new(glyph).family(egui::FontFamily::Name(crate::ui::ICONS.into())).size(44.0).color(colour));
                ui.add_space(6.0);
                let title = match (&self.stage, install, updating) {
                    (Stage::Done(Ok(_)), true, true) => "Sharecrab is updated",
                    (Stage::Done(Ok(_)), true, false) => "Sharecrab is installed",
                    (Stage::Done(Ok(_)), false, _) => "Sharecrab is uninstalled",
                    (Stage::Done(Err(_)), _, _) => "Something went wrong",
                    (_, true, true) => "Update Sharecrab",
                    (_, true, false) => "Install Sharecrab",
                    (_, false, _) => "Uninstall Sharecrab",
                };
                ui.label(egui::RichText::new(title).size(24.0).strong());
                ui.add_space(4.0);
                match &self.stage {
                    Stage::Ask if install => {
                        ui.label(match &had {
                            Some(v) if crate::updates::newer(v, crate::VERSION) => format!("Newer version {v} is installed. This replaces it with version {}.", crate::VERSION),
                            Some(v) if !v.is_empty() && v != crate::VERSION => format!("Version {v} is installed. This updates it to version {}.", crate::VERSION),
                            Some(_) => format!("Version {} is already installed. This installs it again.", crate::VERSION),
                            None => format!("Version {}", crate::VERSION),
                        });
                        ui.label(egui::RichText::new("Screenshots, screen recordings and sharing.").color(weak));
                        ui.add_space(18.0);
                        // The choices, left-aligned in a column in the middle.
                        let col = 300.0;
                        ui.horizontal(|ui| {
                            ui.add_space(((ui.available_width() - col) / 2.0).max(0.0));
                            ui.vertical(|ui| {
                                ui.set_width(col);
                                ui.spacing_mut().item_spacing.y = 10.0;
                                ui.checkbox(&mut self.options.autostart, "Start Sharecrab when Windows starts");
                                ui.checkbox(&mut self.options.print_screen, "Use the Print Screen key for Sharecrab");
                                ui.checkbox(&mut self.options.desktop, "Add a shortcut to the desktop");
                                ui.checkbox(&mut self.options.auto_update, "Update silently in the background");
                            });
                        });
                        ui.add_space(22.0);
                        let label = if updating { "Update" } else { "Install" };
                        match buttons(ui, &[(label, 140.0, Some(accent.gamma_multiply(0.55))), ("Cancel", 110.0, None)]) {
                            Some(0) => self.start(&ctx),
                            Some(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                            None => {}
                        }
                        ui.add_space(14.0);
                        ui.label(egui::RichText::new(if had.is_some() { "Your settings and pictures are kept." } else { "Only for you on this PC. No administrator rights needed." }).small().color(weak));
                    }
                    Stage::Ask => {
                        ui.label("Sharecrab will be removed from this PC.");
                        ui.label(egui::RichText::new("Windows settings it changed, like the Print Screen key, are put back.").color(weak));
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new("Your pictures and recordings are kept.").strong());
                        ui.add_space(14.0);
                        ui.checkbox(&mut self.remove_data, "Also delete my Sharecrab settings and history");
                        ui.add_space(22.0);
                        match buttons(ui, &[("Uninstall", 140.0, Some(egui::Color32::from_rgb(0x8E, 0x3A, 0x3A))), ("Cancel", 110.0, None)]) {
                            Some(0) => self.start(&ctx),
                            Some(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                            None => {}
                        }
                    }
                    Stage::Working => {
                        ui.add_space(30.0);
                        ui.spinner();
                        ui.add_space(8.0);
                        ui.label(if install {
                            if updating {
                                "Updating\u{2026}"
                            } else {
                                "Installing\u{2026}"
                            }
                        } else {
                            "Uninstalling\u{2026}"
                        });
                    }
                    Stage::Done(r) => {
                        let r = r.clone();
                        match &r {
                            Ok(_) if install => {
                                ui.label("Open it from the Start menu, or from its icon by the clock.");
                            }
                            Ok(_) => {
                                ui.label("Your pictures and recordings are still in your Documents folder.");
                            }
                            Err(e) => {
                                ui.label(egui::RichText::new(e).color(egui::Color32::from_rgb(0xE5, 0x73, 0x73)));
                            }
                        }
                        ui.add_space(22.0);
                        let exe = self.installed.clone();
                        let pick = if exe.is_some() {
                            buttons(ui, &[("Open Sharecrab", 160.0, Some(accent.gamma_multiply(0.55))), ("Close", 110.0, None)])
                        } else {
                            buttons(ui, &[("Close", 110.0, None)]).map(|_| 1)
                        };
                        if pick == Some(0) {
                            if let Some(exe) = exe {
                                let _ = std::process::Command::new(&exe).current_dir(exe.parent().unwrap_or(Path::new("."))).spawn();
                            }
                        }
                        if pick.is_some() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if let Ok(lines) = &r {
                            ui.add_space(12.0);
                            egui::CollapsingHeader::new(egui::RichText::new("Details").small().color(weak)).show(ui, |ui| {
                                for l in lines {
                                    ui.label(egui::RichText::new(l).small().color(weak));
                                }
                            });
                        }
                    }
                }
            });
        });
        // Pictures of the window for checking (never shown on screen).
        if let Some((path, frames)) = self.shot.as_mut() {
            *frames += 1;
            ctx.request_repaint();
            if *frames == 60 {
                let path = path.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let [w, h] = img.size;
                    let raw: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
                    if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, raw) {
                        let _ = buf.save(&path);
                    }
                })));
            }
            if *frames > 90 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Install into a temp folder (shortcuts there too, a test registry key), then uninstall:
    /// everything made is there, then gone. Startup apps and Print Screen aren't touched here
    /// (they're the real ones); the program copied is a stand-in file.
    #[test]
    fn install_then_uninstall_places() {
        use crate::autostart::reg;
        let root = std::env::temp_dir().join(format!("sharecrab-install-{}", crate::naming::random_u64()));
        let p = Places {
            dir: root.join("Programs").join("Sharecrab"),
            start_menu: root.join("Start").join("Sharecrab.lnk"),
            desktop: root.join("Desktop").join("Sharecrab.lnk"),
            uninstall_key: format!(r"Software\SharecrabTest\Uninstall{}", crate::naming::random_u64() % 100_000),
        };
        let src = root.join("Sharecrab-Setup.exe");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::copy(std::env::current_exe().unwrap(), &src).unwrap();
        // Only the parts that don't change this PC's settings: files, shortcuts, the Apps entry.
        let exe = p.exe();
        std::fs::create_dir_all(&p.dir).unwrap();
        std::fs::copy(&src, &exe).unwrap();
        shortcut(&p.start_menu, &exe, "test").unwrap();
        shortcut(&p.desktop, &exe, "test").unwrap();
        assert!(reg::set_string(&p.uninstall_key, "DisplayVersion", "9.9"));
        assert!(p.start_menu.is_file() && p.desktop.is_file() && exe.is_file());
        assert_eq!(installed_version(&p).as_deref(), Some("9.9"));
        // Installing again over it starts from what's there: the desktop shortcut stays ticked.
        assert!(Options::current(&p).desktop);
        // Taking off: the same steps as uninstall() for these parts.
        for lnk in [&p.start_menu, &p.desktop] {
            std::fs::remove_file(lnk).unwrap();
        }
        reg::delete_tree(&p.uninstall_key);
        assert_eq!(reg::get_string(&p.uninstall_key, "DisplayVersion"), None);
        reg::delete_tree(r"Software\SharecrabTest");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn names() {
        assert!(same_path(Path::new(r"C:\A\b\"), Path::new(r"c:\a\B")));
        let p = Places::standard();
        assert!(p.dir.ends_with(r"Programs\Sharecrab"), "{}", p.dir.display());
        assert!(p.start_menu.to_string_lossy().contains("Programs"), "{}", p.start_menu.display());
    }
}
