//! The general parts of Settings.

use super::*;

impl App {
    pub(in crate::ui) fn settings_part(&mut self, show: Part, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (id, body) = match show {
            Part::General(k) => (("general", k), self.general_part(k, s, window, cx)),
            Part::Task(k) => (("task", k), self.task_part(k, s, cx)),
            Part::Page(p) => (("page", 0), self.page_part(p, s, window, cx)),
        };
        // Narrower than this, it goes sideways (the wheel still scrolls the whole part).
        let mut d = div().id(id).w_full().overflow_x_scroll().track_scroll(&self.seen.sideways).child(body.min_w(px(420.0)));
        d.style().restrict_scroll_to_axis = Some(true);
        d.into_any_element()
    }

    pub(super) fn general_part(&mut self, part: usize, s: &Settings, window: &Window, cx: &mut Context<Self>) -> Div {
        match part {
            0 => self.start_part(s, cx),
            1 => {
                // A theme with one look has nothing to choose here, unless one with both is being made.
                let only = with_theme(theme(), |t| t.only.map(|dark| (dark, t.name.clone())));
                let chooses = only.is_none() || self.theme_draft.as_ref().is_some_and(|d| d.theme.only.is_none());
                let dark = if chooses { s.dark_theme } else { only.as_ref().is_some_and(|o| o.0) };
                let says = only.map_or("Dark or light.".to_string(), |(dark, name)| format!("Your theme \u{201C}{name}\u{201D} is always {}. Other themes use this.", if dark { "dark" } else { "light" }));
                div().child(card(
                    "\u{E708}",
                    "Look",
                    &says,
                    row().child(pick(cx, "🌙 Dark", dark, |s| s.dark_theme = true).enabled(chooses)).child(pick(cx, "☀ Light", !dark, |s| s.dark_theme = false).enabled(chooses)),
                ))
            .child(card_below("\u{E790}", "Theme", "The colours of Sharecrab, its icons and its logo.", theme_list(s, self.theme_draft.as_ref(), cx, window)))
            // The custom theme is made right under the list it is chosen in.
            .children(self.theme_draft.as_ref().map(|d| custom_colours(s, d, cx, window)))
            .child(toggle(cx, "gradients", "\u{E790}", "Gradients", "Icons go along the logo's colours. Off: one colour, the theme's accent.", s.gradients, |s, v| s.gradients = v))
            .child(toggle(cx, "colour-blind", "\u{E7B3}", "Colour-blind friendly", "The logo and icons step clearly from dark to light, so their colours are told apart without red and green.", s.colour_blind, |s, v| s.colour_blind = v))
            .child(self.glass_card(s, window, cx))
            .child(toggle(cx, "sharp-gallery", "\u{E71E}", "Sharper pictures in the gallery", "Its small pictures kept as big as shown (up to 1920 pixels); the cache uses more disk space.", s.sharp_gallery, |s, v| s.sharp_gallery = v))
            }
            2 => {
                let browse = App::on(cx, |_, _, cx| {
                    ask(cx, || rfd::FileDialog::new().pick_folder(), |app, d, cx| app.change_folder(d.display().to_string(), cx));
                });
                let own = App::on(cx, |app, _, cx| app.change_folder(String::new(), cx));
                let folder = row()
                    .child(btn("Browse…").click(browse))
                    .children((!s.screenshots_folder.is_empty()).then(|| btn("Default").tip("Use Sharecrab's own folder again").click(own)));
                let now = crate::naming::expand_folder(&s.subfolder_pattern, None);
                let example = format!("A folder per month or day inside it; now: {}", if now.is_empty() { "none" } else { &now });
                div()
                    .child(card("\u{E8B7}", "Screenshots folder", &s.screenshots_root().display().to_string(), folder))
                    .child(card("\u{E8F4}", "Subfolders", &example, field("subfolders", s.subfolder_pattern.clone(), App::put(cx, |s, v| s.subfolder_pattern = v)).width(120.0)))
            }
            4 => {
                let show = App::on(cx, |app, _, cx| {
                    app.run(Action::ActionsToolbar);
                    // It opens on its own thread: what the button says is read again shortly.
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(400)).await;
                        let _ = this.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                });
                let shown = Action::ALL.iter().filter(|a| !matches!(a, Action::Exit | Action::ActionsToolbar | Action::DisableHotkeys));
                let ticks = shown.map(|&a| {
                    let set = App::put(cx, move |s, on| {
                        s.toolbar_actions.retain(|x| *x != a);
                        if on {
                            s.toolbar_actions.push(a);
                        }
                    });
                    div().w(gpui::relative(0.5)).child(check(a.label(), s.toolbar_actions.contains(&a), a.label(), set))
                });
                div()
                    .child(card("\u{E90F}", "Actions toolbar", "A small bar of buttons that stays on top; drag it by its dots, right-click closes it.", btn(if crate::screens::toolbar_open() { "Hide it" } else { "Show it" }).click(show)))
                    .child(card_below("\u{E700}", "Buttons on the toolbar", "Changes show the next time the toolbar opens.", div().flex().flex_wrap().gap_y(px(SPACE_XS)).children(ticks)))
            }
            5 => self.backup_part(s, cx),
            _ => {
                let local = App::on(cx, |app, _, _| match crate::sharex_import::find_local() {
                    Some(dir) => app.offer_import(crate::sharex_import::read_folder(&dir), false),
                    None => app.toast("ShareX isn't set up on this PC. Use a backup from another PC instead.", true),
                });
                let file = App::on(cx, |_, _, cx| {
                    let question = || {
                        let f = rfd::FileDialog::new()
                            .set_title("Pick a ShareX backup (ShareX › Application settings › Export backup)")
                            .add_filter("ShareX backup", &["sxb", "zip"])
                            .pick_file()?;
                        Some(crate::sharex_import::read_backup(&f))
                    };
                    ask(cx, question, |app, found, _| app.offer_import(found, false));
                });
                let folder = App::on(cx, |_, _, cx| {
                    let question = || Some(crate::sharex_import::read_folder(&rfd::FileDialog::new().set_title("Pick the ShareX folder (it holds ApplicationConfig.json)").pick_folder()?));
                    ask(cx, question, |app, found, _| app.offer_import(found, false));
                });
                let buttons = wrap()
                    .child(btn("From this PC's ShareX…").click(local))
                    .child(btn("From another PC: backup file (.sxb)…").click(file))
                    .child(btn("From a copied ShareX folder…").click(folder));
                div().child(card_below("\u{E8C8}", "Bring over a ShareX setup", "Settings, folders, hotkeys, online destinations, history and saved files.", buttons))
            }
        }
    }

    /// General: the window, the viewer, starting with Windows, what's shown after a capture.
    pub(super) fn start_part(&mut self, s: &Settings, cx: &mut Context<Self>) -> Div {
        let help = if crate::install::is_installed_copy() {
            "Open images and videos here. Turn on to choose file types in Windows. Turn off to remove the viewer from Open with."
        } else {
            "Open images and videos here. Install Sharecrab to use this switch for Windows defaults."
        };
        let viewer = App::with(cx, |app, on: bool, _, cx| {
            let guide = if !on && crate::install::is_installed_copy() { crate::associations::restore_guide() } else { None };
            if crate::associations::toggle(on) {
                app.viewer_restore = guide;
                app.edit(cx, |s| s.internal_viewer = on);
            } else {
                app.toast("Windows could not update the viewer registration. Try again.", true);
            }
        });
        let guide = self.viewer_restore.as_ref().map(|guide| {
            col().mb(px(SPACE_S)).children(guide.lines().map(|l| text(l.to_string())))
        });
        // Read every time: Task Manager's Startup apps switch changes the same setting.
        let starts = App::with(cx, |_, on, _, _| crate::autostart::set_enabled(on));
        div()
            // The test build is only there while its window is, and changes nothing in Windows.
            .when(!cfg!(debug_assertions), |d| {
                d.child(toggle(cx, "to-tray", "\u{E921}", "Keep running in the tray when closed", "Closing the window leaves Sharecrab by the clock, where its hotkeys keep working.", s.close_to_tray, |s, v| s.close_to_tray = v))
                    .child(heading("Sharecrab Viewer"))
                    .child(card_switch("viewer", "\u{E8B9}", "Use the built-in viewer", help, s.internal_viewer, viewer))
                    .children(guide)
                    .child(rule().my(px(SPACE_M)))
                    .child(card_switch("autostart", "\u{E7E8}", "Start with Windows", "It's also in Task Manager › Startup apps, where it can be switched too.", crate::autostart::is_enabled(), starts))
                    .child(toggle(cx, "start-in-tray", "\u{E921}", "Start in the tray", "When it starts with Windows: quietly by the clock. Off: the window opens, in the middle of the screen.", s.start_in_tray, |s, v| s.start_in_tray = v))
            })
            .child(toggle(
                cx,
                "corner-picture",
                "\u{E91B}",
                "Picture in the corner after a screenshot",
                "Shown a few seconds, longer while the pointer is on it. Click it to edit, right-click to close. Not shown over a fullscreen or borderless program.",
                s.toast_preview,
                |s, v| s.toast_preview = v,
            ))
            .child(toggle(
                cx,
                "notification",
                "\u{EA8F}",
                "Notification after each capture",
                "A Windows notification; click it to open the file. Not for screenshots while the picture in the corner is on.",
                s.show_notification,
                |s, v| s.show_notification = v,
            ))
    }

    /// The log, and settings and history as one file.
    pub(super) fn backup_part(&mut self, s: &Settings, cx: &mut Context<Self>) -> Div {
        let log = App::with(cx, |app, on: bool, _, cx| {
            app.edit(cx, |s| s.disable_logging = !on);
            crate::applog::set_enabled(on);
        });
        let open_log = btn("Open").tip("Open the log folder").click(|_, _| {
            let _ = std::fs::create_dir_all(crate::applog::folder());
            tasks::open_path(&crate::applog::folder());
        });
        let keep_sub = format!("Each save keeps the previous copy plus one a week, as ShareX; this keeps only the newest {} weekly ones.", s.backup_keep);
        let keep = num("backup-keep", s.backup_keep as f64, 1.0..=100.0, App::put(cx, |s, v: f64| s.backup_keep = v as u32)).enabled(s.backup_cleanup);
        let export = App::on(cx, |app, _, cx| {
            let t = crate::naming::now();
            let name = format!("Sharecrab-{:04}-{:02}-{:02}-backup.zip", t.year, t.month, t.day);
            app.shared.settings().save();
            let question = move || {
                let to = rfd::FileDialog::new().set_title("Save a Sharecrab backup").set_file_name(name).add_filter("Sharecrab backup", &["zip"]).save_file()?;
                Some((crate::backup::export(&to, true), to))
            };
            ask(cx, question, |app, (done, to), _| match done {
                Ok(what) => app.toast(format!("Saved {what} to {} — don't share it: it can hold upload keys.", to.display()), false),
                Err(e) => app.toast(format!("Couldn't save the backup: {e}"), true),
            });
        });
        let import = App::on(cx, |_, _, cx| {
            let question = || rfd::FileDialog::new().set_title("Open a Sharecrab backup").add_filter("Sharecrab backup", &["zip"]).pick_file();
            ask(cx, question, |app, from, cx| match crate::backup::read(&from) {
                Ok(Some(r)) => app.restore(r, cx),
                Err(e) => app.toast(format!("Couldn't read the backup: {e}"), true),
                // Not a Sharecrab backup: maybe one from ShareX.
                Ok(None) => app.offer_import(crate::sharex_import::read_backup(&from), false),
            });
        });
        let folder = btn("Open backup folder").click(|_, _| {
            let d = crate::backup::dir();
            let _ = std::fs::create_dir_all(&d);
            tasks::open_path(&d);
        });
        div()
            .child(card(
                "\u{E7C3}",
                "Keep a log on this PC",
                "One file a month in Documents\\Sharecrab\\Logs: how Sharecrab started, its hotkeys, captures, uploads and problems. It never leaves this PC.",
                row().child(open_log).child(switch("log", !s.disable_logging, log)),
            ))
            .child(card("\u{E81C}", "Clean up old weekly backups", &keep_sub, row().child(keep.boxed()).child(switch("backup-cleanup", s.backup_cleanup, App::put(cx, |s, v| s.backup_cleanup = v)))))
            .child(card_below(
                "\u{E74E}",
                "Back up or restore",
                "Settings and history in one file (it can hold upload keys: don't share it).",
                wrap().child(btn("Export settings and history…").click(export)).child(btn("Open a Sharecrab backup…").click(import)).child(folder),
            ))
    }

    /// Settings and history from a backup; what's in the history already stays.
    pub(super) fn restore(&mut self, r: crate::backup::Restored, cx: &mut Context<Self>) {
        let what = if r.settings.is_some() { "settings and " } else { "" };
        let before = self.shared.settings().screenshots_root();
        if let Some(mut restored) = r.settings {
            restored.keep_from(&self.shared.settings());
            self.edit(cx, |s| *s = restored);
        }
        let mut added = 0;
        for it in r.history {
            if !self.items.iter().any(|i| i.id == it.id || i.path.eq_ignore_ascii_case(&it.path)) {
                self.items.push(it);
                added += 1;
            }
        }
        self.items.sort_by_key(|i| std::cmp::Reverse(i.unix));
        let mut oldest_first = self.items.clone();
        oldest_first.reverse();
        history::rewrite(&oldest_first);
        self.toast(format!("Backup restored: {what}{added} history item{}.", s_of(added)), false);
        self.folder_changed(before, cx);
    }

    pub(super) fn page_part(&mut self, page: Page, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Div {
        match page {
            Page::Hotkeys => hotkey_settings(s, &self.hotkey_problems, cx),
            Page::Destinations => self.destinations(s, cx),
            Page::CustomUploader => self.uploader_part(s, window, cx),
            Page::About => self.about_part(s, window, cx),
            _ => div(),
        }
    }
}
