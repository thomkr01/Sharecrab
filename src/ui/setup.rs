//! The window as it starts, and what it reads in the background.

use super::*;

/// Is now a good moment to read this picture? Not during a game or a recording, and what isn't new
/// waits until the PC has mains power.
fn good_moment(item: &Item) -> bool {
    let new = crate::naming::unix_time().saturating_sub(item.unix) < 600;
    // (The desktop is asked last: on battery this is asked again and again.)
    (new || !crate::os::pc::on_battery()) && !crate::native::recording() && crate::gamecap::fullscreen_foreground().is_none()
}

/// The window is on the screen (or is to stay hidden), and its loop has run for a second then: the setup of an update may delete the version from before.
#[cfg(windows)]
fn answers(cx: &Cx) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(LOOP_PROVEN).await;
        crate::updates::only_setup(crate::updates::ANSWERS);
    })
    .detach();
}

impl App {
    /// The main window is made: put it in its place and start.
    #[cfg(windows)]
    pub(super) fn placed(&mut self, (w, h): (f32, f32), aside: bool, opens: Opens, window: &mut Window, cx: &mut Context<App>) {
        let hwnd = self.hwnd;
        // (Its icon in the tray comes up before it, and can have been clicked by now.)
        let opens = if matches!(opens, Opens::Hidden) && crate::native::show_once_made() { Opens::Centered } else { opens };
        if matches!(opens, Opens::Hidden) {
            crate::native::center_next_show();
            // (What it shows is drawn once it's opened.)
            cx.notify();
        }
        if let Opens::At(_, Some(page)) | Opens::Under(_, Some(page)) = &opens {
            self.open_named(page);
        }
        let shutter = if let Opens::Under(shutter, _) = &opens { Some(*shutter) } else { None };
        outside(cx, move || {
            window::center_sized(hwnd, (w, h));
            match opens {
                Opens::Hidden => {}
                _ if aside => show_aside(hwnd),
                Opens::Centered => raise_window(hwnd),
                Opens::Under(..) => {}
                Opens::At(p, _) => {
                    crate::native::put_back(hwnd, &p);
                    raise_window(hwnd);
                }
            }
            // The setup of an update waits for this.
            if std::env::args_os().any(|a| a == "--after-update") {
                crate::updates::only_setup(crate::updates::UP);
            }
        });
        if let Some(shutter) = shutter {
            cx.spawn_in(window, async move |_, cx| {
                let since = std::time::Instant::now();
                while !shutter.may_show(since) {
                    cx.background_executor().timer(Duration::from_millis(5)).await;
                }
                shutter.show(hwnd);
                // The second call comes only when its first picture is drawn.
                cx.on_next_frame(move |window, _| window.on_next_frame(move |_, _| shutter.drawn(hwnd)));
                let _ = cx.update(|_, cx| answers(cx));
            })
            .detach();
        } else {
            answers(cx);
        }
        self.begin(false, cx);
        if self.shot.is_some() {
            self.take_picture(window, cx);
        }
    }

    /// What the app does about its window, set when the window is made.
    pub(super) fn hook(&mut self, window: &mut Window, cx: &mut Context<App>) {
        // (A new window knows nothing of the glass yet.)
        (self.on_glass, self.own_bar) = (false, false);
        style_title_bar(hwnd_of(window), self.window_dark());
        let this = cx.weak_entity();
        window::on_closing(window, cx, move |_, cx| this.update(cx, |app, cx| app.closing(cx)).unwrap_or(true));
        window.focus(&self.focus, cx);
        // (On Linux it's made when it comes up, and is active already.)
        self.fault_into_page(cx);
        // What had the keyboard is gone: the window has it, so its keys keep working.
        cx.on_focus_lost(window, |_, window, cx| {
            cx.defer_in(window, |app, window, cx| {
                window.focus(&app.focus, cx);
                cx.notify();
            });
        })
        .detach();
        // Windows went dark or light, and GPUI with it: the glass keeps the theme's own look.
        cx.observe_window_appearance(window, |app, window, _| style_title_bar(hwnd_of(window), app.window_dark())).detach();
        // Back from another program, which may have moved or deleted files.
        cx.observe_window_activation(window, |app, window, cx| {
            if window.is_window_active() {
                crate::sys::follow_motion(cx);
                app.fault_into_page(cx);
                app.look_for_files(cx);
                app.tool_page.look_again();
                app.tidy_thumbs(cx);
                app.thumbs.try_photos_again();
            }
        })
        .detach();
    }

    /// ShareX's earlier captures go into the history, beside what was captured since the start.
    fn add_previous(&mut self, found: Vec<Item>) {
        let added = history::add_to_list(&mut self.items, found.clone());
        if added == 0 {
            return;
        }
        if self.shot.is_none() {
            history::change(move |all| _ = history::add_missing(all, found.clone()));
            self.toast(format!("Added {added} earlier capture{} to your history (files stay where they are).", s_of(added)), false);
        }
    }

    pub(super) fn new(hwnd: isize, cx: &mut Context<App>, shared: Arc<Shared>, rx: Receiver<Event>, shot: Option<PathBuf>) -> App {
        let s = shared.settings();
        if shot.is_none() {
            // The tray helper is already running (started before the window).
            crate::native::set_main_window(hwnd);
            // Hotkeys in games: listen for key presses now that the window system is running.
            crate::native::listen_keys();
        }
        history::take_left();
        let mut items = history::load();
        crate::trace("history loaded");
        // (Begun once, it goes on at the next start until it's done.)
        let previous = s.sharex_files_missing || (items.is_empty() && !history::path().exists());
        history::newest_first(&mut items);
        let mut move_says = None;
        if shot.is_none() && movefiles::unfinished(&settings::data_dir()) {
            move_says = match crate::native::alone() {
                Err(other) => Some(format!("Your pictures aren't all moved. Close {other} and start Sharecrab again.")),
                Ok(_alone) => match movefiles::repair(&mut items, &settings::data_dir(), &s.screenshots_root()) {
                    Repaired::Nothing => None,
                    Repaired::Waits(why) => (!movefiles::was_told(&settings::data_dir())).then_some(why),
                    Repaired::Ready { from, to, says } => {
                        shared.send(Event::MoveOn(from, to));
                        says
                    }
                },
            };
        }
        let focus = cx.focus_handle();
        let mut app = App {
            gone: Default::default(),
            binned: Vec::new(),
            looked: Default::default(),
            watches_shown: false,
            thumbs: Thumbs::new(shared.wake.clone()),
            saved_regions: (s.last_region, s.custom_region),
            unwritten: None,
            shared,
            rx: tasks::Events::new(rx),
            items: Items::new(items),
            index: Index::new(),
            search: Search::default(),
            reader: None,
            read: (0, 0),
            focus,
            page: Page::Home,
            nav: Default::default(),
            toasts: Vec::new(),
            failure: Vec::new(),
            failure_covered: false,
            front_later: false,
            update_later: false,
            back_later: false,
            failure_told: None,
            ticking: false,
            unseen: false,
            glass: None,
            on_glass: false,
            own_bar: false,
            no_glass: crate::glass::missing(),
            here: Default::default(),
            watching: false,
            glass_samples: Default::default(),
            recording: false,
            hotkey_problems: Vec::new(),
            takeover: None,
            ocr: Default::default(),
            clip: None,
            after_view: Default::default(),
            reviews: Vec::new(),
            after_upload: Default::default(),
            update: None,
            viewer_checked: false,
            viewer_restore: None,
            update_hidden: false,
            update_note: None,
            update_ready: crate::updates::pending(),
            install_waits: false,
            waits_for_viewer: false,
            viewer_looked: None,
            closing_videos: false,
            move_asked: None,
            move_from: Vec::new(),
            moving: None,
            update_checking: false,
            update_downloading: false,
            update_asked: false,
            about_spin: None,
            update_window: None,
            leaving: None,
            next_editors: Default::default(),
            installed_note: None,
            quitting: false,
            ended: false,
            forced: false,
            faults: Default::default(),
            waiting: None,
            looking_for_room: false,
            full_told: None,
            settings_part: 0,
            theme_draft: pages::ThemeDraft::of_settings(&s),
            settings_search: String::new(),
            settings_found: Vec::new(),
            before_view: Default::default(),
            deleting: None,
            undo: None,
            text_changes: None,
            deleting_online: Vec::new(),
            editor: None,
            editor_window: None,
            saving_edits: Vec::new(),
            more_to_do: false,
            opening: 0,
            pins: Vec::new(),
            qr: None,
            qr_next: Default::default(),
            text_upload: None,
            link_upload: None,
            auto_capture: false,
            import: None,
            report: None,
            picks: Default::default(),
            seen: Default::default(),
            filter: String::new(),
            shot,
            hwnd,
            upload_test: None,
            #[cfg(windows)]
            compare: None,
            #[cfg(windows)]
            compare_start_sharex: false,
            #[cfg(windows)]
            compare_on_screen: false,
            stats_page: Default::default(),
            tool_page: Default::default(),
        };
        if let Some(says) = move_says {
            app.fail(says);
        }
        // First start next to ShareX: offer to bring its setup over.
        let preview_import = std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() == Ok("import");
        let offer = (app.shot.is_none() && !app.shared.settings().sharex_import_asked) || preview_import;
        if previous {
            app.edit(cx, |s| s.sharex_files_missing = true);
        }
        if previous || offer {
            // (Later only what wasn't there: the others can have been removed from the history.)
            let (again, away) = (app.shared.settings().sharex_drive_missing, app.shared.settings().sharex_folders_away);
            let read = move || {
                let files = previous.then(|| history::import_previous(again, &away));
                (files, offer.then(crate::sharex_import::find_local).flatten().map(|dir| crate::sharex_import::read_folder(&dir)))
            };
            in_background_as(cx, Code::Import, read, move |app, read, cx| {
                let Some((files, found)) = read else { return };
                if let Some(files) = files {
                    app.add_previous(files.items);
                    if !files.shut.is_empty() {
                        app.fail(format!("Captures of ShareX are missing: {} couldn't be opened.", crate::sharex_import::such_as("folder", &files.shut)));
                    }
                    let away = !files.away.is_empty();
                    app.edit(cx, |s| (s.sharex_files_missing, s.sharex_drive_missing, s.sharex_folders_away) = (away, away, files.away));
                }
                // (A backup can have answered it meanwhile.)
                if let Some(found) = found.filter(|_| preview_import || !app.shared.settings().sharex_import_asked) {
                    app.offer_import(found, true);
                }
            });
        }
        // Preview of a settings window, for checking how it looks.
        match std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() {
            Ok("history") => app.page = Page::History,
            Ok("settings") => app.page = Page::AppSettings,
            Ok("tasks") => app.page = Page::TaskSettings,
            Ok("recording") => {
                app.page = Page::AppSettings;
                app.settings_part = SETTINGS.iter().position(|c| c.show == Part::Task(6)).unwrap_or(0);
            }
            // The Look page, dark or light and with the gradients on or off ("light-flat"), and with a new
            // custom theme being made ("dark-draft"), or one in use that has only a light look
            // ("dark-one"); not saved.
            Ok("look") => {
                app.page = Page::AppSettings;
                app.settings_part = SETTINGS.iter().position(|c| c.show == Part::General(1)).unwrap_or(0);
                let look = std::env::var("SHARECRAB_PREVIEW_LOOK").unwrap_or_default();
                app.edit(cx, |s| {
                    s.dark_theme = !look.starts_with("light");
                    s.gradients = !look.ends_with("flat");
                });
                if look.ends_with("draft") {
                    app.theme_draft = pages::ThemeDraft::new(with_theme(find_theme("neon"), |t| t.to_file("My theme")));
                }
                if look.ends_with("one") {
                    let mut file = with_theme(find_theme("coral"), |t| t.to_file("Beach"));
                    file["only"] = "light".into();
                    app.theme_draft = pages::ThemeDraft::new(file.clone());
                    app.edit(cx, |s| (s.colour_theme, s.custom_theme) = (CUSTOM.into(), Theme::as_saved(&file).to_string()));
                }
            }
            Ok("hotkeys") => app.page = Page::Hotkeys,
            Ok("stats") | Ok("stats-menus") => app.page = Page::Stats,
            // With two filters in use, to check how that looks.
            Ok("stats-filtered") | Ok("stats-back") | Ok("stats-back2") => {
                app.go(Page::Stats);
                let before = app.place();
                app.nav.leave(before);
                app.stats_page.filter.pick(crate::stats_filter::Pick::Program("firefox".into()));
                app.stats_page.filter.pick(crate::stats_filter::Pick::Days(crate::dates::days(2026, 11, 12), crate::dates::days(2026, 11, 24)));
            }
            #[cfg(windows)]
            Ok("compare") => app.page = Page::Compare,
            Ok("about") => app.page = Page::About,
            Ok("update-installed") => app.installed_note = Some(crate::updates::shown_version()),
            Ok("update-popup") => {
                app.update = Some(sample_update());
                app.update_hidden = false;
            }
            Ok("update-alone") => {
                app.update = Some(sample_update());
                // The tray check shows it once the window is hidden.
                app.update_hidden = true;
            }
            Ok("update-downloading") => {
                app.update = Some(sample_update());
                app.update_downloading = true;
                crate::updates::preview_progress(0.42);
                app.open_update_window(cx);
            }
            Ok("about-downloading") => {
                app.page = Page::About;
                crate::updates::preview_progress(0.7);
            }
            Ok("after-upload") => {
                let it = app.items.iter().find(|i| i.kind == Kind::Image && i.exists()).cloned();
                if let Some(item) = it {
                    app.after_upload.push_back(AfterUploadView { item, url: "https://files.catbox.moe/example.png".into(), by_itself: false });
                }
            }
            Ok("after-capture") => app.after_view.push_back(AfterView { img: crate::testimage::make().into(), pending: crate::editor::Pending { info: Default::default(), window: false, source: "Region".into(), steps: Some(tasks::Steps::from(&settings::Settings::default())), held: None } }),
            Ok("not-saved") => {
                let folder = PathBuf::from(r"D:\Screenshots");
                let img = crate::testimage::make();
                app.waiting = Some(Waiting { full: true, says: crate::savefile::is_full(&folder), folder, captures: vec![(img.clone().into(), as_it_is("Region")), (img.into(), as_it_is("Region"))], size: 0, files: Vec::new(), open: true, shown: true, then: None });
            }
            Ok("clip-preview") => app.clip = Some(ClipView::new((tasks::ClipContent::Picture(crate::testimage::make()), Vec::new()))),
            Ok("clip-text") => app.clip = Some(ClipView::new((tasks::ClipContent::Text("Hello from the clipboard.\nA second line, uploaded as a text file.".into()), Vec::new()))),
            Ok("tools") => app.page = Page::Tools,
            Ok(p) if p.starts_with("tools-") => {
                app.page = Page::Tools;
                if let Some(t) = p[6..].parse::<usize>().ok().and_then(|i| crate::toolpage::Tool::ALL.get(i)) {
                    app.tool_page.tool = *t;
                }
                // With files chosen ("a;b"), the gallery up to pick from, or the button pressed.
                if let Ok(f) = std::env::var("SHARECRAB_PREVIEW_FILES") {
                    app.tool_page.set_files(f.split(';').map(PathBuf::from).collect());
                }
                match std::env::var("SHARECRAB_PREVIEW_LOOK").as_deref() {
                    Ok("pick") => app.tool_page.pick(),
                    Ok("run") => app.tool_page.run(app.shared.wake.clone()),
                    _ => {}
                }
            }
            Ok("destinations") => app.page = Page::Destinations,
            Ok("uploader") => app.page = Page::CustomUploader,
            Ok("general") => app.page = Page::AppSettings,
            Ok("dest-cloud") => {
                app.page = Page::Destinations;
                if let Ok(mut s) = app.shared.settings.lock() {
                    s.service = settings::Service::GoogleDrive;
                }
            }
            #[cfg(windows)]
            Ok("compare-sample") => {
                // How the results look, with numbers from an earlier run on this PC.
                app.page = Page::Compare;
                app.compare = Some(Arc::new(crate::locks::Mutex::new(CompareRun { running: false, progress: String::new(), report: Some(crate::compare::Report::sample()) })));
            }
            Ok("editor") => {
                if let Some(p) = app.items.iter().find(|i| i.kind == Kind::Image && i.exists()).map(|i| PathBuf::from(&i.path)) {
                    app.open_editor_file(&p, cx);
                }
            }
            // The editor with turned, selected drawings (and the colour panel open: "editor-colors").
            Ok(w @ ("editor-select" | "editor-colors")) => {
                if let Some(p) = app.items.iter().find(|i| i.kind == Kind::Image && i.exists()).map(|i| PathBuf::from(&i.path)) {
                    app.open_editor_file(&p, cx);
                    if let Some(ed) = &app.editor {
                        ed.update(cx, |ed, _| ed.preview_drawing());
                        // (Its colours too, as the editor takes them from there.)
                        if let Ok(mut s) = app.shared.settings.lock() {
                            ed.read(cx).choices()(&mut s);
                        }
                    }
                    if w == "editor-colors" {
                        crate::colorpick::PREVIEW_OPEN.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
            // Leaving the editor with edits not saved: the question.
            Ok("editor-leave") => {
                if let Some(p) = app.items.iter().find(|i| i.kind == Kind::Image && i.exists()).map(|i| PathBuf::from(&i.path)) {
                    app.open_editor_file(&p, cx);
                    if let Some(ed) = &app.editor {
                        ed.update(cx, |ed, _| ed.draw_something());
                    }
                    app.ask_leave(Leave::Close);
                }
            }
            _ => {}
        }
        // Preview of the hotkey prompt, for checking how it looks.
        if std::env::var_os("SHARECRAB_PREVIEW_HOTKEY_PROMPT").is_some() {
            app.hotkey_problems = vec!["Print Screen (Capture entire screen)".into(), "Ctrl + Print Screen (Capture region)".into()];
            // "tried" shows the prompt as it looks after a take-over that didn't free every key.
            let tried = std::env::var("SHARECRAB_PREVIEW_HOTKEY_PROMPT").is_ok_and(|v| v == "tried");
            app.takeover = Some(Takeover { snipping: true, sharex: true, tried, asked: false });
        }
        if app.shot.is_none() {
            app.read_pictures();
        }
        crate::trace("app ready");
        app
    }

    /// Start reading the text in pictures, on a thread of its own for as long as Sharecrab runs.
    pub(super) fn read_pictures(&mut self) {
        let (wake, woken) = std::sync::mpsc::channel();
        let (index, shared) = (self.index.clone(), self.shared.clone());
        let work = move || {
            // Another copy of Sharecrab that was open wrote its own settings over the no.
            if index.was_switched_off() {
                if let Ok(mut s) = shared.settings.lock() {
                    s.search_pictures = false;
                }
            }
            loop {
                let on = shared.settings().search_pictures;
                if let Err(e) = index.switch(on) {
                    shared.send(Event::Failed(text_trouble(on, &e)));
                }
                // (Unless the switch was used meanwhile.)
                if shared.settings().search_pictures == on {
                    break;
                }
            }
            let _ = index.check();
            let last = std::cell::Cell::new((0, 0));
            crate::textread::work(&index, &woken, good_moment, |n, all| {
                if last.replace((n, all)) != (n, all) {
                    shared.send(Event::PicturesRead(n, all));
                }
            });
        };
        self.reader = std::thread::Builder::new().name("text search".into()).spawn(work).ok().map(|_| wake);
    }

    /// There may be a picture to read.
    pub(super) fn wake_reader(&self) {
        if let Some(r) = &self.reader {
            let _ = r.send(());
        }
    }

    /// A new capture's window, for the search.
    pub(super) fn keep_window(&mut self, item: &Item) {
        if !item.window.is_empty() {
            // (Without it, it's found by its name and its text.)
            let _ = self.index.window(item);
            self.search.stale();
        }
    }

    /// Do something that changes a picture: its text goes first.
    pub(super) fn change_picture<T>(&mut self, path: &Path, what: impl FnOnce() -> T) -> T {
        let name = crate::os::files::one_name(path);
        let ids: Vec<u64> = self.items.iter().filter(|i| crate::os::files::one_name(Path::new(&i.path)) == name).map(|i| i.id).collect();
        self.search.forget(&ids);
        self.index.change(&[path], what)
    }

    /// Once the window is there: events come in as they're sent, and what waited from the start.
    /// `opening`: the window comes after this, and has the question about an update in it.
    pub(super) fn begin(&mut self, opening: bool, cx: &mut Context<Self>) {
        cx.on_app_quit(|app, cx| {
            app.cut_off(cx);
            async {}
        })
        .detach();
        let wake = self.shared.wake.clone();
        cx.spawn(async move |this, cx| loop {
            wake.wait().await;
            if this.update(cx, |app, cx| app.woken(cx)).is_err() {
                break;
            }
        })
        .detach();
        // A silent update waits for a quiet moment: looked at again every minute.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(60)).await;
            let looked = this.update(cx, |app, cx| {
                app.keep_toolbar_place(cx);
                app.tell_failure();
                app.show_waiting(cx);
                app.come_up_now(cx);
                app.silent_update(cx);
            });
            if looked.is_err() {
                break;
            }
        })
        .detach();
        // A fresh start with a downloaded update waiting: the update window says so.
        if self.update_ready.is_some() && !self.updates_itself() && !opening {
            self.show_update_window(cx);
        }
        self.shared.wake.wake();
    }

    /// The toolbar tells nobody that it was moved, and Sharecrab doesn't always end by itself.
    fn keep_toolbar_place(&mut self, cx: &mut Context<Self>) {
        let place = crate::native::toolbar_place();
        if self.shot.is_none() && place.is_some() && place != self.shared.settings().toolbar_place {
            self.edit(cx, |s| s.toolbar_place = place);
        }
    }

    pub(super) fn woken(&mut self, cx: &mut Context<Self>) {
        self.no_glass = crate::glass::missing();
        if self.on_glass != self.glass.as_ref().is_some_and(|g| g.state() == crate::glass::State::Shown) {
            cx.notify();
        }
        let shown = self.shot.is_some() || visible(self.hwnd);
        if !shown {
            self.glass_samples.tidy(false, cx);
        }
        self.thumbs.poll(shown, cx);
        self.handle_events(cx);
        match self.looked.new(&self.items) {
            Some(0) => {}
            Some(new) => self.look_for_new(new, cx),
            None => self.look_for_files(cx),
        }
        self.silent_update(cx);
        // The helper thread can change the last and the fixed region; kept lazily.
        let s = self.shared.settings();
        if self.shot.is_none() && (s.last_region, s.custom_region) != self.saved_regions {
            self.saved_regions = (s.last_region, s.custom_region);
            self.write_settings(cx);
        }
        cx.notify();
    }

    /// Small pictures on the disk go when their picture is changed or gone, or no longer in the history.
    pub(super) fn tidy_thumbs(&self, cx: &mut Context<Self>) {
        if self.shot.is_none() {
            let paths: Vec<String> = self.items.iter().map(|i| i.path.clone()).collect();
            faults::background(cx.background_executor(), Code::Background, move || crate::thumbs::keep_only(&paths)).detach();
        }
    }

    /// Those of these files go: as each was with this size and time, or else as it is now. A path stands here in
    /// every way it's written.
    pub(super) fn forget_small(&self, files: Vec<(String, Option<crate::thumbs::Stamp>)>, cx: &mut Context<Self>) {
        if self.shot.is_none() && !files.is_empty() {
            let forget = move || files.iter().fold(true, |all, (p, was)| crate::thumbs::forget_kept(p, *was) && all);
            let job = faults::background(cx.background_executor(), Code::Background, forget);
            cx.spawn(async move |this, cx| {
                if job.await == Some(false) {
                    let _ = this.update(cx, |app: &mut App, cx| app.tidy_thumbs(cx));
                }
            })
            .detach();
        }
    }

    /// The first `new` items came since the last look: only their files are asked about.
    fn look_for_new(&mut self, new: usize, cx: &mut Context<Self>) {
        self.looked.at(&self.items);
        let paths: Vec<String> = self.items[..new].iter().map(|i| i.path.clone()).collect();
        let job = faults::background(cx.background_executor(), Code::Background, move || paths.into_iter().map(|p| (Path::new(&p).exists(), p)).collect::<Vec<_>>());
        cx.spawn(async move |this, cx| {
            let Some(asked) = job.await else { return };
            let _ = this.update(cx, |app: &mut App, cx| {
                for (there, path) in asked {
                    app.file_seen(path, there, cx);
                }
                app.search.stale();
                app.wake_reader();
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether an item's file was there at the last look (`look_for_files`). What is drawn asks this and never the
    /// drive: one that is slow or away would hold the window up.
    pub(super) fn there(&self, item: &Item) -> bool {
        !self.gone.contains(&item.path)
    }

    /// This file is there, or gone.
    pub(super) fn file_seen(&mut self, path: String, there: bool, cx: &mut Context<Self>) {
        if self.gone.contains(&path) != there {
            return;
        }
        let gone = std::rc::Rc::make_mut(&mut self.gone);
        if there {
            gone.remove(&path);
            // (It gets its small picture now.)
            self.thumbs.forget(&path, cx);
        } else {
            gone.insert(path);
        }
    }

    /// While the window shows small pictures: whether another program saves over one of their files. (On every
    /// drive and system alike: many network drives don't tell about it.)
    pub(super) fn watch_shown(&mut self, cx: &mut Context<Self>) {
        if self.watches_shown || self.shot.is_some() {
            return;
        }
        self.watches_shown = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let Ok(held) = this.update(cx, |app: &mut App, _| {
                let shown = visible(app.hwnd) && window::on_screen(app.hwnd);
                let held = if shown { app.thumbs.held(true) } else { Vec::new() };
                // (The next drawing begins again.)
                app.watches_shown = !held.is_empty();
                held
            }) else {
                return;
            };
            if held.is_empty() {
                return;
            }
            let changed = faults::background(cx.background_executor(), Code::Background, move || crate::thumbs::changed(held)).await;
            if let Some(changed) = changed.filter(|c| !c.is_empty()) {
                let _ = this.update(cx, |app: &mut App, cx| {
                    // Their text is read again. (`check` goes by the time of a file. Where only the size is another,
                    // Sharecrab or a second one made the file smaller: its text and its window stay.)
                    if app.saved_over(changed, cx) {
                        app.change_text(cx, |index| _ = index.check(), |_, _| {});
                    }
                });
            }
        })
        .detach();
    }

    /// These files are another picture than the small ones held of them, which were made of what they were before. Whether
    /// there are such. (Some can have been made anew since that was seen.)
    fn saved_over(&mut self, mut changed: Vec<(String, Option<crate::thumbs::Stamp>)>, cx: &mut Context<Self>) -> bool {
        changed.retain(|(path, was)| self.thumbs.is_of(path, was));
        if changed.is_empty() {
            return false;
        }
        changed.iter().for_each(|(p, _)| self.thumbs.forget(p, cx));
        self.forget_small(changed, cx);
        cx.notify();
        true
    }

    /// Which files are gone or changed. Asked in the background: a question to the disk for each picture in
    /// each frame makes scrolling slow.
    pub(super) fn look_for_files(&mut self, cx: &mut Context<Self>) {
        self.looked.at(&self.items);
        self.looked.running += 1;
        let paths: Vec<String> = self.items.iter().map(|i| i.path.clone()).collect();
        let held = self.thumbs.held(false);
        let binned: Vec<_> = self.binned.iter().map(|(was, .., i)| (i.id, *was, i.path.clone())).collect();
        let job = faults::background(cx.background_executor(), Code::Background, move || {
            let back: Vec<u64> = binned.into_iter().filter(|(_, was, path)| crate::thumbs::stamp(path) == Some(*was)).map(|b| b.0).collect();
            (paths.into_iter().filter(|p| !Path::new(p).exists()).collect(), crate::thumbs::changed(held), back)
        });
        let index = self.reader.is_some().then(|| self.index.clone());
        cx.spawn(async move |this, cx| {
            let seen = job.await;
            let _ = this.update(cx, |app: &mut App, cx| {
                app.looked.running -= 1;
                app.looked.all = Some(std::time::Instant::now());
                let Some((gone, changed, back)) = seen else { return };
                app.saved_over(changed, cx);
                app.out_of_the_bin(&back, cx);
                if *app.gone != gone {
                    // Those that are back get their small pictures now.
                    for back in app.gone.difference(&gone) {
                        app.thumbs.forget(back, cx);
                    }
                    app.gone = gone.into();
                    cx.notify();
                }
            });
            // The text of what was changed or deleted goes, and what's new is read.
            if let Some(index) = index {
                let _ = faults::background(cx.background_executor(), Code::Background, move || index.check()).await;
                let _ = this.update(cx, |app: &mut App, cx| {
                    app.search.stale();
                    app.wake_reader();
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

/// What the look for lost files was about.
#[derive(Default)]
pub(super) struct Looked {
    /// How many items there were, and the newest.
    items: (usize, Option<u64>),
    /// How many looks at all files go on, and when the last one ended.
    running: usize,
    all: Option<std::time::Instant>,
}

impl Looked {
    /// After this time a new capture is a reason to look at all files again.
    const ALL: Duration = Duration::from_secs(600);

    pub(super) fn at(&mut self, items: &[Item]) {
        self.items = (items.len(), items.first().map(|i| i.id));
    }

    /// The next look is at all files.
    pub(super) fn again(&mut self) {
        self.all = None;
    }

    pub(super) fn goes_on(&self) -> bool {
        self.running > 0
    }

    /// So many items came in front since the last look. None: all files are to be looked at.
    pub(super) fn new(&self, items: &[Item]) -> Option<usize> {
        let (count, first) = self.items;
        if items.len() == count && items.first().map(|i| i.id) == first {
            return Some(0);
        }
        // (One that goes on may not have seen what is new.)
        let lately = !self.goes_on() && self.all.is_some_and(|t| t.elapsed() < Looked::ALL);
        let new = items.len().checked_sub(count).filter(|_| lately)?;
        items.get(new).is_some_and(|i| Some(i.id) == first).then_some(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sharecrab made the file smaller itself: nobody saved over the picture.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_squeezed_picture_is_the_same_one() {
        crate::ui::ways_out::in_a_window(|app, cx| {
            let file = std::env::temp_dir().join(format!("sharecrab-squeezed-{:x}.png", crate::naming::random_u64()));
            crate::testimage::make().save(&file).unwrap();
            let path = file.to_string_lossy().into_owned();
            app.items.insert(0, serde_json::from_value(serde_json::json!({"id": 91, "kind": "Image", "path": path, "unix": 1})).unwrap());
            app.thumbs.begin();
            while app.thumbs.get(&path, 100.0).is_none() {
                std::thread::sleep(Duration::from_millis(10));
                app.thumbs.poll(true, cx);
            }
            // As `squeeze_file` does it: shorter, with the same time.
            let was = crate::thumbs::stamp(&path).unwrap();
            let png = std::fs::read(&file).unwrap();
            std::fs::write(&file, &png[..png.len() - 12]).unwrap();
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(was.1).unwrap();
            app.shared.send(Event::Shrunk { id: 91, bytes: png.len() as u64 - 12, was });
            app.handle_events(cx);
            assert!(crate::thumbs::changed(app.thumbs.held(false)).is_empty());
            std::fs::remove_file(&file).unwrap();
        });
    }

    #[test]
    fn only_new_files_are_looked_at() {
        let list = |ids: &[u64]| ids.iter().map(|id| serde_json::from_str(&format!(r#"{{"id":{id},"kind":"File","path":"","unix":0}}"#)).unwrap()).collect::<Vec<Item>>();
        let mut looked = Looked::default();
        assert_eq!(looked.new(&list(&[])), Some(0));
        assert_eq!(looked.new(&list(&[2, 1])), None, "never looked");
        looked.at(&list(&[2, 1]));
        looked.all = Some(std::time::Instant::now());
        assert_eq!(looked.new(&list(&[2, 1])), Some(0));
        assert_eq!(looked.new(&list(&[4, 3, 2, 1])), Some(2));
        // One is gone, or the first is another.
        assert_eq!(looked.new(&list(&[2])), None);
        assert_eq!(looked.new(&list(&[3, 1])), None);
        assert_eq!(looked.new(&list(&[4, 3, 1])), None);
        looked.running = 1;
        assert_eq!(looked.new(&list(&[3, 2, 1])), None);
        looked.running = 0;
        looked.again();
        assert_eq!(looked.new(&list(&[3, 2, 1])), None);
    }
}
