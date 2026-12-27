//! QR codes, uploading text and links, and reading text from a file.

use super::*;

// ------------------------------------------------------------- parts of the questions

/// How big a QR code is shown.
pub(super) const QR_SIDE: f32 = 260.0;

pub(super) fn is_link(s: &str) -> bool {
    s.trim().starts_with("http://") || s.trim().starts_with("https://")
}

impl App {
    // ------------------------------------------------------------- QR codes, uploading text, links and folders

    pub(super) fn qr_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let q = self.qr.as_mut()?;
        if q.text != q.shown_for {
            q.shown_for = q.text.clone();
            q.img = if q.text.is_empty() { None } else { crate::extras::qr_image(&q.text, 8).ok() };
            if let Some(old) = q.pic.take() {
                old.free(cx);
            }
            // Made in the size it's shown, so its squares stay sharp.
            let side = (QR_SIDE * window.scale_factor()).round() as u32;
            q.pic = q.img.as_ref().map(|img| Pic::exact(&image::imageops::resize(img, side, side, image::imageops::FilterType::Nearest)));
        }
        let top = if q.editable {
            let set = App::with(cx, |app, t, _, _| {
                if let Some(q) = app.qr.as_mut() {
                    q.text = t;
                }
            });
            field("qr-text", q.text.clone(), set).hint("Type a link or any text").rows(2, 8).start().into_any_element()
        } else {
            weak(q.text.clone()).into_any_element()
        };
        let there = q.img.is_some();
        let copy = App::on(cx, |app, _, _| {
            if let Some(img) = app.qr.as_ref().and_then(|q| q.img.as_ref()) {
                match tasks::copy_image(img) {
                    Ok(_) => app.toast("QR code copied", false),
                    Err(e) => faults::report(Code::CopyPicture, e),
                }
            }
        });
        let save = App::on(cx, |app, _, cx| {
            if let Some(img) = app.qr.as_ref().and_then(|q| q.img.clone()) {
                app.save_as(Arc::new(img), "qr-code.png", cx);
            }
        });
        let copy_text = App::on(cx, |app, _, _| {
            if let Some(text) = app.qr.as_ref().map(|q| q.text.clone()) {
                app.copy(&text, "Text copied");
            }
        });
        let body = col()
            .child(top)
            .child(row().justify_center().child(match &q.pic {
                Some(p) => p.sized(QR_SIDE, QR_SIDE),
                None => weak(if q.text.is_empty() { "Type something to make a QR code." } else { "This is too long for a QR code." }),
            }))
            .child(row().child(btn("Copy picture").enabled(there).click(copy)).child(btn("Save…").enabled(there).click(save)).child(btn("Copy text").click(copy_text)));
        let close = App::on(cx, |app, _, cx| {
            if let Some(pic) = app.qr.take().and_then(|q| q.pic) {
                pic.free(cx);
            }
        });
        Some(dialog("qr", "QR code", 320.0, close, body).into_any_element())
    }

    pub(super) fn text_upload_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let t = self.text_upload.clone()?;
        let send = App::on(cx, |app, _, _| match crate::extras::text_file(app.text_upload.as_deref().unwrap_or_default()) {
            Ok(p) => {
                app.text_upload = None;
                app.upload_paths(&[p]);
            }
            Err(e) => app.toast(e, true),
        });
        let body = col()
            .child(weak("Uploaded as a .txt file to your chosen destination."))
            .child(field("text-upload-text", t.clone(), App::with(cx, |app, t, _, _| app.text_upload = app.text_upload.is_some().then_some(t))).rows(10, 20).start())
            .child(row().child(btn("Upload").enabled(!t.trim().is_empty()).click(send)));
        Some(dialog("text-upload", "Upload text", 460.0, App::on(cx, |app, _, _| app.text_upload = None), body).into_any_element())
    }

    pub(super) fn link_upload_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let link = self.link_upload.clone()?;
        let ok = is_link(&link);
        let body = col()
            .child(weak("The file the link points to is saved in your screenshots folder and uploaded to your chosen destination (up to 200 MB)."))
            .child(
                div()
                    // Enter in the box uploads; leaving the box doesn't.
                    .capture_key_down(cx.listener(|app, e: &gpui::KeyDownEvent, _, cx| {
                        if e.keystroke.key == "enter" && !e.is_held && app.link_upload.as_deref().is_some_and(is_link) {
                            app.send_link();
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .child(field("link-upload-link", link, App::with(cx, |app, t, _, _| app.link_upload = app.link_upload.is_some().then_some(t))).hint("https://\u{2026}").start()),
            )
            .child(row().child(btn("Upload").enabled(ok).click(App::on(cx, |app, _, _| app.send_link()))));
        Some(dialog("link-upload", "Upload from a link", 460.0, App::on(cx, |app, _, _| app.link_upload = None), body).into_any_element())
    }

    pub(super) fn send_link(&mut self) {
        if let Some(l) = self.link_upload.take() {
            tasks::upload_from_link(self.shared.clone(), l.trim().to_string());
        }
    }

    /// Pack each folder, then upload the packages together with `items`.
    pub(in crate::ui) fn upload_folders(&mut self, dirs: Vec<PathBuf>, mut items: Vec<Item>) {
        let shared = self.shared.clone();
        dirs.iter().for_each(|dir| self.toast(format!("Packing {}…", dir.display()), false));
        crate::working::spawn_as(Code::Pack, move || {
            for dir in dirs {
                match crate::extras::zip_folder(&dir) {
                    Ok(zip) => {
                        let item = Item {
                            id: history::new_id(),
                            kind: Kind::File,
                            path: zip.to_string_lossy().into_owned(),
                            time: crate::naming::now().text(),
                            unix: crate::naming::unix_time(),
                            url: String::new(),
                            uploads: Vec::new(),
                            source: crate::extras::PACKED.into(),
                            width: 0,
                            height: 0,
                            bytes: std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0),
                            window: String::new(),
                            more: Default::default(),
                        };
                        shared.send(Event::Captured(item.clone(), None));
                        items.push(item);
                    }
                    Err(e) => faults::report(Code::Pack, e),
                }
            }
            tasks::start_uploads(shared, items);
        });
    }

    pub(in crate::ui) fn ocr_file(&mut self, p: &Path, cx: &mut Context<Self>) {
        let p = p.to_path_buf();
        in_background(cx, move || Some(crate::imgtools::open(&p)), |app, img, _| match img {
            Ok(img) => tasks::start_ocr(app.shared.clone(), img),
            Err(e) => app.toast(format!("Couldn't open the picture: {e}"), true),
        });
    }
}
