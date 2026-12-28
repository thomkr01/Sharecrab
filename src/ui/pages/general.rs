//! The general parts of Settings.

use super::*;

impl App {
    pub(in crate::ui) fn settings_part(&mut self, show: Part, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (id, body) = match show {
            Part::General(k) => (("general", k), self.general_part(k, s, window, cx)),
            Part::Task(k) => (("task", k), self.task_part(k, s, cx)),
            Part::Page(p) => (("page", 0), self.page_part(p, s, window, cx)),
        };
        let least = if matches!(show, Part::Page(Page::Hotkeys)) { HOTKEYS_LEAST } else { 420.0 };
        // Narrower than this, it goes sideways (the wheel still scrolls the whole part).
        let mut d = div().id(id).w_full().overflow_x_scroll().track_scroll(&self.seen.sideways).child(body.min_w(px(least)));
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
                    .child(card("\u{E90F}", crate::sys::Depends::ActionsToolbar.name(), "A small bar of buttons that stays on top; drag it by its dots, right-click closes it.", btn(if crate::native::toolbar_open() { "Hide it" } else { "Show it" }).click(show)))
                    .child(card_below("\u{E700}", crate::sys::Depends::ToolbarButtons.name(), "Changes show the next time the toolbar opens.", div().flex().flex_wrap().gap_y(px(SPACE_XS)).children(ticks)))
            }
            5 => self.backup_part(s, cx),
            _ => {
                let local = App::on(cx, |_, _, cx| {
                    let read = || crate::sharex_import::find_local().map(|dir| crate::sharex_import::read_folder(&dir));
                    in_background_as(cx, Code::Import, read, |app, found, _| match found {
                        Some(Some(found)) => app.offer_import(found, false),
                        None => {}
                        Some(None) => app.toast("ShareX isn't set up on this PC. Use a backup from another PC instead.", true),
                    });
                });
                let file = App::on(cx, |_, _, cx| {
                    let question = || {
                        let f = rfd::FileDialog::new()
                            .set_title("Pick a ShareX backup (ShareX › Application settings › Export backup)")
                            .add_filter("ShareX backup", &crate::sys::files::kinds(&["sxb", "zip"]))
                            .pick_file()?;
                        crate::faults::run(Code::Import, || crate::sharex_import::read_backup(&f))
                    };
                    ask(cx, question, |app, found, _| app.offer_import(found, false));
                });
                let folder = App::on(cx, |_, _, cx| {
                    let question = || {
                        let f = rfd::FileDialog::new().set_title("Pick the ShareX folder (it holds ApplicationConfig.json)").pick_folder()?;
                        crate::faults::run(Code::Import, || crate::sharex_import::read_folder(&f))
                    };
                    ask(cx, question, |app, found, _| app.offer_import(found, false));
                });
                let buttons = wrap()
                    .children(cfg!(windows).then(|| btn("From this PC's ShareX…").click(local)))
                    .child(btn("From another PC: backup file (.sxb)…").click(file))
                    .child(btn("From a copied ShareX folder…").click(folder));
                div().child(card_below("\u{E8C8}", "Bring over a ShareX setup", "Settings, folders, hotkeys, online destinations, history and saved files.", buttons))
            }
        }
    }

    /// General: the window, the viewer, starting with Windows, what's shown after a capture.
    pub(super) fn start_part(&mut self, s: &Settings, cx: &mut Context<Self>) -> Div {
        let help = if crate::install::is_installed_copy() {
            words::VIEWER_HOW
        } else {
            words::VIEWER_WHEN_INSTALLED
        };
        let viewer = App::with(cx, |app, on: bool, _, cx| {
            let guide = if !on && crate::install::is_installed_copy() { crate::associations::restore_guide() } else { None };
            if crate::associations::toggle(on) {
                app.viewer_restore = guide;
                app.edit(cx, |s| s.internal_viewer = on);
            } else {
                app.toast(words::VIEWER_TROUBLE, true);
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
                d.child(toggle(cx, "to-tray", "\u{E921}", words::TO_TRAY, words::TO_TRAY_HOW, s.close_to_tray, |s, v| s.close_to_tray = v))
                    .child(heading("Sharecrab Viewer"))
                    .child(card_switch("viewer", "\u{E8B9}", "Use the built-in viewer", help, s.internal_viewer, viewer))
                    .children(guide)
                    .child(rule().my(px(SPACE_M)))
                    .child(card_switch("autostart", "\u{E7E8}", crate::sys::Depends::StartsWithSystem.name(), words::STARTS_HOW, crate::autostart::is_enabled(), starts))
                    .child(toggle(cx, "start-in-tray", "\u{E921}", words::START_HIDDEN, words::STARTS_IN_TRAY, s.start_in_tray, |s, v| s.start_in_tray = v))
            })
            .child(toggle(
                cx,
                "corner-picture",
                "\u{E91B}",
                words::PREVIEW,
                words::PREVIEW_HOW,
                s.toast_preview,
                |s, v| s.toast_preview = v,
            ))
            .child(toggle(
                cx,
                "notification",
                "\u{EA8F}",
                "Notification after each capture",
                words::NOTIFIES,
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
        let keep_sub = format!("Each save keeps the previous copy plus one a week, as ShareX; this keeps only the newest {} weekly ones of the settings and of the history.", s.backup_keep);
        let keep = num("backup-keep", s.backup_keep as f64, 1.0..=100.0, App::put(cx, |s, v: f64| s.backup_keep = v as u32)).enabled(s.backup_cleanup);
        let export = App::on(cx, |app, _, cx| {
            let t = crate::naming::now();
            let name = format!("Sharecrab-{:04}-{:02}-{:02}-backup.zip", t.year, t.month, t.day);
            app.shared.settings().save();
            let question = move || {
                let to = tasks::ask_where(rfd::FileDialog::new().set_title("Save a Sharecrab backup").set_file_name(name).add_filter("Sharecrab backup", &["zip"]), "zip")?;
                Some((crate::backup::export(&to, true), to))
            };
            ask(cx, question, |app, (done, to), _| match done {
                Ok(what) => app.toast(format!("Saved {what} to {} — don't share it: it can hold upload keys.", to.display()), false),
                Err(e) => crate::faults::report(Code::SaveAs, e),
            });
        });
        let import = App::on(cx, |_, _, cx| {
            let question = || {
                let from = rfd::FileDialog::new().set_title("Open a Sharecrab backup").add_filter("Sharecrab backup", &crate::sys::files::kinds(&["zip"])).pick_file()?;
                // Not a Sharecrab backup: maybe one from ShareX.
                crate::faults::run(Code::Import, || crate::backup::read(&from).map(|r| r.ok_or_else(|| crate::sharex_import::read_backup(&from))))
            };
            ask(cx, question, |app, read, cx| match read {
                Ok(Ok(r)) => app.restore(r, cx),
                Err(e) => app.toast(format!("Couldn't read the backup: {e}"), true),
                Ok(Err(found)) => app.offer_import(found, false),
            });
        });
        let folder = btn("Open backup folder").click(|_, _| {
            let d = crate::safecopy::dir();
            let _ = std::fs::create_dir_all(&d);
            tasks::open_path(&d);
        });
        div()
            .child(card(
                "\u{E7C3}",
                "Keep a log on this PC",
                &format!("One file a month in {}: how Sharecrab started, its hotkeys, captures, uploads and problems. It never leaves this PC.", if cfg!(windows) { r"Documents\Sharecrab\Logs".into() } else { crate::applog::folder().display().to_string() }),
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
        // (`backup::read` has seen that they can be read.)
        let mut off = Vec::new();
        if let Some((restored, switched_off)) = r.settings.and_then(|text| Settings::restored(&text, &self.shared.settings()).ok()) {
            self.edit(cx, |s| *s = restored);
            // (Own changes stay, beside the themes that came. Then the one in use now is open.)
            if self.keep_changes(cx) {
                self.theme_draft = super::themes::ThemeDraft::of_settings(&self.shared.settings());
            }
            off = switched_off;
        }
        let added = history::add_to_list(&mut self.items, r.history.clone());
        history::change(move |all| _ = history::add_missing(all, r.history.clone()));
        let unread = if r.unread == 0 { String::new() } else { format!(" {} of its items couldn't be read.", r.unread) };
        let done = format!("Backup restored: {what}{added} history item{}.{unread}", s_of(added));
        if off.is_empty() {
            self.toast(done, false);
        } else {
            self.report = Some(dialogs::Report { title: "Your backup is restored", done: vec![done], left_out: "Not taken over, as they weren't on in this Sharecrab. If they are yours, set them again:", skipped: off });
        }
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
