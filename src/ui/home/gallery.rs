//! The gallery: its tiles and what one can do with them.

use super::*;

/// The width of the empty gallery's large buttons.
const EMPTY_BUTTON_W: f32 = 150.0;

/// Tiles in this much room: their width and height, and how many side by side.
pub(in crate::ui) fn grid(room: f32) -> (f32, f32, usize) {
    let w = tile_width(room);
    let h = if w <= TILE_W { TILE_H } else { w * 0.78 + 26.0 };
    (w, h, (((room + TILE_GAP + 0.5) / (w + TILE_GAP)).floor() as usize).max(1))
}

/// How wide a tile is: as many as fit side by side, filling the room exactly.
pub(super) fn tile_width(room: f32) -> f32 {
    let n = ((room + TILE_GAP) / (TILE_W + TILE_GAP)).round().max(1.0);
    ((room - (n - 1.0) * TILE_GAP) / n).floor().max(120.0)
}

impl App {
    pub(super) fn copy_picture(&mut self, p: &Path, cx: &mut Context<Self>) {
        let p = p.to_path_buf();
        in_background(cx, move || faults::attempt(Code::CopyPicture, || crate::imgtools::open(&p).and_then(|i| tasks::copy_image(&i))), |app, (), _| app.toast("Copied to clipboard", false));
    }

    pub(super) fn pin_file(&mut self, p: &Path, cx: &mut Context<Self>) {
        let p = p.to_path_buf();
        in_background(cx, move || Some(crate::imgtools::open(&p)), |app, img, cx| match img {
            Ok(img) => app.add_pin(img, cx),
            Err(e) => app.toast(e, true),
        });
    }

    // ------------------------------------------------------------- the gallery

    pub(in crate::ui) fn gallery(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Preview: what the Capture and Upload menus hold.
        if self.shot.is_some() && std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() == Ok("menus") {
            let mut lines = self.capture_menu(cx);
            lines.extend(self.upload_menu(cx));
            let p = pal();
            return div().flex().child(div().min_w(px(252.0)).p(px(SPACE_S)).rounded(px(ROUND)).bg(p.window).border_1().border_color(p.button_hover).child(Menu(lines))).into_any_element();
        }
        if self.items.is_empty() {
            return self.empty_state(s, self.gallery_room(window), window, cx);
        }
        self.captures(s, window, cx)
    }

    /// Every capture as a picture: search, and only the visible rows are drawn.
    pub(super) fn captures(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let found = self.found(cx);
        self.follow_picks(&found);
        self.thumbs.sharp = s.sharp_gallery;
        let room = self.gallery_room(window);
        let w = tile_width(room);
        let n = self.counted(found.len());
        let search = (room - 120.0).clamp(150.0, 260.0);
        let bar = wrap()
            .flex_none()
            .mb(px(SPACE_S))
            .child(self.search_box(search, cx))
            .child(self.beside_search(weak(n), room - search, cx));
        let page = div().flex().flex_col().size_full().min_h_0().child(bar);
        if found.is_empty() {
            return page.child(weak("Nothing matches the search.")).into_any_element();
        }
        let (_, h, cols) = grid(room);
        let (count, all) = (found.len().div_ceil(cols), found.len());
        let rows = cx.processor(move |app, rows: std::ops::Range<usize>, window, cx| {
            rows.map(|r| {
                let tiles: Vec<_> = found.iter().skip(r * cols).take(cols).filter_map(|i| app.items.get(*i).cloned()).collect();
                div().flex().gap(px(TILE_GAP)).h(px(h + TILE_GAP)).children(tiles.into_iter().map(|it| app.tile(it, w, h, window, cx)))
            })
            .collect()
        });
        let list = gpui::uniform_list("captures", count, rows).track_scroll(&self.seen.gallery).size_full();
        let at = self.seen.gallery.0.borrow().base_handle.clone();
        let laid = Laid { size: (w, h), gap: TILE_GAP, cols, head: 0.0 };
        page.child(self.framed(list, laid, all, &at, cx).child(scrollbar("captures-bar", &at))).into_any_element()
    }

    pub(super) fn search_box(&self, width: f32, cx: &Context<Self>) -> Div {
        search_field("filter", &self.filter, "Search names, text and dates", Some(width), App::with(cx, |app, t, _, _| app.filter = t))
    }

    /// The items the search finds, as `textsearch::found` puts them (their places in the list).
    pub(super) fn found(&mut self, cx: &mut Context<Self>) -> std::rc::Rc<Vec<usize>> {
        let filter = self.filter.clone();
        self.found_for(&filter, cx)
    }

    /// The same for any words typed.
    pub(in crate::ui) fn found_for(&mut self, filter: &str, cx: &mut Context<Self>) -> std::rc::Rc<Vec<usize>> {
        if !filter.trim().is_empty() {
            if let Some(since) = self.search.to_load() {
                let index = self.index.clone();
                in_background(cx, move || Some(index.texts()), move |app, texts, _| app.search.loaded(since, texts));
            }
        }
        self.search.find(filter, &self.items, self.items.1)
    }

    /// How many are shown, of how many.
    pub(super) fn counted(&self, shown: usize) -> String {
        if shown == self.items.len() { format!("{shown} item{}", s_of(shown)) } else { format!("{shown} of {}", self.items.len()) }
    }

    /// How wide the page is beside the menu, without its edges and the scroll bar.
    fn gallery_room(&self, window: &Window) -> f32 {
        f32::from(window.viewport_size().width) - self.beside_page(window) - 24.0
    }

    pub(super) fn empty_state(&mut self, s: &Settings, room: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        // What to press, or where the desktop gives no hotkeys, what to bind keys to.
        let commands = crate::sys::key_commands();
        let why = commands.as_ref().map(|&(why, _)| weak(why).text_size(px(LINE_SIZE)).w(px(520.0)).max_w_full().text_center().mt(px(SPACE_M)));
        let (shown, wide): (Vec<(SharedString, &str)>, f32) = match commands {
            Some((_, commands)) => (commands.iter().take(3).map(|&(command, does)| (command.into(), does)).collect(), 520.0),
            None => (s.hotkeys.iter().map(|hk| (hk.text().into(), hk.action.label())).collect(), 400.0),
        };
        let keys = row()
            .items_start()
            .gap(px(28.0))
            // Wider where a name needs it, narrower only in a narrow window.
            .min_w(px(wide.min(room)))
            .max_w_full()
            .p(px(SPACE_XXL))
            .rounded(px(ROUND_LARGE))
            .bg(p.tile)
            .child(col().flex_none().gap(px(SPACE_M)).children(shown.iter().map(|(press, _)| strong(press.clone()).text_color(p.accent).whitespace_nowrap())))
            .child(col().min_w_0().gap(px(SPACE_M)).children(shown.iter().map(|(_, does)| text(*does).truncate())));
        let buttons = wrap()
            .justify_center()
            .child(btn("Capture region").size(EMPTY_BUTTON_W, BUTTON_H).click(App::on(cx, |app, _, _| app.run(Action::Region))))
            .child(btn("Entire screen").size(EMPTY_BUTTON_W, BUTTON_H).click(App::on(cx, |app, _, _| app.run(Action::Fullscreen))))
            .child(btn("Upload a file").size(EMPTY_BUTTON_W, BUTTON_H).click(App::on(cx, |_, _, cx| ask(cx, || rfd::FileDialog::new().pick_file(), |app, f, _| app.upload_path(&f)))));
        // (In the middle also with the room for the scroll bar.)
        let page = div()
            .flex()
            .flex_col()
            .items_center()
            .pl(px(SCROLL_BAR_ROOM))
            .pt(px(SPACE_WIDE))
            .child(super::welcome::mark_and_waves(room, window, cx))
            .child(strong("No captures yet").text_size(px(LARGE_TEXT)).line_height(px(28.0)).mt(px(SPACE_XL)))
            .child(weak("Your screenshots and recordings will appear here.").mt(px(SPACE_L)).mb(px(18.0)))
            .child(keys.flex_none())
            .children(why)
            .child(buttons.flex_none().mt(px(18.0)).mb(px(SPACE_L)))
            .child(weak("You can also drop files here to upload them.").text_size(px(LINE_SIZE)));
        scroll("welcome", page).into_any_element()
    }

    /// A tile's name and picture, with its edge.
    pub(in crate::ui) fn tile_face(&mut self, it: &Item, w: f32, h: f32, picked: bool, window: &Window) -> Stateful<Div> {
        let p = pal();
        let (pic_w, pic_h) = (w - 6.0, h - 29.0);
        let missing = self.gone.contains(&it.path);
        let (mut shown, mut needs_a_part) = (None, false);
        if matches!(it.kind, Kind::Image | Kind::Video) && !missing {
            match self.thumbs.get(&it.path, pic_w.max(pic_h) * window.scale_factor()) {
                Some(Thumb::Ready(pic)) => {
                    let [iw, ih] = pic.size.map(|v| v as f32);
                    let k = (pic_w / iw).min(pic_h / ih);
                    shown = Some(pic.sized(iw * k, ih * k));
                }
                Some(Thumb::Failed(why)) => needs_a_part = crate::sys::photos::needs_a_part(why),
                None => {}
            }
        }
        let inside = div().relative().w(px(pic_w)).h(px(pic_h)).flex().flex_col().items_center().justify_center();
        let inside = match shown {
            Some(pic) => inside.child(super::with_length(pic, self.thumbs.facts(&it.path))),
            None => {
                let name = it.kind_name();
                let (glyph, says) = match it.kind {
                    _ if missing => ("⚠", "File moved or deleted"),
                    Kind::Video => ("▶", name),
                    Kind::Gif => ("\u{E8B2}", name),
                    Kind::File => ("\u{E8A5}", name),
                    // (The viewer says which.)
                    Kind::Image if needs_a_part => ("⚠", crate::sys::photos::MISSING),
                    Kind::Image => ("…", ""),
                };
                let says = weak(says).text_size(px(NOTE_SIZE)).h(px(15.0)).line_height(px(15.0));
                inside.rounded(px(ROUND_MARK)).bg(p.bg.gamma_multiply(0.9)).pt(px(6.5)).gap(px(7.5)).child(icon(glyph, 30.0, p.weak)).child(says)
            }
        };
        let online = !it.url.is_empty();
        // In the middle of the tile, unless a long one needs all the room up to the link.
        let name = div()
            .absolute()
            .top(px(NAME_TOP))
            .left(px(NAME_SIDE))
            .right(px(NAME_SIDE))
            .h(px(NAME_H))
            .flex()
            .child(div().flex_1())
            .child(div().min_w_0().text_size(px(13.5)).line_height(px(NAME_H)).truncate().child(it.file_name()))
            .child(div().flex_1().when(online, |d| d.min_w(px(LINK_W + NAME_SIDE))));
        div()
            .id("tile")
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .rounded(px(TILE_ROUND))
            .bg(p.tile)
            .hover(move |d| d.bg(p.tile_hover))
            .child(name)
            .child(div().absolute().top(px(26.0)).left(px(3.0)).child(inside))
            // The edge over the picture's corners.
            .child(div().absolute().inset_0().rounded(px(TILE_ROUND)).map(|d| if picked { d.border_2().border_color(p.accent) } else { d.border_1().border_color(p.edge) }))
    }

    /// One picture tile: click to pick, drag out to copy the file wherever it's dropped.
    pub(super) fn tile(&mut self, it: Item, w: f32, h: f32, window: &Window, cx: &mut Context<Self>) -> Popup {
        let p = pal();
        let face = self.tile_face(&it, w, h, self.picks.has(it.id), window);
        let missing = self.gone.contains(&it.path);
        let link = (!it.url.is_empty()).then(|| {
            let url = it.url.clone();
            div()
                .id("copy-link")
                .absolute()
                .top(px(NAME_TOP))
                .right(px(NAME_SIDE))
                .w(px(LINK_W))
                .h(px(NAME_H))
                .rounded(px(ROUND_SMALL))
                .bg(p.accent)
                .hover(move |d| d.bg(lit(p.accent, p.on_accent())))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("🔗", 11.0, p.on_accent()))
                .tip("Copy link")
                // Not a click on the tile too.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.copy(&url, "Link copied");
                    cx.notify();
                }))
        });
        let tip = format!(
            "{}\n{} · {}{}{}",
            it.path,
            it.time,
            human_size(it.bytes),
            if it.url.is_empty() { String::new() } else { format!("\n{}", it.url) },
            if missing { "" } else { "\nDrag it out to copy it into a folder, a chat or anywhere else" }
        );
        let (this, id, path) = (cx.weak_entity(), it.id, PathBuf::from(&it.path));
        let touch = pad(
            "touch",
            |_, _, _| {},
            move |t, _, cx| {
                if t.press != Press::Over {
                    let _ = this.update(cx, |app, cx| app.tile_touched(id, &path, t, cx));
                }
            },
        );
        // What takes the pointer, over the picture. (A plain click shows only the edge.)
        let marked = self.picks.marked() && self.picks.has(id);
        let over = div().absolute().inset_0().rounded(px(TILE_ROUND)).when(marked, |d| d.bg(picked_tint()));
        let face = face.child(over.child(touch)).children(link);
        let face = if missing {
            face
        } else {
            let wide = crate::dragout::SIDE * window.scale_factor();
            let picture = self.thumbs.shown(&it.path).map(|pic| pic.at(wide));
            crate::dragout::source(face, self.dragged_with(&it), picture)
        };
        self.with_menu(("item", id), face, tip, it, cx)
    }

    /// Something that stands for a capture: it says `tip`, and has the capture's menu on a right-click.
    pub(super) fn with_menu(&self, id: impl Into<ElementId>, face: Stateful<Div>, tip: String, it: Item, cx: &Context<Self>) -> Popup {
        let (this, of) = (cx.weak_entity(), it.id);
        let face = face.on_mouse_down(MouseButton::Right, cx.listener(move |app, _, _, cx| {
            app.pick_for_menu(of);
            app.seen.menu = Some(of);
            cx.notify();
        }));
        popup(id, face.tip(if self.seen.menu == Some(of) { String::new() } else { tip }), move |_, cx| Menu(this.update(cx, |app, cx| app.item_menu(it, cx)).unwrap_or_default()).into_any_element())
            .right_click()
            .closed(App::on(cx, move |app, _, _| {
                if app.seen.menu == Some(of) {
                    app.seen.menu = None;
                }
            }))
    }

    pub(super) fn tile_touched(&mut self, id: u64, path: &Path, t: Touch, cx: &mut Context<Self>) {
        match t.press {
            Press::Down if t.button == MouseButton::Left => self.seen.pressed = Some(t.at),
            Press::Drag if self.seen.pressed.is_some_and(|from| (t.at - from).length() > 6.0) => {
                self.seen.pressed = None;
                let files = self.items.iter().find(|i| i.id == id).map(|i| self.dragged_with(i)).unwrap_or_default();
                if path.exists() {
                    self.drag_out(files, cx);
                }
            }
            Press::Up if self.seen.pressed.take().is_some() && t.rect.contains(t.at) => {
                if self.pick_with(id, t.mods) {
                    return cx.notify();
                }
                self.picks.one(id);
                if t.clicks == 2 && path.exists() {
                    tasks::open_path(path);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    /// The system's drag: dropped on a folder or a program, the file is copied there. On Windows it
    /// lasts until it's dropped and the window is drawn meanwhile, so it starts once the app is free.
    pub(super) fn drag_out(&mut self, files: std::rc::Rc<Vec<PathBuf>>, cx: &mut Context<Self>) {
        use crate::dragout::Outcome;
        let hwnd = self.hwnd;
        cx.spawn(async move |this, cx| {
            let (name, them) = (crate::plaintext::files(&files), if files.len() == 1 { "it" } else { "them" });
            let done = crate::dragout::files(hwnd, &files).await;
            let _ = this.update(cx, |app, cx| {
                match done {
                    Ok(Outcome::Copied) => app.toast(format!("{name} copied where you dropped {them}"), false),
                    #[cfg(windows)]
                    Ok(Outcome::Linked) => app.toast(format!("Shortcut to {name} made where you dropped {them}"), false),
                    #[cfg(windows)]
                    Ok(Outcome::OnItself) => {}
                    Ok(Outcome::Cancelled) => {}
                    Err(e) => app.toast(format!("Couldn't drag {them} out: {e}"), true),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn item_menu(&mut self, it: Item, cx: &mut Context<Self>) -> Vec<Mi> {
        if self.picks.marked() && self.picks.has(it.id) {
            return self.picked_menu(cx);
        }
        let exists = it.exists();
        let picture = exists && it.kind == Kind::Image;
        // The link is the online address when uploaded, otherwise the file's place on this PC.
        let online = !it.url.is_empty();
        let deletable = it.deletable();
        let busy = self.deleting_online.contains(&it.id);
        let kept = if online && !deletable { crate::upload::why_kept(&it.url) } else { "" };
        let it = std::rc::Rc::new(it);
        let does = |label: &str, f: fn(&mut App, &Item, &mut Context<App>)| {
            if !crate::sys::shows(label) {
                return Mi::Nothing;
            }
            let it = it.clone();
            line(cx, label, move |app, cx| f(app, &it, cx))
        };
        vec![
            does("Open", |_, it, _| tasks::open_path(Path::new(&it.path))).enabled(exists),
            does("Show in folder", |_, it, _| tasks::show_in_folder(Path::new(&it.path))).enabled(exists),
            Mi::Line,
            does("Copy image", |app, it, cx| app.copy_picture(Path::new(&it.path), cx)).enabled(picture),
            does("Edit in image editor", |app, it, cx| app.open_editor_file(Path::new(&it.path), cx)).enabled(picture),
            does(crate::sys::Depends::Pin.name(), |app, it, cx| app.pin_file(Path::new(&it.path), cx)).enabled(picture),
            does("Show link as QR code", |app, it, cx| app.show_qr(QrView::new(it.url.clone(), false), cx)).enabled(online),
            does("Read text (OCR)", |app, it, cx| app.ocr_file(Path::new(&it.path), cx)).enabled(picture),
            if crate::sys::shows(crate::toolpage::Tool::VideoConvert.label()) {
                does("Convert\u{2026}", |app, it, _| app.convert_video(PathBuf::from(&it.path))).enabled(exists && crate::videothumb::is_video(Path::new(&it.path)))
            } else {
                Mi::Nothing
            },
            does("Copy file path", |app, it, _| { app.copy(&it.path, "File path copied"); }),
            does(if online { "Copy link" } else { "Copy link (file location)" }, |app, it, _| { app.copy(if it.url.is_empty() { &it.path } else { &it.url }, "Link copied"); }).enabled(online || exists),
            does(if online { "Open link" } else { "Open link (show in folder)" }, |_, it, _| if it.url.is_empty() { tasks::show_in_folder(Path::new(&it.path)) } else { tasks::open_url(&it.url) }).enabled(online || exists),
            does("Upload", |app, it, _| tasks::start_upload(app.shared.clone(), it.clone())).enabled(exists),
            Mi::Line,
            does("Delete online copy", |app, it, _| app.deleting = Some((Gone::Online, vec![it.clone()]))).enabled(deletable && !busy).hint(kept),
            does("Remove from history", |app, it, cx| app.remove_asked(vec![it.clone()], cx)),
            does("Delete file", |app, it, _| app.deleting = Some((Gone::File, vec![it.clone()]))).enabled(exists),
        ]
    }
}
