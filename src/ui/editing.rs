//! The image editor: opening, saving and leaving it.

use super::*;

// ------------------------------------------------------------- the image editor

impl crate::editor::Editor {
    /// The guides switch and the kept colours, from the settings.
    pub(crate) fn set_choices(&mut self, s: &Settings) {
        let load = |v: &[[u8; 4]]| v.iter().map(|c| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])).collect();
        self.guides = s.editor_guides;
        self.recent_colors = load(&s.editor_recent_colors);
        self.favorite_colors = load(&s.editor_favorite_colors);
    }

    /// The settings can change while a picture is open: the model is chosen, or a colour is kept in
    /// another place.
    fn follow(&mut self, s: &Settings) {
        let model = s.bg_model.trim();
        self.bg_model = (!model.is_empty()).then(|| (PathBuf::from(model), s.bg_gpu));
        self.set_choices(s);
    }

    /// Puts them into the settings.
    pub(crate) fn choices(&self) -> impl FnOnce(&mut Settings) + 'static {
        let bytes = |v: &[Color32]| v.iter().map(|c| c.to_srgba_unmultiplied()).collect::<Vec<_>>();
        let (guides, recent, favorite) = (self.guides, bytes(&self.recent_colors), bytes(&self.favorite_colors));
        move |s| (s.editor_guides, s.editor_recent_colors, s.editor_favorite_colors) = (guides, recent, favorite)
    }
}

/// The editor's own window: the editor, and the question when it's left with unsaved edits.
pub(super) struct EditorWindow {
    pub(super) app: Entity<App>,
    pub(super) focus: FocusHandle,
    pub(super) _seen: [gpui::Subscription; 2],
}

impl Render for EditorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        begin_view(window);
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let app = self.app.clone();
        let (page, question, toasts) = app.update(cx, |app, cx| {
            app.tick(cx);
            (app.editor_page(window, cx), app.leaving_view(cx), app.toasts_view(window, cx))
        });
        window::hold_sign_out(hwnd_of(window), app.read(cx).at_stake(cx), true);
        let page = sheet()
            .id("editor-window")
            .relative()
            .track_focus(&self.focus)
            // The question's keys come before the editor's.
            .capture_any_mouse_down(|_, _, _| mouse_used())
            .capture_key_down(move |e, w, cx| {
                if walk(e, w, cx) || !for_control(e, w, cx) && app.update(cx, |app, cx| app.leaving_key(e, cx)) {
                    cx.stop_propagation();
                }
            })
            .child(div().size_full().pl(px(SPACE_L)).pr(px(SPACE_M)).pt(px(SPACE_M)).pb(px(SPACE_S)).child(page))
            .children(question)
            // (What it says of saving and copying: the main window can be behind this one, or closed.)
            .child(toasts);
        window::framed(&editor_title(), crate::titlebar::Bar::Other, page, window)
    }
}

/// The switch of the search in pictures didn't work.
pub(super) fn text_trouble(on: bool, e: &std::io::Error) -> String {
    match on {
        true => format!("The text in pictures can't be searched: {e}"),
        false => format!("The text that was read in pictures may still be on this PC: {e}. Turn \"Search text in pictures\" on and off again."),
    }
}

/// The format an edited picture is saved over this file in; None: that kind can't hold one.
pub(super) fn saved_as(path: &Path) -> Option<image::ImageFormat> {
    use image::ImageFormat::*;
    let format = image::ImageFormat::from_path(path).ok()?;
    matches!(format, Png | Jpeg | WebP | Bmp | Tiff | Tga | Qoi).then_some(format)
}

/// Save a picture over a file, in that file's format. Returns the new size in bytes. The file is
/// only touched once the new picture is ready.
pub(super) fn save_picture(img: &image::RgbaImage, path: &Path, jpeg_quality: u8) -> std::io::Result<u64> {
    let format = saved_as(path).ok_or_else(|| std::io::Error::other("this kind of file can't be saved"))?;
    let bytes = if format == image::ImageFormat::Jpeg {
        crate::encode::jpeg_bytes(img, jpeg_quality).map_err(std::io::Error::other)?
    } else {
        let mut bytes = std::io::Cursor::new(Vec::new());
        img.write_to(&mut bytes, format).map_err(std::io::Error::other)?;
        bytes.into_inner()
    };
    crate::savefile::write_whole(path, &bytes)?;
    Ok(bytes.len() as u64)
}

/// Every kind offered for saving over really works.
#[cfg(test)]
#[test]
pub(super) fn edited_pictures_are_saved_over() {
    let img = image::RgbaImage::from_pixel(300, 20, image::Rgba([9, 8, 7, 200]));
    let file = |ext: &str| std::env::temp_dir().join(format!("sharecrab-save-{}.{ext}", std::process::id()));
    for ext in crate::viewer::IMAGES {
        let p = file(ext);
        std::fs::write(&p, "before").unwrap();
        match saved_as(&p) {
            Some(_) => {
                assert!(save_picture(&img, &p, 90).is_ok(), "{ext}");
                assert_eq!(crate::picturefiles::still(&p).unwrap().dimensions(), (300, 20), "{ext}");
            }
            None => {
                assert!(save_picture(&img, &p, 90).is_err());
                assert_eq!(std::fs::read(&p).unwrap(), b"before", "{ext}");
            }
        }
        let _ = std::fs::remove_file(&p);
    }
    assert!(saved_as(&file("jfif")).is_some() && saved_as(&file("svg")).is_none());
}

impl App {
    /// Open a picture in the editor's window, once what it draws is made in the background.
    pub(super) fn open_editor(&mut self, mut ed: crate::editor::Editor, cx: &mut Context<Self>) {
        // Previews go on with the open editor at once.
        if self.shot.is_some() {
            return self.editor_ready(ed, cx);
        }
        self.opening += 1;
        let job = faults::background(cx.background_executor(), Code::Action, ed.drawn());
        cx.spawn(async move |this, cx| {
            if let Some(drawn) = job.await {
                ed.set_drawn(drawn);
            }
            let _ = this.update(cx, |app, cx| {
                app.opening -= 1;
                app.editor_ready(ed, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// One with unsaved edits in the editor is asked about first; more pictures wait their turn.
    pub(super) fn editor_ready(&mut self, ed: crate::editor::Editor, cx: &mut Context<Self>) {
        let busy = self.editor.as_ref().is_some_and(|e| e.read(cx).at_stake());
        self.next_editors.push_back(ed);
        if busy {
            self.ask_leave(Leave::Next);
        } else {
            self.next_editor(cx);
        }
        // Previews (pictures of the app) show the editor inside the main window.
        if self.shot.is_some() {
            self.go_now(Page::Editor);
        } else {
            self.show_editor(cx);
        }
    }

    pub(super) fn open_editor_file(&mut self, p: &Path, cx: &mut Context<Self>) {
        if self.shot.is_some() {
            return self.opened(p, crate::picturefiles::still(p), cx);
        }
        // (What is drawn now would be lost.)
        if self.quitting {
            return;
        }
        self.opening += 1;
        let path = p.to_path_buf();
        let used = crate::working::InUse::start(p);
        let job = faults::background(cx.background_executor(), Code::Action, {
            let path = path.clone();
            move || crate::picturefiles::still(&path)
        });
        cx.spawn(async move |this, cx| {
            let img = job.await;
            let _ = this.update(cx, |app, cx| {
                app.opening -= 1;
                if let Some(img) = img {
                    app.opened(&path, img, cx);
                }
                cx.notify();
            });
            drop(used);
        })
        .detach();
    }

    pub(super) fn opened(&mut self, p: &Path, img: Result<image::RgbaImage, String>, cx: &mut Context<Self>) {
        match img {
            // Kinds that can't hold the edited picture (an SVG): "Save" makes a new picture.
            Ok(img) => self.open_editor(crate::editor::Editor::new(img, saved_as(p).map(|_| p.to_path_buf()), None), cx),
            Err(e) => {
                self.toast(format!("Couldn't open the picture: {e}"), true);
                self.bring_to_front(cx);
            }
        }
    }

    pub(super) fn put_editor(&mut self, mut ed: crate::editor::Editor, cx: &mut Context<Self>) {
        self.drop_editor(cx);
        let s = self.shared.settings();
        ed.set_choices(&s);
        let ed = cx.new(|_| ed);
        cx.subscribe(&ed, |app, ed, out, cx| {
            app.editor_says(&ed, out, cx);
            cx.notify();
        })
        .detach();
        self.editor = Some(ed);
    }

    /// The next waiting picture takes the editor. False: none waits.
    pub(super) fn next_editor(&mut self, cx: &mut Context<Self>) -> bool {
        let next = self.next_editors.pop_front();
        next.map(|ed| self.put_editor(ed, cx)).is_some()
    }

    pub(super) fn show_qr(&mut self, qr: QrView, cx: &mut Context<Self>) {
        if let Some(pic) = self.qr.replace(qr).and_then(|q| q.pic) {
            pic.free(cx);
        }
    }

    /// The editor goes, with its pictures on the graphics card.
    pub(super) fn drop_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(old) = self.editor.take() {
            old.update(cx, |ed, cx| ed.free(cx));
        }
    }

    /// Closed: the next picture opens in its window, or that goes too.
    pub(super) fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.leaving = None;
        if self.next_editor(cx) {
            return self.show_editor(cx);
        }
        self.drop_editor(cx);
        if let Some(w) = self.editor_window.take() {
            close_window(w, cx);
        }
    }

    /// The editor's window ("Sharecrab editor"), beside the main one under the same taskbar icon:
    /// made, or brought forward when it's open. It opens even while the main window sits in the
    /// tray. In front of everything; only a game that has the screen to itself (exclusive
    /// fullscreen, which switching away would knock out) keeps it.
    pub(super) fn show_editor(&mut self, cx: &mut Context<Self>) {
        if self.shot.is_some() || self.editor.is_none() {
            return;
        }
        let app = cx.entity();
        let comes = if crate::gamecap::exclusive_fullscreen() { Comes::Behind } else { Comes::InFront };
        cx.defer(move |cx| {
            if let Some(w) = app.read(cx).editor_window {
                if comes == Comes::InFront {
                    let _ = w.update(cx, |_, window, _| raise_window(hwnd_of(window)));
                }
                return;
            }
            let owner = app.clone();
            own_window(cx, &editor_title(), (1180.0, 800.0), Some(LEAST), comes, move |window, cx| {
                let app = owner.clone();
                let me = window.window_handle();
                // Closed again while its window was being made.
                if app.read(cx).editor.is_none() {
                    close_window(me, cx);
                }
                app.update(cx, |app, _| app.editor_window = app.editor.is_some().then_some(me));
                window::on_closing(window, cx, move |_, cx| app.update(cx, |app, cx| app.editor_closing(cx)));
                cx.new(|cx| EditorWindow {
                    focus: cx.focus_handle(),
                    _seen: [cx.observe(&owner, |_, _, cx| cx.notify()), cx.on_focus_lost(window, |_: &mut EditorWindow, window, cx| cx.defer_in(window, |view, window, cx| {
                        window.focus(&view.focus, cx);
                        cx.notify();
                    }))],
                    app: owner,
                })
            });
        });
    }

    /// Why the editor's window can't just go, for Windows to show when it signs out or shuts down.
    pub(super) fn at_stake(&self, cx: &Cx) -> Option<&'static str> {
        let open = self.editor.as_ref().map(|e| e.read(cx));
        open.into_iter().chain(&self.next_editors).any(|e| e.at_stake()).then_some("Your picture in the editor isn't saved yet.")
    }

    /// The editor window's close button: closing it with changes that aren't saved asks first.
    pub(super) fn editor_closing(&mut self, cx: &mut Context<Self>) -> bool {
        cx.notify();
        if self.leaving.is_some() || self.editor.as_ref().is_some_and(|e| e.read(cx).at_stake()) {
            if self.leaving.is_none() {
                self.ask_leave(Leave::Close);
            }
            // (Windows can ask too, when it signs out.)
            self.show_editor(cx);
            return false;
        }
        if self.next_editor(cx) {
            return false;
        }
        self.drop_editor(cx);
        self.leaving = None;
        self.editor_window = None;
        true
    }

    pub(super) fn editor_page(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(ed) = self.editor.clone() else {
            let open = App::on(cx, |_, _, cx| {
                ask(cx, || rfd::FileDialog::new().add_filter("Pictures", &crate::sys::files::kinds(crate::history::PICTURES)).pick_file(), |app, f, cx| app.open_editor_file(&f, cx));
            });
            return col()
                .items_start()
                .child(weak("No picture is open. Right-click a picture and choose \"Edit\", or use Tools › Image editor."))
                .child(btn("Open a picture…").click(open))
                .into_any_element();
        };
        let s = self.shared.settings();
        ed.update(cx, |ed, _| ed.follow(&s));
        let title = ed.read(cx).title();
        div().flex().flex_col().size_full().min_h_0().gap(px(SPACE_XS)).child(weak(title).flex_none()).child(div().flex_1().min_h_0().w_full().child(ed)).into_any_element()
    }

    /// What was chosen in the editor.
    pub(super) fn editor_says(&mut self, ed: &Entity<crate::editor::Editor>, out: &crate::editor::Outcome, cx: &mut Context<Self>) {
        use crate::editor::Outcome;
        match out {
            Outcome::Remember => {
                let choices = ed.read(cx).choices();
                self.edit(cx, choices);
            }
            // Closing with edits that aren't saved: asked first.
            Outcome::Close if ed.read(cx).at_stake() => self.ask_leave(Leave::Close),
            out => {
                // Closed (saved, or Close without changes): its window goes.
                if !self.editor_outcome(ed, out, cx) {
                    self.close_editor(cx);
                }
            }
        }
    }

    /// Do what was chosen in the editor. Returns whether the editor stays open.
    pub(super) fn editor_outcome(&mut self, ed: &Entity<crate::editor::Editor>, out: &crate::editor::Outcome, cx: &mut Context<Self>) -> bool {
        use crate::editor::Outcome;
        match out {
            Outcome::Done(img) => {
                let (pending, source, edited, original) = {
                    let e = ed.read(cx);
                    (e.pending.clone(), e.source.clone(), e.unsaved(), e.is_original(img))
                };
                if let Some(mut p) = pending {
                    // (What was drawn on the screen before is in it, too.)
                    let edited = edited || p.info.edited;
                    // (Not `edited`: that's no longer so once a copy was saved or uploaded.)
                    p.info.edited |= !original;
                    // A new capture: now run the rest of the after-capture steps with the drawing in it.
                    self.finish_capture(p, img.clone(), edited);
                    false
                } else if let Some(path) = source {
                    let quality = self.shared.settings().jpeg_quality;
                    crate::squeeze::forget(&path);
                    let saved = self.change_picture(&path, || save_picture(img, &path, quality));
                    self.wake_reader();
                    match saved {
                        Ok(bytes) => {
                            // (One file can be in the history more than once.)
                            let name = crate::os::files::one_name(&path);
                            for it in self.items.iter_mut().filter(|i| crate::os::files::one_name(Path::new(&i.path)) == name) {
                                self.thumbs.forget(&it.path, cx);
                                it.bytes = bytes;
                                it.width = img.width();
                                it.height = img.height();
                                history::append(it);
                            }
                            self.tidy_thumbs(cx);
                            // The edited picture is the one on the clipboard now.
                            let copied = tasks::copy_image(img).is_ok();
                            self.toast(format!("Saved {}{}", path.display(), if copied { " and copied" } else { "" }), false);
                            false
                        }
                        Err(error) => {
                            self.still_in_editor(&tasks::Trouble { path, error }, cx);
                            true
                        }
                    }
                } else {
                    // A picture from no file: saved as a new one.
                    !self.save_edited(img, cx)
                }
            }
            Outcome::SaveCopy(img) => {
                if self.save_edited(img, cx) {
                    ed.update(cx, |ed, _| ed.mark_saved());
                }
                true
            }
            Outcome::Copy(img) => {
                match tasks::copy_image(img) {
                    Ok(()) => self.toast("Copied to clipboard", false),
                    Err(e) => faults::report(Code::CopyPicture, e),
                }
                true
            }
            Outcome::Upload(img) => {
                match self.save_new_picture(img, as_it_is("Edited")) {
                    Ok((item, says)) => {
                        if let Some(s) = says {
                            self.toast(s, true);
                        }
                        ed.update(cx, |ed, _| ed.mark_saved());
                        tasks::start_upload(self.shared.clone(), item);
                    }
                    Err(t) => self.still_in_editor(&t, cx),
                }
                true
            }
            Outcome::Pin(img) => {
                self.add_pin(img.clone(), cx);
                true
            }
            Outcome::Remember => true,
            Outcome::Close => false,
        }
    }

    /// Save the edited picture as a new one and copy it. Returns whether it was saved.
    pub(super) fn save_edited(&mut self, img: &image::RgbaImage, cx: &mut Context<Self>) -> bool {
        match self.save_new_picture(img, as_it_is("Edited")) {
            Ok((item, says)) => {
                let copied = tasks::copy_image(img).is_ok();
                let wrong = says.is_some();
                self.toast(says.unwrap_or_else(|| format!("Saved as {}{}", item.file_name(), if copied { " and copied" } else { "" })), wrong);
                true
            }
            Err(t) => {
                self.still_in_editor(&t, cx);
                false
            }
        }
    }

    /// The editor's picture couldn't be saved: it stays there.
    pub(super) fn still_in_editor(&mut self, t: &tasks::Trouble, cx: &mut Context<Self>) {
        let n = tasks::NotSaved::new(t, &self.shared.settings(), "The picture is still open in the editor: save it again when there's room.", tasks::Held::Nothing);
        self.not_saved(*n, cx);
    }

    /// A capture that waited in the editor: the rest of its after-capture steps, with this picture.
    /// `edited`: drawn on in the editor; it's then always saved, so it's in the gallery.
    pub(super) fn finish_capture(&self, p: crate::editor::Pending, img: image::RgbaImage, edited: bool) {
        let shared = self.shared.clone();
        let mut steps = p.steps.clone().unwrap_or_else(|| tasks::Steps::from(&shared.settings()));
        if edited {
            steps.save = true;
        }
        tasks::save_later(move || {
            tasks::after_capture_with(&shared, img, p.info, p.window, &p.source, steps);
        });
    }

    /// The editor has edits that aren't saved and is being left: two buttons, Discard and Save.
    /// Enter or Ctrl+S saves, D discards; Esc or a click beside it stays in the editor.
    pub(super) fn leaving_view(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let next = matches!(self.leaving.as_ref()?, Leave::Next).then_some(self.next_editors.len()).unwrap_or(0);
        let Some(ed) = self.editor.as_ref() else {
            self.leaving = None;
            return None;
        };
        let ed = ed.read(cx);
        let (title, mut body, no, yes) = match (ed.pending.is_some(), ed.unsaved()) {
            (true, true) => (
                "Keep your edits on this capture?",
                "Discarding the edits still finishes the capture, as it was taken.".to_string(),
                "Discard edits",
                "Save with edits",
            ),
            (true, false) => ("Finish this capture?", "The capture in the editor isn't finished yet.".to_string(), "Discard capture", "Save capture"),
            (false, _) => ("Save your changes?", format!("{} has changes that aren't saved yet.", ed.title()), "Discard changes", "Save changes"),
        };
        match next {
            0 => {}
            1 => body.push_str(" Another picture opens after."),
            n => body.push_str(&format!(" {n} more pictures open after.")),
        }
        let stay = App::on(cx, |app, _, _| app.stay_in_editor());
        let answer = App::with(cx, |app, k: usize, _, cx| app.leave_editor(k == 1, cx));
        Some(over("leave-editor", 440.0, stay, col().child(ask_head("\u{E74E}", title, body)).child(ask_buttons(&[(no, false), (yes, true)], answer))).into_any_element())
    }

    /// The question's keys. Returns whether one is open (the editor then gets none of them).
    pub(super) fn leaving_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.leaving.is_none() || self.editor.is_none() {
            return false;
        }
        let k = &e.keystroke;
        // Alt+F4 is Windows'.
        if k.modifiers.alt {
            return false;
        }
        if !e.is_held {
            match k.key.as_str() {
                "enter" => self.leave_editor(true, cx),
                "s" if k.modifiers.control => self.leave_editor(true, cx),
                "d" if !k.modifiers.control => self.leave_editor(false, cx),
                "escape" => self.stay_in_editor(),
                _ => {}
            }
        }
        cx.notify();
        true
    }

    /// Not with another picture waiting: that one needs an answer.
    pub(super) fn stay_in_editor(&mut self) {
        if !matches!(self.leaving, Some(Leave::Next)) {
            self.leaving = None;
        }
    }

    pub(super) fn leave_editor(&mut self, save: bool, cx: &mut Context<Self>) {
        let (Some(leave), Some(ed)) = (self.leaving.take(), self.editor.clone()) else { return };
        if save {
            // As it is before the typed text is put in: whether it was edited is asked of it later.
            let img = ed.update(cx, |ed, _| ed.finish());
            if self.editor_outcome(&ed, &crate::editor::Outcome::Done(img), cx) {
                // Not saved (the reason is shown): the question goes, so that another way to save can be
                // chosen. A picture that waits opens when this one is closed.
                return;
            }
        } else {
            // Left as it was: a waiting capture goes on without the edits.
            let e = ed.read(cx);
            if let (Some(p), true) = (e.pending.clone(), e.unsaved()) {
                let drawn = p.info.edited;
                self.finish_capture(p, e.original_image(), drawn);
            }
        }
        match leave {
            Leave::Close | Leave::Next => self.close_editor(cx),
            Leave::Quit | Leave::Install => {
                self.drop_editor(cx);
                self.leave_all(leave, cx);
            }
        }
    }

    /// Go on to `Quit` or `Install` when no picture in the editor or waiting for it is at stake.
    pub(super) fn leave_all(&mut self, to: Leave, cx: &mut Context<Self>) {
        // A picture that's still being opened: a moment later it can be asked about.
        if self.opening > 0 {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let _ = this.update(cx, |app, cx| app.leave_all(to, cx));
            })
            .detach();
            return;
        }
        // It keeps Sharecrab open until it's saved or discarded. (A recording is saved already.)
        if self.holds() {
            if let Some(w) = self.waiting.as_mut() {
                w.then = Some(to);
            }
            self.reopen_waiting(cx);
            return;
        }
        self.close_waiting(cx);
        let waits = if !self.reviews.is_empty() || !self.after_view.is_empty() {
            "A capture still waits for your choice in its window."
        } else if self.import.as_ref().is_some_and(|i| i.running) {
            "Your ShareX setup is still being brought over."
        } else {
            ""
        };
        if !waits.is_empty() {
            self.toast(waits, true);
            self.bring_to_front(cx);
            return;
        }
        while !self.editor.as_ref().is_some_and(|e| e.read(cx).at_stake()) {
            if !self.next_editor(cx) {
                self.close_editor(cx);
                return if matches!(to, Leave::Quit) { self.quit(cx) } else { self.install_now(cx) };
            }
        }
        self.ask_leave(to);
        self.show_editor(cx);
    }

    /// Asked to end by Windows or the setup, with no time for questions: the pictures at stake are saved.
    pub(super) fn save_all(&mut self, cx: &mut Context<Self>) {
        if let Some(w) = self.waiting.take() {
            w.files.into_iter().for_each(|f| (f.rest)());
            for (img, pending) in w.captures {
                let (img, pending) = crate::rescue::let_go(img, pending);
                self.save_at_exit(img, pending, cx);
            }
        }
        let unanswered: Vec<_> = self.reviews.drain(..).chain(self.after_view.drain(..).map(|v| (v.img, v.pending))).collect();
        for (img, pending) in unanswered {
            let (img, pending) = crate::rescue::let_go(img, pending);
            self.save_at_exit(img, pending, cx);
        }
        if let Some((img, edited)) = crate::frozen::take(cx) {
            let mut pending = as_it_is("Region");
            pending.info.edited = edited;
            self.save_at_exit(img, pending, cx);
        }
        loop {
            if let Some(ed) = self.editor.clone().filter(|e| e.read(cx).at_stake()) {
                let (img, mut pending) = ed.update(cx, |ed, _| (ed.finish(), ed.pending.clone().unwrap_or_else(|| as_it_is(""))));
                pending.info.edited |= !ed.read(cx).is_original(&img);
                self.save_at_exit(img, crate::editor::Pending { source: "Edited".into(), ..pending }, cx);
            }
            if !self.next_editor(cx) {
                return self.close_editor(cx);
            }
        }
    }

    /// Save a picture while Sharecrab ends. When no folder takes it, it waits in the window (see
    /// `end`).
    pub(super) fn save_at_exit(&mut self, img: image::RgbaImage, pending: crate::editor::Pending, cx: &mut Context<Self>) {
        let s = self.shared.settings();
        match self.save_new_picture(&img, pending.clone()) {
            Ok((_, None)) => {}
            Ok((_, Some(says))) => self.say_at_next_start(says, cx),
            Err(t) => {
                let size = img.as_raw().len() as u64;
                self.not_saved(*tasks::NotSaved::new(&t, &s, "", tasks::Held::Capture(Box::new((img, crate::editor::Pending { steps: as_it_is("").steps, ..pending })), size)), cx);
            }
        }
    }

    pub(super) fn say_at_next_start(&mut self, says: String, cx: &mut Context<Self>) {
        crate::applog::line(&format!("Error: {says}"));
        self.edit(cx, |s| s.at_next_start.push(says));
    }

    /// Save a picture as a new capture in the screenshots folder and add it to the history. With
    /// what to say when that folder didn't take it and another one did.
    pub(super) fn save_new_picture(&mut self, img: &image::RgbaImage, taken: crate::editor::Pending) -> Result<(Item, Option<String>), tasks::Trouble> {
        let s = self.shared.settings();
        let (bytes, ext) = tasks::encode_somehow(img, &s).ok_or_else(|| tasks::Trouble { path: s.screenshots_root(), error: std::io::Error::other("no picture format can hold it") })?;
        let info = crate::naming::NameInfo { width: img.width(), height: img.height(), ..taken.info };
        let path = tasks::new_path(&s, &info, taken.window, ext);
        let (path, wrong) = tasks::keep(path, &bytes, &tasks::other_folders(), false)?;
        let says = wrong.map(|t| format!("{} {}", t.says(&s), tasks::is_in(&path)));
        let item = Item {
            id: history::new_id(),
            kind: Kind::Image,
            path: path.to_string_lossy().into_owned(),
            time: crate::naming::now().text(),
            unix: crate::naming::unix_time(),
            url: String::new(),
            uploads: Vec::new(),
            source: taken.source,
            width: img.width(),
            height: img.height(),
            bytes: bytes.len() as u64,
            window: info.window(),
            more: Default::default(),
        };
        history::append(&item);
        self.keep_window(&item);
        self.items.insert(0, item.clone());
        Ok((item, says))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Editor;

    /// The picture that was there stays when the new one can't be written, and no half file lies beside it.
    #[test]
    fn a_picture_that_cannot_be_saved_stays_as_it_was() {
        let folder = std::env::temp_dir().join(format!("sharecrab-full-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["a.png", "a.jpg", "a.webp"] {
            std::fs::write(folder.join(name), "before").unwrap();
        }
        std::fs::write(folder.join("drive is full"), "").unwrap();
        for name in ["a.png", "a.jpg", "a.webp"] {
            assert!(save_picture(&image::RgbaImage::new(9, 9), &folder.join(name), 90).is_err(), "{name}");
            assert_eq!(std::fs::read(folder.join(name)).unwrap(), b"before", "{name}");
        }
        assert!(crate::savefile::write_new(folder.join("new.png"), b"new").is_err());
        let left = std::fs::read_dir(&folder).unwrap().count();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(left, 4, "a half file is left");
    }

    /// A colour kept while drawing on the screen stays when the editor that was open before keeps something.
    #[test]
    fn an_open_editor_loses_no_kept_colour() {
        let mut s = Settings::default();
        let mut open = Editor::new(image::RgbaImage::new(1, 1), None, None);
        open.follow(&s);
        let mut other = Editor::new(image::RgbaImage::new(1, 1), None, None);
        other.set_choices(&s);
        other.favorite_colors.push(Color32::from_rgb(1, 2, 3));
        other.choices()(&mut s);
        open.follow(&s);
        open.guides = !open.guides;
        open.choices()(&mut s);
        assert_eq!(s.editor_favorite_colors, [[1, 2, 3, 255]]);
    }
}
