//! What the rest of Sharecrab tells the window.

use super::waiting::wait_behind;
use super::*;
use crate::action::Place;

impl App {
    pub(super) fn handle_events(&mut self, cx: &mut Context<Self>) {
        faults::stand_in(Code::Program);
        while let Some(e) = self.rx.next() {
            match e {
                Event::Captured(item, picture) => {
                    const SAVED: &str = "Screenshot saved";
                    let s = self.shared.settings();
                    // A picture: its toast in the corner (instead of the notification).
                    let toasted = s.toast_preview && item.kind == Kind::Image;
                    if toasted {
                        let (path, shared, tells) = (PathBuf::from(&item.path), self.shared.clone(), s.show_notification);
                        faults::spawn(Code::Background, move || {
                            if let Some(img) = picture.or_else(|| Some(crate::picturefiles::small(&path, u32::MAX).ok()?.0)) {
                                crate::toast::show(img, Box::new(move || shared.send(tasks::Event::EditFile(path.clone()))));
                            } else if tells {
                                crate::native::announce(SAVED, &path.to_string_lossy());
                            }
                        });
                    }
                    // A replay is saved in the middle of a game: nothing comes up over it.
                    let in_a_game = item.source == crate::history::REPLAY && crate::gamecap::fullscreen_foreground().is_some();
                    if s.show_notification && item.kind != Kind::File && !toasted && !in_a_game {
                        let title = match item.kind {
                            Kind::Image => SAVED,
                            Kind::Video => "Recording saved",
                            Kind::Gif => "GIF saved",
                            Kind::File => "File added",
                        };
                        crate::native::announce(title, &item.path);
                    }
                    self.added(item, cx);
                }
                Event::Added(item) => self.added(item, cx),
                Event::BrokeOff(item) => {
                    const SAVED: &str = "A recording that broke off was saved";
                    if self.shared.settings().show_notification && crate::native::running() {
                        crate::native::announce(SAVED, &item.path);
                    } else {
                        self.toast(format!("{SAVED}: {}", item.file_name()), false);
                    }
                    self.added(item, cx);
                }
                Event::Uploaded { item, url, key, copied, quiet } => {
                    // Removed from the history meanwhile: back again, as its line holds what deletes it.
                    if key.is_some() {
                        self.needed(&item, cx);
                    }
                    self.change_item(item.id, |it| it.uploaded(url.clone(), key));
                    if quiet {
                        continue;
                    }
                    let (said, error) = uploaded_text(&url, copied);
                    if error { self.fail(said) } else { self.toast(said, false) }
                }
                Event::Failed(m) => self.fail(m),
                Event::Fault(f) => self.fault(f, cx),
                Event::Move(job) => {
                    let mut held = Holding { app: self, old: Vec::new() };
                    job(&mut held);
                    for old in held.old {
                        self.thumbs.forget(&old, cx);
                    }
                }
                Event::MoveEnded(r) => self.move_ended(r, cx),
                Event::MoveOn(from, to) => {
                    if movefiles::same_place(&to, &self.shared.settings().screenshots_root()) {
                        self.start_move(from, to);
                    } else {
                        // Another folder was chosen before that one ended.
                        movefiles::forget(&settings::data_dir());
                        self.move_from.extend(from.into_iter().chain([to]));
                        self.ask_to_move(cx);
                    }
                }
                Event::Status(m) => self.toast(m, false),
                Event::Uploading(what, way) => self.toasts.push(Toast { way: Some(way), ..Toast::new(what, false) }),
                Event::PicturesRead(n, all) => {
                    self.read = (n, all);
                    self.search.stale();
                }
                Event::FileGone => {
                    self.search.let_go();
                    self.look_for_files(cx);
                    self.tidy_thumbs(cx);
                }
                Event::Recording(r) => {
                    // (One that's saved now doesn't end the next one.)
                    self.recording = r || crate::native::recording();
                    if r {
                        self.toast("Recording… press the same hotkey again (or Stop) to finish.", false);
                    }
                }
                // The helper has shown it; it's drawn again after this.
                Event::ShowWindow => {}
                Event::AskUpdate => {
                    if self.offered().is_some() && self.page != Page::About && !self.update_downloading && !crate::updates::started() {
                        self.show_update_window(cx);
                    }
                }
                Event::CaptureOver => {
                    self.tell_failure();
                    self.show_waiting(cx);
                    self.come_up_now(cx);
                    self.show_fault(cx);
                }
                Event::NotSaved(n) => self.not_saved(*n, cx),
                Event::Exit { ask: true } => self.leave_all(Leave::Quit, cx),
                #[cfg(windows)]
                Event::LookAgain => {
                    let asks = |l: &Option<Leave>| matches!(l, Some(Leave::Quit));
                    let on = self.quitting || self.opening > 0 || asks(&self.leaving) || self.waiting.as_ref().is_some_and(|w| asks(&w.then)) || crate::working::working();
                    crate::native::ON_THE_WAY_OUT.store(on, std::sync::atomic::Ordering::SeqCst);
                    let waits = self.holds() || self.import.as_ref().is_some_and(|i| i.running);
                    crate::native::SOMETHING_WAITS.store(waits, std::sync::atomic::Ordering::SeqCst);
                }
                // (A picture that's still being opened counts too.)
                Event::Exit { ask: false } if self.opening > 0 => {
                    let shared = self.shared.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(100));
                        shared.send(Event::Exit { ask: false });
                    });
                }
                // (Linux' setup asks again and again until this copy is gone: the question stays as it is.)
                Event::Exit { ask: false } if self.quitting && self.holds() && self.waiting.as_ref().is_some_and(|w| w.open) && !crate::native::signing_out() => {}
                Event::Exit { ask: false } => {
                    // (On the way out already, and it waits for an answer.)
                    let asks = self.quitting && self.waiting.is_some();
                    // (Only the end of the session leaves no time for an answer. A setup and an uninstaller wait for it.)
                    self.forced = crate::native::signing_out();
                    self.save_all(cx);
                    self.quit(cx);
                    if asks {
                        hide(self.hwnd);
                        self.end(cx);
                    }
                }
                Event::Analysis(r, by_itself) => match r {
                    Ok(text) => self.show_text("What the picture shows", text, false, by_itself, cx),
                    Err(e) => faults::report(Code::Analyse, e),
                },
                Event::OcrText(r, by_itself) => {
                    match r {
                        Ok((text, _)) if text.trim().is_empty() => self.fail("No text was found in that area.".into()),
                        Ok((text, copied)) => {
                            let copied = copied || self.in_a_game() && tasks::copy_text(&text);
                            self.show_text("Text from your screenshot", text, copied, by_itself, cx);
                        }
                        Err(e) => faults::report(Code::ReadText, e),
                    }
                }
                Event::ShareXImported(out) => {
                    let mut out = *out;
                    let before = self.shared.settings().screenshots_root();
                    out.keep(&self.shared.settings, &self.items);
                    self.themed(&out.settings, cx);
                    *self.items = out.items;
                    crate::native::reload_hotkeys();
                    self.import = None;
                    self.report = Some(dialogs::Report { title: "Your ShareX setup is here", done: out.done, left_out: "Not brought over:", skipped: out.skipped });
                    self.folder_changed(before, cx);
                }
                // No window comes any more: the capture is saved as it is.
                Event::EditCapture(b) | Event::AfterCaptureWindow(b) if self.quitting => {
                    let (img, pending) = *b;
                    self.save_at_exit(img, pending, cx);
                }
                Event::EditCapture(b) => {
                    let (img, pending) = crate::rescue::hold(b.0, b.1);
                    self.open_editor(crate::editor::Editor::new(img, None, Some(pending)), cx);
                }
                Event::Edited(e) => self.edit_saved(*e, cx),
                Event::Pin(img) => self.add_pin(*img, cx),
                Event::ShowQr(text, by_itself) => {
                    if self.qr.is_some() {
                        wait_behind(&mut self.qr_next, false, (text, by_itself), |next| next.1);
                    } else {
                        self.show_qr(QrView::new(text, false), cx);
                    }
                    self.come_up(cx);
                }
                Event::QrFound(codes, by_itself) => {
                    if codes.is_empty() {
                        self.fail("No QR code was found in that area.".into());
                    } else {
                        let text = codes.join("\n");
                        let copied = tasks::copy_text(&text);
                        self.show_text("QR code", text, copied, by_itself, cx);
                    }
                }
                Event::ColorPicked(hex, copied) => {
                    self.toast(if copied { format!("Colour {hex} copied") } else { format!("Colour {hex}: couldn't copy it to the clipboard.") }, !copied);
                    crate::native::message(if copied { "Colour copied" } else { "Colour picked" }, &hex);
                }
                Event::ClosePins => self.close_pins(cx),
                Event::AfterCaptureWindow(b) => {
                    let (img, pending) = crate::rescue::hold(b.0, b.1);
                    if self.shot.is_none() {
                        self.reviews.push((img.clone(), pending.clone()));
                        let shared = self.shared.clone();
                        let dark = shared.settings().dark_theme;
                        std::thread::spawn(move || {
                            let steps = pending.steps.clone().unwrap_or_default();
                            let choice = capture_review::ask(&img, &steps, dark);
                            shared.send(Event::CaptureReviewed(Box::new((img, pending, choice))));
                        });
                        continue;
                    }
                    self.after_view.push_back(AfterView { img, pending });
                    self.bring_to_front(cx);
                }
                // (Saved already when Sharecrab was told to end.)
                Event::CaptureReviewed(_) if self.quitting => {}
                Event::CaptureReviewed(b) => {
                    let (img, mut pending, choice) = *b;
                    self.reviews.retain(|(r, _)| !Arc::ptr_eq(r, &img));
                    match choice {
                        Ok(Some(steps)) => {
                            pending.steps = Some(steps);
                            self.apply_capture(AfterView { img, pending }, cx);
                        }
                        Ok(None) => self.toast("Capture dropped.", false),
                        Err(e) => {
                            self.toast(format!("Could not open GPUI preview. {e}"), true);
                            self.after_view.push_back(AfterView { img, pending });
                            self.bring_to_front(cx);
                        }
                    }
                }
                Event::UpdateReady(r) => {
                    self.update_checking = false;
                    let v = r.version.clone();
                    // (Already asked while it was still downloading.)
                    let told = self.update.as_ref().is_some_and(|u| u.version == v);
                    // Its notes, for the update question.
                    self.update = Some(*r);
                    let new = !told && self.update_ready.as_deref() != Some(v.as_str());
                    // Updating by itself: no window or notice; it installs quietly (see silent_update).
                    if self.updates_itself() {
                        self.update_ready = Some(v);
                        continue;
                    }
                    if new {
                        crate::native::update_notice(&v, true, self.shared.settings().notify_update);
                    }
                    self.update_ready = Some(v);
                    if new && self.page != Page::About {
                        self.show_update_window(cx);
                    }
                }
                Event::EditFile(p) => self.open_editor_file(&p, cx),
                Event::View(p) => {
                    self.opening += 1;
                    let this = cx.weak_entity();
                    cx.defer(move |cx| {
                        let title = crate::viewer::title(&p);
                        own_window(cx, &title, crate::viewer::SIZE, Some(crate::viewer::LEAST), Comes::InFront, move |window, cx| cx.new(|cx| crate::viewer::Viewer::new(p, true, window, cx)));
                        let _ = this.update(cx, |app, _| app.opening -= 1);
                    });
                }
                Event::OpenAbout => {
                    // The About page's update card says the rest (no extra window on top).
                    self.update_hidden = true;
                    self.go(Page::About);
                    self.bring_to_front(cx);
                }
                Event::UpdateStatus(note) => {
                    self.update_checking = false;
                    self.update_note = Some(note);
                }
                Event::NoUpdate(note) => {
                    self.update_checking = false;
                    (self.update_ready, self.update) = (None, None);
                    crate::native::no_update_notice();
                    if self.update_downloading {
                        self.toast(note.clone(), true);
                    }
                    self.update_note = Some(note);
                    self.update_ended(cx);
                }
                Event::UpdateAvailable(r) => {
                    // The hourly check finding the version already told about: nothing new to say
                    // (asked by hand, it's said again).
                    let asked = std::mem::replace(&mut self.update_checking, false);
                    let known = self.update.as_ref().is_some_and(|u| u.version == r.version);
                    self.update_note = Some(format!("Version {} is available.", r.version));
                    if known && !asked {
                        self.update = Some(*r);
                        continue;
                    }
                    // The downloaded version is an older one: not that one any more.
                    if r.setup.is_some() && self.update_ready.as_deref().is_some_and(|v| v != r.version) {
                        self.update_ready = None;
                    }
                    // (Updating by itself, the question in the open window is enough.)
                    if self.page != Page::About && !(self.updates_itself() && visible(self.hwnd)) {
                        crate::native::update_notice(&r.version, false, self.shared.settings().notify_update && !self.updates_itself());
                    }
                    self.update = Some(*r);
                    // Asked from the About page, its button says "Download and install"; otherwise a window tells.
                    if self.page == Page::About {
                        self.update_hidden = true;
                    } else {
                        self.show_update_window(cx);
                    }
                }
                Event::AfterUpload(b, by_itself) => {
                    let (item, url) = *b;
                    wait_behind(&mut self.after_upload, true, AfterUploadView { item, url, by_itself }, |v| v.by_itself);
                    self.come_up(cx);
                }
                Event::BeforeUpload(b) => {
                    let (item, delete) = *b;
                    let by_itself = item.source == tasks::AUTO;
                    // (The open question stays as it is: somebody can be about to answer it.)
                    match self.before_view.iter_mut().skip(1).find(|v| by_itself && v.by_itself && v.delete == delete) {
                        Some(waits) => waits.items.push(item),
                        None => self.before_view.push_back(BeforeView { items: vec![item], delete, by_itself }),
                    }
                    self.come_up(cx);
                }
                Event::ClipboardPreview(show, content) => match content {
                    Some(c) => {
                        self.clip = Some(ClipView::new(c));
                        if show {
                            self.bring_to_front(cx);
                        }
                    }
                    None => self.toast("The clipboard has no picture, file or text to upload.", true),
                },
                Event::OpenPage(place) => match place {
                    Place::History => self.go(Page::History),
                    Place::Gallery => self.go(Page::Home),
                    Place::Editor if self.editor.is_some() => self.show_editor(cx),
                    Place::Editor => home::pick_picture(cx, App::open_editor_file),
                    Place::VideoConverter => self.open_tool(crate::toolpage::Tool::VideoConvert),
                    Place::Borderless => self.open_tool(crate::toolpage::Tool::Borderless),
                    Place::Tools => self.go(Page::Tools),
                },
                Event::Shrunk { id, bytes, was } => {
                    // (Not when it was edited since.)
                    let is = |i: &&Item| i.id == id && std::fs::metadata(&i.path).is_ok_and(|m| m.len() == bytes);
                    let removed = self.undo.iter_mut().flat_map(|u| u.items()).map(|i| &*i);
                    if self.items.iter().chain(removed).find(|i| i.id == id).filter(is).is_none() {
                        self.tidy_thumbs(cx);
                    } else if let Some(it) = self.change_item(id, |it| it.bytes = bytes) {
                        let path = it.path.clone();
                        self.thumbs.shrunk(&path, was, bytes);
                        self.forget_small(vec![(path, Some(was))], cx);
                    }
                }
                Event::AutoCapture(on) => {
                    self.auto_capture = on;
                    let secs = self.shared.settings().auto_capture_secs;
                    self.toast(if on { format!("Auto capture on: every {secs} s. Same hotkey or menu to stop.") } else { "Auto capture off.".to_string() }, false);
                }
                // (The first thing to be seen behind the shutter is Sharecrab itself: it asks afterwards.)
                Event::HotkeyProblems(p) if crate::sys::under::behind() => {
                    self.hotkey_problems = p;
                    cx.spawn(async move |this, cx| {
                        while crate::sys::under::behind() {
                            cx.background_executor().timer(Duration::from_millis(50)).await;
                        }
                        // (The newest ones by then, and once. One that still waits as an event comes after these.)
                        this.update(cx, |app, cx| {
                            if app.takeover.is_none() {
                                app.hotkeys_answered(app.hotkey_problems.clone());
                                cx.notify();
                            }
                        })
                    })
                    .detach();
                }
                Event::HotkeyProblems(p) => self.hotkeys_answered(p),
            }
        }
    }

    /// A file that comes into the history.
    pub(super) fn added(&mut self, item: Item, cx: &mut Context<Self>) {
        // The folder has room again.
        if self.full_told.as_ref().is_some_and(|f| Path::new(&item.path).starts_with(f)) {
            self.full_told = None;
        }
        history::append(&item);
        self.keep_window(&item);
        // Saved over one that was there.
        let same: Vec<String> = self.items.iter().filter(|i| i.path.eq_ignore_ascii_case(&item.path)).map(|i| i.path.clone()).collect();
        if !same.is_empty() {
            same.iter().for_each(|p| self.thumbs.forget(p, cx));
            self.search.let_go();
            self.tidy_thumbs(cx);
            self.looked.again();
        }
        self.items.insert(0, item);
    }

    /// These hotkeys are other programs': ask about them. None: all are Sharecrab's.
    fn hotkeys_answered(&mut self, p: Vec<String>) {
        if p.is_empty() {
            if self.takeover.is_some() {
                self.toast("All hotkeys are Sharecrab's now.", false);
            }
            self.takeover = None;
        } else {
            // Ask (in a centered window) whether to take the keys back.
            let tried = self.takeover.as_ref().is_some_and(|t| t.tried || t.asked);
            self.takeover = Some(Takeover::detect(&p, tried));
            if self.hwnd != 0 {
                crate::native::message(
                    "Some hotkeys are taken",
                    if CAN_TAKE { "Open Sharecrab to take them over or pick other keys." } else { "Open Sharecrab to pick other keys." },
                );
            }
        }
        self.hotkey_problems = p;
    }

    /// Upload these together: files, and each folder as one packed file.
    pub(super) fn upload_paths(&mut self, all: &[PathBuf]) {
        let (folders, files): (Vec<PathBuf>, Vec<_>) = all.iter().cloned().partition(|p| p.is_dir());
        let (files, gone): (Vec<_>, Vec<_>) = files.into_iter().partition(|p| p.is_file());
        if let Some(says) = gone.first().map(|first| tasks::gone(first, gone.len())) {
            self.fail(says);
        }
        let items = files.iter().map(|p| self.outside_file(p)).collect();
        if folders.is_empty() {
            tasks::start_uploads(self.shared.clone(), items);
        } else {
            self.upload_folders(folders, items);
        }
    }

    /// A file from outside, now in the history.
    pub(super) fn outside_file(&mut self, p: &Path) -> Item {
        let item = Item {
            id: history::new_id(),
            kind: Kind::of(p),
            path: p.to_string_lossy().into_owned(),
            time: crate::naming::now().text(),
            unix: crate::naming::unix_time(),
            url: String::new(),
            uploads: Vec::new(),
            source: "Upload".into(),
            width: 0,
            height: 0,
            bytes: std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
            window: String::new(),
            more: Default::default(),
        };
        history::append(&item);
        self.items.insert(0, item.clone());
        item
    }

    // ------------------------------------------------------------- right side

    /// The tools page with this tool chosen.
    pub(super) fn open_tool(&mut self, tool: crate::toolpage::Tool) {
        self.tool_page.set_tool(tool);
        self.go(Page::Tools);
    }

    /// The tools page with this video chosen for the converter.
    pub(super) fn convert_video(&mut self, video: PathBuf) {
        self.tool_page.set_tool(crate::toolpage::Tool::VideoConvert);
        self.tool_page.set_files(vec![video]);
        self.go(Page::Tools);
    }
}
