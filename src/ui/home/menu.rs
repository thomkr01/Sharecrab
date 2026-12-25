//! The left menu and the lines that open beside it.

use super::*;

/// A row of the menu that opens lines beside it, made when they're shown. `tell`: as `named` has it.
pub(super) fn opens(cx: &Context<App>, at: f32, icon: &str, label: &'static str, tell: bool, lines: Lines) -> Popup {
    let this = cx.weak_entity();
    let (name, tip) = named(label, tell);
    popup(label, menu_row("row", at, icon, name, true).tip(tip), move |_, cx| {
        let lines = this.update(cx, lines).unwrap_or_default();
        div().min_w(px(220.0)).child(Menu(lines)).into_any_element()
    })
    .full()
    .beside()
}

/// The name in a row of the menu and its tooltip. `tell`: there is no room for it, so the tooltip has it.
fn named(label: &'static str, tell: bool) -> (&'static str, &'static str) {
    if tell { ("", label.trim_end_matches("...")) } else { (label, "") }
}

/// A delay in whole seconds, in words.
fn delay_name(seconds: f32) -> String {
    match seconds {
        0.0 => "No delay".into(),
        1.0 => "1 second".into(),
        _ => format!("{seconds} seconds"),
    }
}

/// A line of a menu that does something to the app.
pub(super) fn line(cx: &Context<App>, label: impl Into<String>, f: impl Fn(&mut App, &mut Context<App>) + 'static) -> Mi {
    mi(label, App::on(cx, move |app, _, cx| f(app, cx)))
}

/// A line that runs one of Sharecrab's actions.
pub(super) fn runs(cx: &Context<App>, label: &str, a: Action) -> Mi {
    if !crate::sys::offers(a) {
        return Mi::Nothing;
    }
    line(cx, label, move |app, _| app.run(a))
}

/// A setting to tick; the menu stays open.
pub(super) fn box_line(cx: &Context<App>, label: &'static str, on: bool, set: fn(&mut Settings, bool)) -> Mi {
    if !crate::sys::shows(label) {
        return Mi::Nothing;
    }
    Mi::Any(check(label, on, label, App::put(cx, set)).into_any_element())
}

/// Ask for a picture file, then go on with it.
pub(in crate::ui) fn pick_picture(cx: &mut Context<App>, then: fn(&mut App, &Path, &mut Context<App>)) {
    ask(cx, || rfd::FileDialog::new().add_filter("Pictures", &crate::sys::files::kinds(crate::imgtools::PICTURES)).pick_file(), move |app, f, cx| then(app, &f, cx));
}

/// A line about the newest capture (or link); greyed out without one.
pub(super) fn last_line(cx: &Context<App>, label: &str, last: Option<Item>, f: fn(&mut App, &Item, &mut Context<App>)) -> Mi {
    let there = last.is_some();
    line(cx, label, move |app, cx| {
        if let Some(it) = &last {
            f(app, it, cx);
        }
    })
    .enabled(there)
}

impl App {
    // ------------------------------------------------------------- left menu

    pub(in crate::ui) fn menu(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows_at = self.seen.left.clone();
        let tell = narrow(window);
        let page = |at: f32, to: Page, icon: &str, label: &'static str, here: bool| {
            let go = App::on(cx, move |app, _, _| {
                if !here {
                    app.go(to);
                }
            });
            let (name, tip) = named(label, tell);
            page_row(label, at, icon, name, here, Some(&rows_at)).tip(tip).on_click(move |_, w, cx| go(w, cx))
        };
        let dir = s.screenshots_root();
        let folder = named("Screenshots folder...", tell);
        let at = |row: u8| row as f32 / 13.0;
        let rows = div()
            .flex()
            .flex_col()
            // Over the room kept for the scroll bar.
            .mr(px(-SCROLL_BAR_ROOM))
            .child(page(at(0), Page::Home, Page::Home.icon(), Page::Home.title(), self.page == Page::Home))
            .child(page(at(1), Page::History, Page::History.icon(), "History", self.page == Page::History))
            .child(separator())
            .child(opens(cx, at(2), "\u{E722}", "Capture", tell, App::capture_menu))
            .child(opens(cx, at(3), "\u{E898}", "Upload", tell, App::upload_menu))
            .child(opens(cx, at(4), "\u{E945}", "Workflows", tell, App::workflow_menu))
            .child(opens(cx, at(5), "\u{E90F}", "Tools", tell, App::tools_menu))
            .child(separator())
            .child(opens(cx, at(6), "\u{E8B9}", "After capture tasks", tell, App::after_capture_menu))
            .child(opens(cx, at(7), "\u{E753}", "After upload tasks", tell, App::after_upload_menu))
            .child(opens(cx, at(8), "\u{E774}", "Destinations", tell, App::destinations_menu))
            .child(reach(menu_row("folder", at(9), "\u{E8B7}", folder.0, false)).tip(folder.1).on_click(move |_, _, _| {
                let _ = std::fs::create_dir_all(&dir);
                tasks::open_path(&dir);
            }))
            .child(page(at(10), Page::Stats, "\u{E9D2}", "Stats...", self.page == Page::Stats))
            .child(separator())
            .child(opens(cx, at(11), "\u{EBE8}", "Debug", tell, App::debug_menu))
            // Settings and About in the last group, beside Debug.
            .child(page(at(12), Page::AppSettings, "\u{E713}", "Settings...", in_settings(self.page) && self.page != Page::About))
            .child(page(at(13), Page::About, "\u{E946}", "About...", self.page == Page::About));
        scroll("menu", rows).handle(&self.seen.left).into_any_element()
    }

    pub(super) fn after_capture_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
        let s = self.shared.settings();
        let thumbnail = row()
            .child(check("thumbnail", s.save_thumbnail, "Save a thumbnail too, width", App::put(cx, |s, v| s.save_thumbnail = v)))
            .child(num("thumbnail-width", s.thumbnail_width as f64, 16.0..=4000.0, App::put(cx, |s, v| s.thumbnail_width = v as u32)).suffix(" px").enabled(s.save_thumbnail).boxed());
        vec![
            box_line(cx, "Show the quick task menu (choose each time)", s.quick_task_menu, |s, v| s.quick_task_menu = v),
            box_line(cx, "Show the after-capture window", s.after_capture_window, |s, v| s.after_capture_window = v),
            box_line(cx, "Beautify", s.beautify_image, |s, v| s.beautify_image = v),
            box_line(cx, "Add image effect", s.add_effects, |s, v| s.add_effects = v),
            Mi::Line,
            box_line(cx, "Copy image to clipboard", s.copy_image, |s, v| s.copy_image = v),
            box_line(cx, "Save image to file", s.save_image, |s, v| s.save_image = v),
            box_line(cx, "Upload image to host", s.upload_image, |s, v| s.upload_image = v),
            box_line(cx, "Copy file path to clipboard", s.copy_file_path, |s, v| s.copy_file_path = v),
            box_line(cx, "Show file in folder", s.open_folder, |s, v| s.open_folder = v),
            box_line(cx, "Copy file to clipboard", s.copy_file, |s, v| s.copy_file = v),
            Mi::Any(thumbnail.into_any_element()),
            box_line(cx, "Save with a \"Save as\" dialog", s.save_as_dialog, |s, v| s.save_as_dialog = v),
            box_line(cx, "Open in image editor", s.open_editor, |s, v| s.open_editor = v),
            box_line(cx, "Pin to screen", s.pin_to_screen, |s, v| s.pin_to_screen = v),
            box_line(cx, "Print", s.print_image, |s, v| s.print_image = v),
            box_line(cx, "Run other programs (actions)", s.run_actions, |s, v| s.run_actions = v),
            box_line(cx, "Copy folder path to clipboard", s.copy_folder_path, |s, v| s.copy_folder_path = v),
            box_line(cx, "Analyse the picture (AI)", s.analyze_image, |s, v| s.analyze_image = v),
            box_line(cx, "Scan for QR codes", s.scan_qr, |s, v| s.scan_qr = v),
            box_line(cx, "Read the text (OCR)", s.do_ocr, |s, v| s.do_ocr = v),
            box_line(cx, "Ask before uploading", s.before_upload_window, |s, v| s.before_upload_window = v),
            box_line(cx, "Delete the file after uploading", s.delete_after_upload, |s, v| s.delete_after_upload = v),
            Mi::Head("Beautify, effect and actions: Settings › After capture".into()),
            Mi::Line,
            box_line(cx, "Play capture sound", s.play_sound, |s, v| s.play_sound = v),
            Mi::Line,
            box_line(cx, "Show a notification", s.show_notification, |s, v| s.show_notification = v),
        ]
    }

    pub(super) fn after_upload_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
        use settings::ShareService;
        let s = self.shared.settings();
        let services = ShareService::ALL.into_iter().map(|v| tick(v.label(), s.share_service == v, App::put(cx, move |s, _| s.share_service = v))).collect();
        let mut out = vec![
            box_line(cx, "Copy URL to clipboard", s.copy_url, |s, v| s.copy_url = v),
            box_line(cx, "Open URL", s.open_url, |s, v| s.open_url = v),
            box_line(cx, "Shorten URL (is.gd)", s.shorten_url, |s, v| s.shorten_url = v),
            box_line(cx, "Show QR code", s.show_qr, |s, v| s.show_qr = v),
            box_line(cx, "Show the after-upload window", s.after_upload_window, |s, v| s.after_upload_window = v),
            box_line(cx, "Share the link with", s.share_url, |s, v| s.share_url = v),
            sub(s.share_service.label(), services),
        ];
        if s.share_service == ShareService::Custom {
            out.push(Mi::Any(field("share-custom", s.share_custom, App::put(cx, |s, v| s.share_custom = v)).hint("https://example.com/share?u={url}").width(260.0).into_any_element()));
        }
        if s.share_service == ShareService::Pushbullet {
            out.push(Mi::Any(field("pushbullet", s.pushbullet_token, App::put(cx, |s, v| s.pushbullet_token = v)).password().hint("Pushbullet access token").width(260.0).into_any_element()));
        }
        out
    }

    pub(super) fn destinations_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
        use settings::Service;
        let s = self.shared.settings();
        let mut out = vec![tick("Keep on this computer only", !s.upload_image, App::put(cx, |s, _| s.upload_image = false)), Mi::Line, Mi::Head("Upload every capture to:".into())];
        for svc in Service::ALL {
            let label = if svc == Service::Custom && !s.uploader.request_url.is_empty() { format!("Custom uploader: {}", s.uploader.name) } else { svc.label().to_string() };
            let needs_setup = (svc == Service::Imgur && s.imgur_client_id.trim().is_empty() && !s.imgur_unofficial) || (svc == Service::Custom && s.uploader.request_url.trim().is_empty());
            let choose = line(cx, label, move |app, cx| {
                app.edit(cx, |s| {
                    s.service = svc;
                    s.upload_image = true;
                });
                if needs_setup {
                    app.go(Page::Destinations);
                }
            });
            out.push(choose.chosen(s.upload_image && s.service == svc));
        }
        out.extend([Mi::Line, line(cx, "Destination settings…", |app, _| app.go(Page::Destinations))]);
        out
    }

    pub(super) fn debug_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
        let mut out = Vec::new();
        // Only in the test build (DevSharecrab): not part of what's published.
        #[cfg(windows)]
        if cfg!(debug_assertions) {
            out.push(line(cx, "Compare with ShareX…", |app, _| app.go(Page::Compare)));
        }
        out.extend([
            line(cx, "Open data folder", |_, _| {
                let d = settings::data_dir();
                let _ = std::fs::create_dir_all(&d);
                tasks::open_path(&d);
            }),
            line(cx, "Open settings file", |app, _| {
                app.shared.settings().save();
                tasks::show_in_folder(&Settings::path());
            }),
            Mi::Line,
            line(cx, "Copy a debug report", |app, _| {
                app.copy(&crate::applog::report(&app.shared.settings()), "Debug report copied: paste it into your message.");
            })
            .hint(format!("Version, {}, screens, the settings that matter (no keys, passwords or folders) and the log's last lines, ready to paste into a message or a GitHub issue.", words::SYSTEM)),
            line(cx, "Save a debug report\u{2026}", |_, cx| {
                let name = format!("Sharecrab-debug-report-{}.txt", crate::naming::now().text().get(..10).unwrap_or("now"));
                ask(
                    cx,
                    move || tasks::ask_where(rfd::FileDialog::new().set_file_name(&name).add_filter("Text", &["txt"]), "txt"),
                    |app, f, _| match std::fs::write(&f, crate::applog::report(&app.shared.settings())) {
                        Ok(()) => tasks::show_in_folder(&f),
                        Err(e) => app.toast(format!("Couldn't save the report: {e}"), true),
                    },
                );
            }),
            line(cx, "Open the log file", |_, _| {
                let p = crate::applog::path();
                if p.is_file() {
                    tasks::show_in_folder(&p);
                } else {
                    let _ = std::fs::create_dir_all(crate::applog::folder());
                    tasks::open_path(&crate::applog::folder());
                }
            }),
            Mi::Line,
            line(cx, "Re-register hotkeys", |_, _| crate::native::reload_hotkeys()),
        ]);
        out
    }

    pub(super) fn capture_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
        let chooses = crate::sys::chooses_window();
        let mut out = vec![
            runs(cx, "\u{E7F4}  Fullscreen", Action::Fullscreen),
            runs(cx, if chooses { "🗔  Window that you choose\u{2026}" } else { "🗔  Active window" }, Action::ActiveWindow),
            runs(cx, "\u{E977}  Active monitor", Action::ActiveMonitor),
            runs(cx, "\u{F407}  Region", Action::Region),
            runs(cx, "\u{F407}  Region on the live screen", Action::RegionLive),
            runs(cx, "\u{E777}  Last region", Action::LastRegion),
            runs(cx, "\u{E9A6}  Fixed region", Action::CustomRegion),
            runs(cx, "\u{EC8F}  Scrolling capture", Action::ScrollingCapture),
            runs(cx, "\u{E8D2}  Text (OCR)", Action::Ocr),
        ];
        let mut windows: Vec<Mi> = crate::capture::window_list()
            .into_iter()
            .map(|(hwnd, title)| {
                let shown = if title.chars().count() > 60 { title.chars().take(58).collect::<String>() + "…" } else { title.clone() };
                mi(shown, move |_, _| crate::native::run_window(hwnd)).hint(title)
            })
            .collect();
        if windows.is_empty() {
            windows.push(Mi::Head("No windows".into()));
        }
        if crate::sys::shows("Window") {
            out.push(sub("🗔  Window", windows));
        }
        let auto = if self.auto_capture { "⏹  Stop auto capture" } else { "\u{E823}  Auto capture" };
        out.extend([runs(cx, auto, Action::AutoCapture).hint("A capture every few seconds (Settings › Capture)"), Mi::Line]);
        if self.recording {
            out.push(runs(cx, "⏹  Stop screen recording", Action::StopRecording));
        } else {
            out.extend([
                runs(cx, "🎥  Screen recording", Action::RecordVideo),
                runs(cx, "\u{E8B2}  Screen recording (GIF)", Action::RecordGif),
                if chooses {
                    runs(cx, "🗔  Record a window that you choose\u{2026}", Action::RecordActiveWindow).hint("The desktop shows its list of windows, and only the one you choose is recorded")
                } else {
                    runs(cx, "🗔  Record the active window", Action::RecordActiveWindow).hint("The window that was in front before this menu, without picking an area")
                },
            ]);
        }
        let now = self.shared.settings().capture_delay_secs;
        let delays = [0.0f32, 1.0, 2.0, 3.0, 5.0, 10.0].map(|d| tick(delay_name(d), now == d, App::put(cx, move |s, _| s.capture_delay_secs = d)));
        out.extend([Mi::Line, sub("⏱  Screenshot delay", delays.into())]);
        out
    }

    pub(super) fn upload_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
        let last = self.items.iter().find(|i| i.exists()).cloned();
        vec![
            line(cx, "\u{E8A5}  Upload file...", |_, cx| {
                ask(cx, || rfd::FileDialog::new().set_title("Upload files").pick_files(), |app, files, _| files.iter().for_each(|f| app.upload_path(f)));
            }),
            runs(cx, "📋  Upload from clipboard\u{2026}", Action::ClipboardPreview).hint("Shows what's on the clipboard first; the hotkey can upload it straight away"),
            line(cx, "\u{E70B}  Upload text...", |app, _| app.text_upload = Some(String::new())),
            line(cx, "🔗  Upload from a link...", |app, cx| {
                app.link_upload = Some(String::new());
                // A copied link is put in, unless something is typed first.
                in_background(cx, || tasks::from_clipboard(|mut c| c.get_text().ok()), |app, copied, _| {
                    let copied = copied.trim();
                    if copied.starts_with("http") && !copied.contains(char::is_whitespace) && app.link_upload.as_deref() == Some("") {
                        app.link_upload = Some(copied.to_string());
                    }
                });
            }),
            line(cx, "📁  Upload folder...", |_, cx| {
                ask(cx, || rfd::FileDialog::new().set_title("Upload a folder (packed as .zip)").pick_folder(), |app, d, _| app.upload_folder(d));
            }),
            last_line(cx, "\u{E74A}  Upload last capture", last, |app, it, _| tasks::start_upload(app.shared.clone(), it.clone())),
            Mi::Head("Tip: drop files on this window to upload them.".into()),
        ]
    }

    pub(super) fn workflow_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
        let keyed = crate::sys::key_commands().is_none();
        let name = |hk: &crate::settings::Hotkey| if keyed { format!("{}    {}", hk.action.label(), hk.text()) } else { hk.action.label().to_string() };
        let mut out: Vec<Mi> = self.shared.settings().hotkeys.iter().map(|hk| runs(cx, &name(hk), hk.action)).collect();
        out.extend([Mi::Line, line(cx, "Edit hotkeys…", |app, _| app.go(Page::Hotkeys))]);
        out
    }

    pub(super) fn tools_menu(&mut self, cx: &mut Context<Self>) -> Vec<Mi> {
        let tool = |label: &str, t: crate::toolpage::Tool| {
            if !crate::sys::shows(t.label()) {
                return Mi::Nothing;
            }
            line(cx, label, move |app, _| {
                app.tool_page.set_tool(t);
                app.go(Page::Tools);
            })
        };
        let last = self.items.iter().find(|i| i.exists()).cloned();
        let last_picture = self.items.iter().find(|i| i.kind == Kind::Image && i.exists()).cloned();
        let link = self.items.iter().find(|i| !i.url.is_empty()).cloned();
        vec![
            line(cx, "Image editor…", |app, cx| {
                if app.editor.is_some() {
                    app.show_editor(cx);
                } else {
                    pick_picture(cx, App::open_editor_file);
                }
            }),
            line(cx, "Image and file tools…", |app, _| app.go(Page::Tools)),
            runs(cx, "Screen colour picker", Action::ColorPicker),
            runs(cx, "Monitor test", Action::MonitorTest),
            runs(cx, if crate::native::highlighter_on() { "Pointer highlighter off" } else { "Pointer highlighter" }, Action::MouseHighlighter),
            runs(cx, "Actions toolbar", Action::ActionsToolbar),
            runs(cx, "Pin a part of the screen", Action::PinRegion),
            runs(cx, "Analyse a part of the screen (AI)", Action::AnalyzeImage),
            runs(cx, "Screen ruler", Action::Ruler).hint("Drag over what to measure; its size is shown and copied"),
            runs(cx, if crate::native::ruler_open() { "Close the ruler bar" } else { "Ruler bar" }, Action::RulerBar).hint("A ruler that stays on top: drag it, R turns it, the wheel makes it longer"),
            tool("Borderless windows\u{2026}", crate::toolpage::Tool::Borderless),
            tool("Video converter\u{2026}", crate::toolpage::Tool::VideoConvert),
            runs(cx, "Read QR code from screen", Action::QrScan),
            line(cx, "Make a QR code…", |app, cx| app.show_qr(QrView::new(String::new(), true), cx)),
            line(cx, "Pin a picture to the screen…", |_, cx| pick_picture(cx, App::pin_file)),
            runs(cx, "Pin the copied picture", Action::PinClipboard),
            line(cx, "Close all pinned pictures", |app, cx| app.close_pins(cx)).enabled(!self.pins.is_empty()),
            Mi::Line,
            runs(cx, "Capture text from the screen (OCR)", Action::Ocr),
            line(cx, "Read text from a picture file…", |_, cx| pick_picture(cx, App::ocr_file)),
            Mi::Line,
            last_line(cx, "Open last capture", last.clone(), |_, it, _| tasks::open_path(Path::new(&it.path))),
            last_line(cx, "Show last capture in folder", last, |_, it, _| tasks::show_in_folder(Path::new(&it.path))),
            last_line(cx, "Copy last picture again", last_picture, |app, it, cx| app.copy_picture(Path::new(&it.path), cx)),
            last_line(cx, "Copy last link", link, |app, it, _| {
                app.copy(&it.url, "Link copied");
            }),
        ]
    }
}

#[test]
fn one_second_is_no_seconds() {
    assert_eq!([0.0, 1.0, 2.0].map(delay_name), ["No delay", "1 second", "2 seconds"]);
}
