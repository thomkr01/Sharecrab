//! The questions before and after a capture and an upload.

use super::*;

/// Text to select and copy, not to change.
pub(super) fn read_only(f: Field) -> Div {
    div().w_full().capture_key_down(|e, _, cx| {
        let k = &e.keystroke;
        let copying = k.modifiers.control && matches!(k.key.as_str(), "a" | "c");
        if !copying && !matches!(k.key.as_str(), "left" | "right" | "up" | "down" | "home" | "end" | "tab" | "escape") {
            cx.stop_propagation();
        }
    })
    .child(f)
}

/// Something is being done: an arc going round.
pub(super) fn spinner(window: &mut Window) -> Div {
    window.request_animation_frame();
    let ms = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() % SPINNER_PERIOD_MS;
    let turn = ms as f32 / SPINNER_RADIAN_MS;
    div().flex_none().size(px(16.0)).child(
        gpui::canvas(|_, _, _| {}, move |b, _, window, cx| {
            let c = Rect::from(b).center();
            let arc: Vec<Pos2> = (0..=16).map(|i| c + Vec2::angled(turn + i as f32 * 0.28) * 6.5).collect();
            Brush { window, cx }.path(&arc, false, 2.0, pal().text);
        })
        .size_full(),
    )
}

pub(super) enum Source<'a> {
    File(&'a Item),
    Image(&'a image::RgbaImage),
}

/// A question's picture, once it's made.
pub(super) struct Shown(pub(super) Option<Pic>);

/// The picture of a question, centred, at most this big. It's made once, off the window's thread
/// (its place is kept meanwhile), and leaves the graphics card when the question goes.
pub(super) fn picture(from: Source, (w, h): (f32, f32), window: &mut Window, cx: &mut Cx) -> Div {
    let (id, size): (ElementId, _) = match from {
        Source::File(i) => (("file-picture", i.id).into(), (i.width, i.height)),
        Source::Image(i) => (("picture", i.as_raw().as_ptr() as usize).into(), i.dimensions()),
    };
    let st = window.use_keyed_state(id, cx, |_, cx: &mut Context<Shown>| {
        let made = match from {
            Source::File(i) => {
                let path = i.path.clone();
                faults::background(cx.background_executor(), Code::Background, move || crate::picturefiles::small(Path::new(&path), 1600).ok().map(|(i, _)| shrunk(&i, 1600)))
            }
            Source::Image(i) => {
                let i = i.clone();
                faults::background(cx.background_executor(), Code::Background, move || Some(shrunk(&i, 4096)))
            }
        };
        cx.spawn(async move |this, cx| {
            let pic = made.await.flatten();
            let _ = this.update(cx, |s, cx| {
                s.0 = pic;
                cx.notify();
            });
        })
        .detach();
        cx.on_release(|s, cx| {
            if let Some(p) = &s.0 {
                p.free(cx);
            }
        })
        .detach();
        Shown(None)
    });
    let k = (w / size.0.max(1) as f32).min(h / size.1.max(1) as f32).min(1.0);
    row().justify_center().child(match &st.read(cx).0 {
        Some(p) => p.fit(w, h),
        None => gap(size.1 as f32 * k),
    })
}

/// No bigger than this across or down: the graphics card has a size limit.
pub(super) fn shrunk(img: &image::RgbaImage, most: u32) -> Pic {
    if img.width().max(img.height()) <= most {
        return Pic::new(img);
    }
    Pic::new(&crate::shrink::within(img, most, image::imageops::FilterType::Lanczos3))
}

impl App {
    // ------------------------------------------------------------- before and after a capture or upload

    /// The after-upload window: the file, its link, and what to do with it.
    pub(super) fn after_upload_view(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let v = self.after_upload.front()?;
        let button = |s: &'static str, act: fn(&mut App, &Item, &str)| {
            btn(s).click(App::on(cx, move |app, _, _| {
                if let Some((item, url)) = app.after_upload.front().map(|v| (v.item.clone(), v.url.clone())) {
                    act(app, &item, &url);
                }
            }))
        };
        let there = self.there(&v.item);
        let buttons = wrap()
            .mt(px(SPACE_S))
            .child(button("Copy link", |app, _, url| { app.copy(url, "Link copied"); }))
            .child(button("Open link", |_, _, url| tasks::open_url(url)))
            .child(button("QR code", |app, _, url| app.qr = Some(QrView::new(url.into(), false))))
            .child(button("Open file", |_, item, _| tasks::open_path(Path::new(&item.path))).enabled(there))
            .child(button("Show in folder", |_, item, _| tasks::show_in_folder(Path::new(&item.path))).enabled(there))
            .child({
                let this = cx.weak_entity();
                let url = v.url.clone();
                menu_button("share", "Share \u{25BE}", move || {
                    let one = |svc: settings::ShareService| {
                        let (this, url) = (this.clone(), url.clone());
                        mi(svc.label(), move |_, cx| {
                            let _ = this.update(cx, |app, _| {
                                let (shared, url) = (app.shared.clone(), url.clone());
                                // Pushbullet's answer can take a while.
                                crate::working::spawn_as(Code::Share, move || _ = faults::attempt(Code::Share, || tasks::share_link_with(&shared.settings(), svc, &url)));
                            });
                        })
                    };
                    settings::ShareService::ALL.into_iter().map(one).collect()
                })
            })
            .children(self.items.iter().find(|i| i.id == v.item.id && !self.deleting_online.contains(&i.id) && i.uploads.iter().any(|(l, k)| *l == v.url && !k.is_empty())).map(|_| {
                btn("Delete online copy").click(App::on(cx, |app, _, _| {
                    let id = app.after_upload.front().map(|v| v.item.id);
                    app.deleting = app.items.iter().find(|i| Some(i.id) == id).map(|i| (Gone::Online, vec![i.clone()]));
                }))
            }))
            .child(btn("Close").id("close-upload").click(App::on(cx, |app, _, _| _ = app.after_upload.pop_front())));
        let body = col()
            .children((v.item.kind == Kind::Image).then(|| picture(Source::File(&v.item), (540.0, 260.0), window, cx)))
            .child(small(v.item.file_name()))
            .child(read_only(field("after-upload-link", v.url.clone(), |_, _, _| {})))
            .child(buttons)
            .children(more_wait(self.after_upload.len() - 1, "upload").map(small));
        Some(dialog("after-upload", "Uploaded", 540.0, App::on(cx, |app, _, _| _ = app.after_upload.pop_front()), body).into_any_element())
    }

    pub(in crate::ui) fn apply_capture(&mut self, v: AfterView, cx: &mut Context<Self>) {
        let steps = v.pending.steps.clone().unwrap_or_default();
        if steps.pin {
            self.add_pin((*v.img).clone(), cx);
        }
        if steps.annotate {
            self.open_editor(crate::editor::Editor::new(v.img, None, Some(v.pending)), cx);
        } else {
            let shared = self.shared.clone();
            crate::working::spawn_as(Code::Capture, move || {
                let (img, p) = crate::rescue::let_go(v.img, v.pending);
                tasks::after_capture_with(&shared, img, p.info, p.window, &p.source, steps);
            });
        }
    }

    /// When the review window couldn't open, and for pictures of the app: the same question,
    /// over the main window.
    pub(super) fn after_capture_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let v = self.after_view.front()?;
        // The box's size, and the picture's room in its left card: both follow a small window.
        let room = window.viewport_size();
        let wide = (f32::from(room.width) * 0.96 - 36.0).min(940.0);
        let tall = ((f32::from(room.height) - crate::titlebar::HEIGHT) * 0.96 - 38.0).min(620.0);
        let fit = (wide * 0.37 - 32.0, tall - 180.0);
        let shown = div().size_full().flex().items_center().justify_center().child(picture(Source::Image(&v.img), fit, window, cx));
        let tick = App::with(cx, |app, i: usize, _, _| {
            if let Some(v) = app.after_view.front_mut() {
                let steps = v.pending.steps.get_or_insert_default();
                *steps.rows()[i].1 ^= true;
            }
        });
        let answer = App::with(cx, |app, go: bool, _, cx| {
            if !go {
                app.drop_capture();
            } else if let Some(v) = app.after_view.pop_front() {
                app.apply_capture(v, cx);
            }
        });
        let steps = v.pending.steps.clone().unwrap_or_default();
        let question = aftercapture::view(shown.into_any_element(), v.img.dimensions(), &steps, tick, answer);
        Some(over("after-capture", 940.0, |_, _| {}, div().h(px(tall)).child(question)).into_any_element())
    }

    pub(super) fn drop_capture(&mut self) {
        self.after_view.pop_front();
        self.toast("Capture dropped.", false);
    }

    /// The before-upload window: the file that's about to go, to say yes or no.
    pub(super) fn before_upload_view(&self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let v = self.before_view.front()?;
        let answer = App::with(cx, |app, k: usize, _, _| {
            if k == 0 {
                app.keep_file();
            } else if let Some(mut v) = app.before_view.pop_front() {
                match v.items.len() {
                    1 => tasks::start_upload_with(app.shared.clone(), v.items.remove(0), v.delete, false),
                    _ if v.delete => v.items.into_iter().for_each(|item| tasks::start_upload_with(app.shared.clone(), item, true, true)),
                    _ => tasks::start_uploads(app.shared.clone(), v.items),
                }
            }
        });
        let (one, size) = (Some(&v.items).filter(|all| all.len() == 1).map(|all| &all[0]), human_size(v.items.iter().map(|i| i.bytes).sum()));
        let body = col()
            .children(one.filter(|i| i.kind == Kind::Image).map(|i| picture(Source::File(i), (520.0, 280.0), window, cx)))
            .child(text(format!("{} · {size}", one.map_or_else(|| format!("{} files", v.items.len()), Item::file_name))))
            .child(small(format!("to {}{}", s.service.short(), if v.delete { ", then deleted from this PC" } else { "" })))
            .child(ask_buttons(&[("Don't upload", false), ("Upload", true)], answer))
            .children(more_wait(self.before_view.len() - 1, "upload").map(small));
        Some(dialog("before-upload", if one.is_some() { "Upload this?" } else { "Upload these?" }, 520.0, App::on(cx, |app, _, _| app.keep_file()), body).into_any_element())
    }

    pub(super) fn keep_file(&mut self) {
        let several = self.before_view.pop_front().is_some_and(|v| v.items.len() > 1);
        self.toast(if several { "Not uploaded; the files are kept." } else { "Not uploaded; the file is kept." }, false);
    }

    /// What's on the clipboard, shown before it's uploaded.
    pub(super) fn clip_view(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let v = self.clip.as_ref()?;
        let body = match &v.content {
            tasks::ClipContent::Picture(img) => col().child(weak(format!("Picture · {} × {} pixels", img.width(), img.height()))).child(picture(Source::Image(img), (580.0, 380.0), window, cx)),
            tasks::ClipContent::Text(_) => {
                let (shown, said) = v.text.clone();
                col()
                    .child(weak(said))
                    .child(read_only(field("clip-text", shown, |_, _, _| {}).rows(1, 18)).font_family(mono_font()))
            }
            tasks::ClipContent::Files(list) => {
                let sizes = &v.sizes;
                let rows = list.iter().zip(sizes).enumerate().map(|(i, (p, size))| {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    row().id(("clip-file", i)).child(text(name)).child(small(size.map_or("folder".into(), human_size)).flex_none()).tip(p.display().to_string())
                });
                let (files, folders) = (sizes.iter().flatten().count(), sizes.iter().filter(|s| s.is_none()).count());
                let mut says = Vec::new();
                if files > 0 {
                    says.push(format!("{files} file{} · {}", crate::plaintext::s_of(files), human_size(sizes.iter().flatten().sum())));
                }
                if folders > 0 {
                    says.push(format!("{folders} folder{}, packed first", crate::plaintext::s_of(folders)));
                }
                col().child(weak(says.join(" · "))).child(scroll("clip-files", col().children(rows)).most(340.0))
            }
        };
        let upload = App::on(cx, |app, _, _| {
            if let Some(v) = app.clip.take() {
                tasks::upload_content(&app.shared, v.content);
                app.toast("Uploading…", false);
            }
        });
        let buttons = row()
            .mt(px(SPACE_M))
            .child(btn("Upload").main().large().click(upload))
            .child(btn("Cancel").large().click(App::on(cx, |app, _, _| app.clip = None)))
            .child(small(format!("to {}", self_dest(&self.shared))));
        Some(dialog("clip", "Upload from the clipboard", 580.0, App::on(cx, |app, _, _| app.clip = None), body.child(buttons)).into_any_element())
    }

    /// The text that was read, ready to copy, search or translate.
    pub(super) fn ocr_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let v = self.ocr.front()?;
        let lines = v.text.lines().count().max(1);
        let words = v.text.split_whitespace().count();
        let said = format!("{lines} line{} · {words} word{}{}", if lines == 1 { "" } else { "s" }, if words == 1 { "" } else { "s" }, if v.copied { " · already copied" } else { "" });
        let typed = App::with(cx, |app, t, _, _| {
            if let Some(v) = app.ocr.front_mut() {
                v.text = t;
                v.copied = false;
            }
        });
        let copy = App::on(cx, |app, _, _| {
            if let Some(text) = app.ocr.front().map(|v| v.text.clone()) {
                let copied = app.copy(&text, "Text copied");
                app.ocr.iter_mut().take(1).for_each(|v| v.copied = copied);
            }
        });
        let pick = App::with(cx, |app, k, _, _| {
            if let Some(v) = app.ocr.front_mut() {
                v.link = k;
            }
        });
        let open = App::on(cx, |app, _, _| {
            if let Some(v) = app.ocr.front() {
                tasks::open_url(&crate::ocr::service_url(crate::ocr::SERVICE_LINKS[v.link].1, &v.text));
            }
        });
        let body = col().child(weak(said)).child(field("ocr-text", v.text.clone(), typed).rows(8, 16)).child(
            row()
                .mt(px(SPACE_S))
                .child(btn("Copy text").main().large().click(copy))
                .child(dropdown("ocr-link", crate::ocr::SERVICE_LINKS.map(|l| l.0), Some(v.link), pick).width(160.0))
                .child(btn("Open").click(open)),
        );
        let body = body.children(more_wait(self.ocr.len() - 1, "text").map(small));
        Some(dialog("ocr", v.title, 520.0, App::on(cx, |app, _, _| _ = app.ocr.pop_front()), body).into_any_element())
    }
}
