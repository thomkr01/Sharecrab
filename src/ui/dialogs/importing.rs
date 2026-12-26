//! Bringing settings and pictures over from ShareX.

use super::*;

/// What's to happen to a place where ShareX saved files.
pub(super) fn action_for(transfer: &[(PathBuf, FileAction)], place: &Path) -> FileAction {
    transfer.iter().find(|t| t.0 == place).map(|t| t.1).unwrap_or(FileAction::Leave)
}

pub(super) fn set_action(transfer: &mut Vec<(PathBuf, FileAction)>, place: &Path, a: FileAction) {
    transfer.retain(|t| t.0 != place);
    if a != FileAction::Leave {
        transfer.push((place.into(), a));
    }
}

/// What came over from a ShareX setup or a backup, and under `left_out` what didn't.
pub(in crate::ui) struct Report {
    pub title: &'static str,
    pub done: Vec<String>,
    pub left_out: &'static str,
    pub skipped: Vec<String>,
}

impl App {
    // ------------------------------------------------------------- bringing a ShareX setup over

    /// Offer to bring over a ShareX setup found in a folder or backup file.
    pub(in crate::ui) fn offer_import(&mut self, found: Result<crate::sharex_import::Found, String>, automatic: bool) {
        // (It was read in the background: another one can be open, or being brought over, by now.)
        if self.import.is_some() {
            return;
        }
        match found {
            Ok(found) => {
                let mut choices = crate::sharex_import::Choices::default();
                // A backup from another PC points at folders that may not exist here.
                choices.use_folder = found.folder.is_some();
                // Suggested: move ShareX's screenshots folder over to Sharecrab's (a rename, with a
                // link left behind). Other places are left where they are unless changed.
                if let Some(shots) = found.folder.as_ref().map(|f| f.join("Screenshots")) {
                    if found.locations.iter().any(|l| l.path == shots) {
                        choices.transfer.push((shots, FileAction::Move));
                    }
                }
                self.import = Some(ImportPrompt { found, choices, running: false, automatic });
            }
            Err(e) => self.toast(format!("Couldn't read that ShareX setup: {e}"), true),
        }
    }

    pub(super) fn report_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let Report { title, done, left_out, skipped } = self.report.as_ref()?;
        let mut list = col().children(done.iter().map(|d| label(&format!("✔ {d}"), pal().text)));
        if !skipped.is_empty() {
            list = list.child(strong(*left_out).mt(px(SPACE_S))).children(skipped.iter().map(|k| weak(format!("• {k}"))));
        }
        let body = col().child(scroll("report-list", list).most(360.0)).child(row().justify_center().mt(px(SPACE_S)).child(btn("Done").large().click(App::on(cx, |app, _, _| app.report = None))));
        Some(dialog("report", *title, 480.0, App::on(cx, |app, _, _| app.report = None), body).into_any_element())
    }

    pub(super) fn import_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chosen = self.shared.settings().screenshots_folder.clone();
        let im = self.import.as_mut()?;
        let moving_shots = im.found.folder.as_ref().map(|f| f.join("Screenshots")).is_some_and(|s| action_for(&im.choices.transfer, &s) == FileAction::Move);
        if moving_shots {
            // The folder becomes Sharecrab's, so new captures simply go there.
            im.choices.use_folder = false;
        }
        let p = pal();
        let (f, c) = (&im.found, &im.choices);
        let tick = |id: &'static str, ok: bool, on: bool, s: &'static str, set: fn(&mut crate::sharex_import::Choices, bool)| {
            if !ok {
                return check(id, on, s, |_, _, _| {}).opacity(0.4).cursor_default();
            }
            check(id, on, s, App::with(cx, move |app, v, _, _| {
                if let Some(im) = app.import.as_mut() {
                    set(&mut im.choices, v);
                }
            }))
        };
        let mut body = col()
            .child(strong("Bring over your ShareX setup?").text_size(px(HEADING_SIZE)))
            .child(weak(format!("Found ShareX at {}", f.label)))
            .child(text(format!("It has: {}.", f.summary())).mb(px(SPACE_S)))
            .child(tick("import-settings", f.app.is_some(), c.settings, "Settings: capture, image, file names, recording, text reading", |c, v| c.settings = v));
        body = if moving_shots {
            // (Another folder that was chosen for captures stays.)
            let stays = !chosen.trim().is_empty() && f.folder.as_ref().is_none_or(|f| std::path::Path::new(chosen.trim()) != f.join("Screenshots"));
            let says = if stays { format!("✔ Your ShareX screenshots go to Sharecrab's folder ({})", c.own_folder.display()) } else { format!("✔ New captures go to Sharecrab's folder ({}), together with your moved ShareX screenshots", c.own_folder.display()) };
            body.child(label(&says, p.accent))
        } else {
            body.child(tick("import-folder", f.app.is_some() && c.settings && f.folder.is_some(), c.use_folder, "Keep saving new captures in ShareX's screenshots folder", |c, v| c.use_folder = v))
        };
        body = body
            .child(tick("import-hotkeys", f.hotkeys.is_some(), c.hotkeys, "Hotkeys", |c, v| c.hotkeys = v))
            .child(tick("import-destinations", f.uploaders.is_some(), c.destinations, "Online destinations and custom uploaders", |c, v| c.destinations = v))
            .child(tick("import-history", f.history.is_some(), c.history, "History and saved files, with their online links", |c, v| c.history = v))
            .child(gap(0.0));
        if f.locations.is_empty() {
            body = body.child(weak("No saved files were found on this PC."));
        } else {
            body = body.child(strong("Places where ShareX saved files:"));
            for (i, loc) in f.locations.iter().enumerate() {
                let path = loc.path.display().to_string();
                let all = [FileAction::Leave, FileAction::Copy, FileAction::Move];
                let now = action_for(&c.transfer, &loc.path);
                let at = loc.path.clone();
                let pick = App::with(cx, move |app, k: usize, _, _| {
                    if let Some(im) = app.import.as_mut() {
                        set_action(&mut im.choices.transfer, &at, all[k]);
                    }
                });
                let what = div().id(("place", i)).w(px(280.0)).min_w_0().child(div().w(px(280.0)).truncate().child(path.clone())).child(small(format!("{} file{}, {} · {}", loc.files, s_of(loc.files), human_size(loc.bytes), loc.why))).tip(path);
                body = body.child(row().child(what).child(dropdown(format!("place-{i}"), all.map(|a| a.label()), all.iter().position(|a| *a == now), pick).width(170.0)));
            }
            let copy_bytes: u64 = f.locations.iter().filter(|l| action_for(&c.transfer, &l.path) == FileAction::Copy).map(|l| l.bytes).sum();
            let moving = c.transfer.iter().any(|t| t.1 == FileAction::Move);
            if c.transfer.is_empty() {
                body = body.child(small("Files stay where they are and still show in your history."));
            }
            if copy_bytes > 0 {
                body = body.child(small(format!("Copy: {} more disk space; ShareX keeps its own files.", human_size(copy_bytes))));
            }
            if moving {
                body = body
                    .child(small("Move: the folder is renamed into Sharecrab (instant, no extra space). The files are no longer in two places."))
                    .child(tick("import-link", true, c.leave_link, "Leave a link at the old place so pinned folders, shortcuts and ShareX keep working", |c, v| c.leave_link = v));
                if !c.leave_link {
                    body = body.child(small("Without it, pins and shortcuts to the old folder break and ShareX loses these files.").text_color(pal().red));
                }
            }
        }
        body = if im.running {
            body.child(row().mt(px(SPACE_M)).child(spinner(window)).child("Bringing it over…"))
        } else {
            let mut buttons = row().justify_center().mt(px(SPACE_M)).child(btn("Bring it over").main().large().click(App::on(cx, |app, _, _| app.bring_over()))).child(btn("Not now").large().click(App::on(cx, |app, _, _| app.import = None)));
            if im.automatic {
                buttons = buttons.child(btn("Don't ask again").large().click(App::on(cx, |app, _, cx| {
                    app.edit(cx, |s| s.sharex_import_asked = true);
                    app.import = None;
                })));
            }
            body.child(buttons)
        };
        Some(over("import", 470.0, |_, _| {}, body).into_any_element())
    }

    pub(super) fn bring_over(&mut self) {
        let Some(im) = self.import.as_mut() else { return };
        im.running = true;
        let (found, choices, history, shared) = (im.found.clone(), im.choices.clone(), self.items.clone(), self.shared.clone());
        crate::working::spawn_as(Code::Import, move || {
            let out = crate::sharex_import::apply(&found, choices, &shared.settings(), &history);
            shared.send(Event::ShareXImported(Box::new(out)));
        });
    }
}
