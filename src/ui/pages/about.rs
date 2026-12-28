//! The About page.

use super::*;

impl App {
    /// About: the program and its version, updates, and GitHub.
    pub(super) fn about_part(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let built = |v: Option<&str>| v.filter(|c| !c.is_empty()).map(|c| format!(" \u{B7} {c}")).unwrap_or_default();
        let version = format!("Version: {}{}{}", crate::updates::shown_version(), built(option_env!("SHARECRAB_COMMIT")), built(option_env!("SHARECRAB_BUILT")));
        // (Once: this is drawn often, and the program that runs stays as it is.)
        static SIZE: std::sync::LazyLock<u64> = std::sync::LazyLock::new(|| std::env::current_exe().ok().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()).unwrap_or(0));
        let about = format!("{version} \u{B7} {}", human_size(*SIZE));
        let copy = App::on(cx, move |app, _, _| {
            app.copy(&format!("{} {version}", crate::APP_NAME), "Version copied.");
        });
        let repo = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
        let links = [
            ("star", "\u{E734}", "Star it on GitHub", "If Sharecrab is useful to you, it helps others find it.", repo.to_string()),
            ("report", "\u{EBE8}", "Report a problem or ask for something", "Tell what happened or what you'd like; it's read and answered there.", format!("{repo}/issues")),
            ("releases", "\u{E8F1}", "Releases and what's new", "Every version with its download and notes.", format!("{repo}/releases")),
            ("licence", "\u{E7C3}", "Licence: GPL-3.0", "The GNU General Public License. The full text is on GitHub.", format!("{repo}/blob/main/LICENSE")),
            ("credits", "\u{E8FD}", "Third-party licences", "The open-source libraries in Sharecrab and their licences. The HyperGlass style is after RustyFiles, Copyright (c) 2026 \u{D6}zer G\u{FC}zel (gelenmedya), MIT.", format!("{repo}/blob/main/CREDITS.md")),
        ];
        div()
            .child(div().mt(px(SPACE_M)).mb(px(14.0)).child(self.about_mark(window, cx)))
            .child({
                // This version's changes again, when it has notes.
                let new = crate::updates::NOTES.filter(|n| !crate::updates::whats_new(n).changes.is_empty()).map(|_| {
                    btn("What's new").id("whats-new").click(App::on(cx, |app, _, _| app.installed_note = Some(crate::updates::shown_version())))
                });
                card("\u{E8B7}", crate::APP_NAME, &about, row().gap(px(SPACE_M)).children(new).child(btn("Copy").click(copy)))
            })
            .child(self.update_card(cx))
            .child({
                let when = s.update_when();
                let pick = App::put(cx, |s, k: usize| s.set_update_when(k));
                card("\u{E896}", crate::sys::Depends::UpdateFound.name(), UPDATE_WHEN_TEXT[when], dropdown("update-when", settings::UPDATE_WHEN, Some(when), pick).width(250.0))
            })
            .child(toggle(
                cx,
                "test-versions",
                "\u{E945}",
                crate::sys::Depends::TestVersions.name(),
                "Versions tried out before a release: new things arrive early, and so may bugs. With this off, only releases are downloaded.",
                s.check_prerelease,
                |s, v| s.check_prerelease = v,
            ))
            .children(self.uninstall_card(cx))
            .child(heading("GitHub"))
            .children(links.map(|(id, i, title, sub, url)| link_card(id, i, title, sub, move |_, _| tasks::open_url(&url))))
            .child(small(format!("Data folder: {}", settings::data_dir().display())).mt(px(14.0)))
    }

    /// Uninstalling, for the installed copy only: its setup opens on the same card and asks first.
    pub(super) fn uninstall_card(&self, cx: &mut Context<Self>) -> Option<Div> {
        let preview = cfg!(debug_assertions) && std::env::var_os("SHARECRAB_PREVIEW_UNINSTALL").is_some();
        if !crate::install::is_installed_copy() && !preview {
            return None;
        }
        let start = App::on(cx, move |app, _, _| match std::env::current_exe().and_then(|me| tasks::Started::new(std::process::Command::new(me).arg("--uninstall"))) {
            Ok(_) => {}
            Err(e) => app.toast(format!("Couldn't open the uninstaller: {e}"), true),
        });
        Some(div().child(card("\u{E74D}", "Uninstall Sharecrab", "Removes Sharecrab from this PC. Your pictures and recordings are kept.", btn("Uninstall").click(start))))
    }

    /// The wordmark on About. Its C is the logo as the loading animation stands still. A click on it (a hidden one: the
    /// pointer stays an arrow) turns it once round, from that picture back to it, slowly at both ends.
    /// Not with Windows animations off.
    pub(super) fn about_mark(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        // As wide as this, or as the page in a narrow window (the menus and the margins beside it take the rest).
        const WIDTH: f32 = 260.0;
        const BESIDE: f32 = 445.0;
        let width = (f32::from(window.viewport_size().width) - BESIDE).clamp(100.0, WIDTH);
        let turn = match self.about_spin {
            Some(began) if began.elapsed().as_secs_f32() < crate::icons::TURN => {
                window.request_animation_frame();
                crate::icons::turn_at(began.elapsed().as_secs_f32())
            }
            _ => {
                self.about_spin = None;
                0.0
            }
        };
        let start = cx.listener(|app, _, _, cx| {
            if app.about_spin.is_none() && crate::icons::animations_on() {
                app.about_spin = Some(std::time::Instant::now());
                cx.notify();
            }
        });
        crate::icons::wordmark("about-mark", width, window, cx, |side, window, cx| crate::icons::logo_pose("about-logo", side, turn, window, cx).id("about-logo").on_click(start).into_any_element())
    }

    /// What's known about updates, and the button for the next step.
    pub(super) fn update_card(&mut self, cx: &mut Context<Self>) -> Div {
        let downloading = crate::updates::progress();
        let offered = self.offered();
        let status = if let Some((v, frac)) = &downloading {
            match frac {
                Some(f) => format!("Downloading: {v} \u{B7} {}%", (f * 100.0).round() as u32),
                None => format!("Downloading: {v}\u{2026}"),
            }
        } else if self.update_downloading {
            "Downloading the update\u{2026} Sharecrab restarts by itself when it's ready.".to_string()
        } else if self.update_checking {
            "Checking\u{2026}".to_string()
        } else if let Some(v) = self.update_ready.as_ref().filter(|_| self.waits_for_viewer && self.updates_itself()) {
            format!("Version {v} is downloaded. It installs by itself once the viewer and this window are closed.")
        } else if let Some(v) = &self.update_ready {
            format!("Version {v} is downloaded. Install now restarts Sharecrab with it.")
        } else if let Some(v) = &offered {
            format!("Version {v} is available.")
        } else {
            self.update_note.clone().unwrap_or_else(|| "Checked on GitHub every hour.".to_string())
        };
        let busy = self.update_checking || self.update_downloading || downloading.is_some();
        let button = if offered.is_some() {
            // Filled blue, like the other main buttons.
            btn(if self.update_ready.is_some() { "Install now" } else { "Download and install" }).main().click(App::on(cx, |app, _, cx| app.install_update(cx)))
        } else {
            btn("Check for updates").click(App::on(cx, |app, _, _| {
                app.update_checking = true;
                let shared = app.shared.clone();
                faults::spawn(Code::Download, move || crate::updates::look(&shared, false));
            }))
        }
        .enabled(!busy);
        card("\u{E895}", crate::sys::Depends::Updates.name(), &status, button)
    }
}
