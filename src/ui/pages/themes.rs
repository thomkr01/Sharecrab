//! Colour themes and the custom theme.

use super::*;

/// Something to choose with a picture and a name; the one in use is marked.
pub(super) fn tile(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let p = pal();
    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .gap(px(SPACE_M))
        .w(px(116.0))
        .p(px(SPACE_M))
        .rounded(px(ROUND))
        .border_1()
        .border_color(if on { p.accent } else { p.sep })
        .bg(if on { p.hover } else { p.tile })
        .hover(move |d| d.bg(p.tile_hover))
        .cursor_pointer()
}

/// The cross on something that goes away with it: a kept thing's tile, a message.
pub(in crate::ui) fn cross(id: String, tip: String, act: impl Fn(&mut Window, &mut Cx) + 'static) -> Stateful<Div> {
    let p = pal();
    div()
        .id(SharedString::from(id))
        .flex_none()
        .px(px(3.0))
        .rounded(px(ROUND_SMALL))
        .hover(move |d| d.bg(p.button_hover))
        .tip(tip)
        .child(icon("\u{E711}", 11.0, p.weak))
        .on_click(move |_, w, cx| {
            cx.stop_propagation();
            act(w, cx);
        })
}

/// Where a file of this name is in a list of kept files.
pub(super) fn kept_at(list: &[String], name: &str) -> Option<usize> {
    list.iter().position(|f| serde_json::from_str::<serde_json::Value>(f).is_ok_and(|f| file_name(&f) == name))
}

/// "My theme", or "My theme 2" and so on when that is kept already.
pub(super) fn new_name(list: &[String], base: &str) -> String {
    (1..).map(|n| if n == 1 { base.to_string() } else { format!("{base} {n}") }).find(|n| kept_at(list, n).is_none()).unwrap_or_default()
}

/// A file into a list, in place of one of the same name. False: the list is full.
pub(super) fn keep_file(list: &mut Vec<String>, file: &serde_json::Value) -> bool {
    match kept_at(list, &file_name(file)) {
        Some(n) => list[n] = file.to_string(),
        None if list.len() >= MOST_KEPT => return false,
        None => list.push(file.to_string()),
    }
    true
}

/// Read a theme or glass file that somebody made. (Not on the window's thread: it can lie on a drive that sleeps.)
pub(super) fn read_file(path: &std::path::Path, what: &str) -> Result<serde_json::Value, String> {
    use std::io::Read;
    let mut text = String::new();
    let n = std::fs::File::open(path).and_then(|f| f.take(512 * 1024 + 1).read_to_string(&mut text)).map_err(|e| e.to_string())?;
    if n > 512 * 1024 {
        return Err(format!("A {what} file is at most 512 KB."));
    }
    // Notepad may put a mark of UTF-8 first.
    serde_json::from_str(text.trim_start_matches('\u{FEFF}')).map_err(|_| format!("It isn't a {what} file."))
}

/// Ask where to save a theme or glass file, and save it there.
pub(super) fn write_file(cx: &mut Context<App>, what: &'static str, file: &serde_json::Value) {
    let text = serde_json::to_string_pretty(file).unwrap_or_default();
    let name: String = file_name(file).chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' }).collect();
    ask(
        cx,
        move || tasks::ask_where(rfd::FileDialog::new().set_title(format!("Save as a {what} file")).set_file_name(format!("{name}.json")).add_filter(format!("Sharecrab {what}"), &["json"]), "json"),
        move |_, f, _| match crate::savefile::write_whole(&f, text.as_bytes()) {
            Ok(()) => tasks::show_in_folder(&f),
            Err(e) => crate::faults::report_as(Code::SaveAs, format!("Couldn't save the {what} file: {e}"), e),
        },
    );
}

/// A square of a colour that opens the colour wheel, with one's recent and favourite colours.
pub(super) fn colour_square(id: String, c: Color32, s: &Settings, cx: &Context<App>, set: impl Fn(Color32, &mut Window, &mut Cx) + 'static) -> impl IntoElement {
    let load = |v: &[[u8; 4]]| v.iter().map(|c| Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])).collect::<Vec<_>>();
    let kept = crate::colorpick::Kept { recent: load(&s.editor_recent_colors), favorites: load(&s.editor_favorite_colors) };
    let keep = App::put(cx, |s, (recent, favorites): (Vec<Color32>, Vec<Color32>)| {
        let bytes = |v: &[Color32]| v.iter().map(|c| c.to_srgba_unmultiplied()).collect::<Vec<_>>();
        (s.editor_recent_colors, s.editor_favorite_colors) = (bytes(&recent), bytes(&favorites));
    });
    crate::colorpick::swatch(id, c, kept, set, move |r, f, w, cx| keep((r, f), w, cx))
}

/// Every colour theme with its logo and name, the one in use marked.
pub(super) fn theme_list(s: &Settings, draft: Option<&ThemeDraft>, cx: &Context<App>, window: &Window) -> Div {
    let p = pal();
    // A theme of Sharecrab's is used at once; the custom theme being made is closed.
    let own = themes().iter().enumerate().map(|(i, t)| {
        let id = t.id.clone();
        let set = App::on(cx, move |app, _, cx| {
            if app.keep_draft(cx) {
                app.theme_draft = None;
                let id = id.clone();
                app.edit(cx, |s| s.colour_theme = id);
            }
        });
        reach(tile(i, i == chosen_theme()).child(logo(shown(i), 28.0, window)).child(t.name.clone())).on_click(move |_, w, cx| set(w, cx))
    });
    // A new custom theme, made from the theme in use under a name not in the list yet.
    let make = App::on(cx, |app, _, cx| {
        if !app.keep_draft(cx) {
            return;
        }
        let s = app.shared.settings();
        app.theme_draft = ThemeDraft::new(with_theme(chosen_theme(), |t| t.to_file(&new_name(&s.saved_themes, "My theme"))));
    });
    let open = custom_file(s).filter(|_| is_custom(theme()));
    // The one being made has a tile of its own until a kept one has its name.
    let new = draft.is_some_and(|d| kept_at(&s.saved_themes, &file_name(&d.file)).is_none());
    let pen = || div().flex().flex_none().items_center().justify_center().size(px(28.0)).child(icon("\u{E771}", 18.0, p.accent));
    // Custom names are longer: these tiles are wider.
    let custom = tile(themes().len(), new).w(px(176.0)).child(pen()).child(div().min_w_0().truncate().child("New theme"));
    // The saved ones: chosen, they open in the custom theme; the cross deletes one from the list.
    let saved = s.saved_themes.iter().enumerate().map(|(n, text)| {
        let file: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
        let mark = match file["logo"].as_str() {
            Some(id) => logo(shown(find_theme(id)), 28.0, window),
            None => pen(),
        };
        // Marked: the one being made, else the one in use.
        let on = match draft {
            Some(d) => file_name(&d.file) == file_name(&file),
            None => open.as_ref() == Some(&file),
        };
        // A kept theme is used at once, and opens to be changed.
        let choose = App::on(cx, move |app, _, cx| {
            if !app.keep_draft(cx) {
                return;
            }
            let Some(text) = app.shared.settings().saved_themes.get(n).cloned() else { return };
            app.theme_draft = serde_json::from_str(&text).ok().and_then(ThemeDraft::new);
            app.edit(cx, |s| {
                s.custom_theme = text;
                s.colour_theme = CUSTOM.into();
            });
        });
        let name = file_name(&file);
        let delete = App::on(cx, {
            let name = name.clone();
            move |app, _, cx| {
                let mut draft = app.theme_draft.take();
                app.edit(cx, |s| delete_theme(s, &mut draft, n));
                app.theme_draft = draft;
                app.toast(format!("\u{201C}{name}\u{201D} is deleted from your custom themes."), false);
            }
        });
        let cross = cross(format!("delete-theme-{n}"), format!("Delete \u{201C}{name}\u{201D}"), delete);
        reach(tile(themes().len() + 1 + n, on).w(px(176.0)).child(mark).child(div().flex_1().min_w_0().truncate().child(name)).child(cross)).on_click(move |_, w, cx| choose(w, cx))
    });
    col()
        .gap(px(SPACE_L))
        .child(div().flex().flex_wrap().gap(px(SPACE_M)).children(own))
        .child(small("CUSTOM THEMES").text_color(p.weak))
        .child(div().flex().flex_wrap().gap(px(SPACE_M)).children(saved).child(reach(custom).on_click(move |_, w, cx| make(w, cx))))
}

/// A custom theme goes out of the list. Open or in use, it would be kept there again when another is chosen.
fn delete_theme(s: &mut Settings, draft: &mut Option<ThemeDraft>, n: usize) {
    if n >= s.saved_themes.len() {
        return;
    }
    let Ok(file) = serde_json::from_str(&s.saved_themes.remove(n)) else { return };
    let name = file_name(&file);
    draft.take_if(|d| file_name(&d.file) == name);
    if s.colour_theme == CUSTOM && custom_file(s).is_some_and(|f| file_name(&f) == name) {
        s.colour_theme = Settings::default().colour_theme;
    }
}

/// Whether this theme file is in the list of custom themes, as it is.
pub(super) fn is_saved(s: &Settings, file: &serde_json::Value) -> bool {
    s.saved_themes.iter().any(|t| serde_json::from_str(t).is_ok_and(|t| Theme::as_saved(&t) == *file))
}

/// A theme or glass file's name as the list shows it.
pub(super) fn file_name(file: &serde_json::Value) -> String {
    Some(file["name"].as_str().unwrap_or_default().trim()).filter(|n| !n.is_empty()).unwrap_or("Custom").to_string()
}

/// The most custom themes, or own glasses, that are kept.
pub(super) const MOST_KEPT: usize = 30;

fn list_is_full() -> String {
    format!("The list holds {MOST_KEPT} custom themes. Delete one first.")
}

/// Changes to a custom theme being made are undone and done again in order; changes to one thing
/// close together are one step, and a theme that can't be read is no change.
#[test]
pub(super) fn theme_changes_undo_and_redo() {
    let start = with_theme(0, |t| t.to_file("Mine"));
    let mut d = ThemeDraft::new(start.clone()).unwrap();
    let t0 = std::time::Instant::now();
    let colour = |c: &'static str| move |f: &mut serde_json::Value| f["dark"]["accent"] = c.into();
    d.change("accent", colour("#112233"), t0);
    d.change("accent", colour("#445566"), t0 + Duration::from_millis(100));
    d.change("name", |f| f["name"] = "Other".into(), t0 + Duration::from_millis(200));
    d.change("text", |f| f["dark"]["text"] = "nothing".into(), t0 + Duration::from_millis(300));
    assert_eq!((d.undo.len(), d.file["dark"]["accent"].as_str(), file_name(&d.file).as_str()), (2, Some("#445566"), "Other"));
    d.step(true);
    assert_eq!(file_name(&d.file), "Mine");
    d.step(true);
    assert_eq!(d.file, start);
    d.step(true);
    assert_eq!((d.file == start, d.redo.len()), (true, 2));
    d.step(false);
    assert_eq!(d.file["dark"]["accent"], "#445566");
    d.change("accent", colour("#778899"), t0 + Duration::from_secs(5));
    assert!(d.redo.is_empty() && d.theme.look(true).accent != with_theme(0, |t| t.look(true).accent));
    // To one look and back: the other one is still there, and one look is what's saved.
    let two = d.file.clone();
    let looks = |n: usize| move |f: &mut serde_json::Value| set_looks(f, n);
    d.change("looks", looks(1), t0 + Duration::from_secs(7));
    assert!(d.theme.only == Some(true) && d.saved()["light"].is_null() && d.saved()["dark"] == two["dark"] && d.saved().get("only").is_none());
    let again = ThemeDraft::new(d.saved()).unwrap();
    assert!(again.theme.only == Some(true) && again.saved() == d.saved() && again.file["light"].is_object());
    d.change("looks", looks(2), t0 + Duration::from_secs(9));
    assert!(d.saved()["dark"].is_null() && d.saved()["light"] == two["light"]);
    d.change("looks", looks(0), t0 + Duration::from_secs(11));
    assert_eq!((&d.file, d.saved()), (&two, two.clone()));
}

/// A deleted theme isn't in use or open any more, or it would be kept again when another is chosen.
#[test]
fn a_deleted_theme_is_let_go() {
    let [a, b] = ["A", "B"].map(|name| with_theme(0, |t| t.to_file(name)));
    let kept = Settings { saved_themes: vec![a.to_string(), b.to_string()], custom_theme: b.to_string(), colour_theme: CUSTOM.into(), ..Default::default() };
    let (mut s, mut draft) = (kept.clone(), ThemeDraft::of_settings(&kept));
    delete_theme(&mut s, &mut draft, 0);
    assert!(draft.is_some() && s.colour_theme == CUSTOM && s.saved_themes == [b.to_string()], "another one stays as it is");
    delete_theme(&mut s, &mut draft, 0);
    assert!(draft.is_none() && s.colour_theme != CUSTOM && s.saved_themes.is_empty());
    // A new one is being made while the deleted one is in use.
    let (mut s, mut draft) = (kept, ThemeDraft::new(with_theme(0, |t| t.to_file("C"))));
    delete_theme(&mut s, &mut draft, 1);
    assert!(draft.is_some() && s.colour_theme != CUSTOM);
}

/// The custom theme's file, when it can be read.
pub(super) fn custom_file(s: &Settings) -> Option<serde_json::Value> {
    serde_json::from_str(&s.custom_theme).ok().filter(|f| Theme::parse(f, true).is_ok())
}

/// Both looks (0), only the dark one (1) or only the light one (2) in a theme file with both.
pub(super) fn set_looks(file: &mut serde_json::Value, n: usize) {
    if let Some(f) = file.as_object_mut() {
        f.remove("only");
        match n {
            0 => {}
            n => _ = f.insert("only".into(), if n == 1 { "dark" } else { "light" }.into()),
        }
    }
}

/// The custom theme being made: its file (with both looks, also when it uses one), the theme read from it, and its steps to undo and redo.
pub(in crate::ui) struct ThemeDraft {
    pub(super) file: serde_json::Value,
    pub(super) theme: Theme,
    pub(super) undo: Vec<serde_json::Value>,
    pub(super) redo: Vec<serde_json::Value>,
    /// What the last change was to and when: changes to one thing close together (a drag on the
    /// colour wheel, typing a name) are undone in one step.
    pub(super) last: Option<(String, std::time::Instant)>,
    /// Its own logo picture, as shown in the list of logos.
    pub(super) picture: std::cell::RefCell<Option<Arc<gpui::RenderImage>>>,
}

impl ThemeDraft {
    pub(in crate::ui) fn new(file: serde_json::Value) -> Option<ThemeDraft> {
        let file = Theme::with_both_looks(&file);
        let theme = Theme::parse(&file, true).ok()?;
        Some(ThemeDraft { file, theme, undo: Vec::new(), redo: Vec::new(), last: None, picture: Default::default() })
    }

    /// The custom theme in use, open to be changed.
    pub(in crate::ui) fn of_settings(s: &Settings) -> Option<ThemeDraft> {
        custom_file(s).filter(|_| s.colour_theme == CUSTOM).and_then(ThemeDraft::new)
    }

    /// The file as it is given to others. (The settings keep the look that isn't used, to go back to.)
    pub(super) fn saved(&self) -> serde_json::Value {
        Theme::as_saved(&self.file)
    }

    /// To another file, read already.
    pub(super) fn set(&mut self, file: serde_json::Value, theme: Theme) {
        self.file = file;
        self.theme = theme;
        self.picture.replace(None);
    }

    /// One change at `now`, when the theme can still be read.
    pub(super) fn change(&mut self, what: &str, f: impl FnOnce(&mut serde_json::Value), now: std::time::Instant) {
        let mut file = self.file.clone();
        f(&mut file);
        let file = Theme::with_both_looks(&file);
        let Some(theme) = (file != self.file).then(|| Theme::parse(&file, true).ok()).flatten() else { return };
        let goes_on = self.last.as_ref().is_some_and(|(w, at)| w == what && now.duration_since(*at) < Duration::from_millis(800));
        if !goes_on {
            self.undo.push(self.file.clone());
        }
        self.redo.clear();
        self.last = Some((what.to_string(), now));
        self.set(file, theme);
    }

    /// Undo (`back`) or do again one change.
    pub(super) fn step(&mut self, back: bool) {
        let Some(file) = (if back { self.undo.pop() } else { self.redo.pop() }) else { return };
        let Ok(theme) = Theme::parse(&file, true) else { return };
        let old = std::mem::replace(&mut self.file, file.clone());
        if back { self.redo.push(old) } else { self.undo.push(old) }
        self.last = None;
        self.set(file, theme);
    }
}

/// A change to the custom theme being made; `what` names what it changes.
pub(super) fn custom_put<T: 'static>(cx: &Context<App>, what: String, f: impl Fn(&mut serde_json::Value, T) + 'static) -> impl Fn(T, &mut Window, &mut Cx) + 'static {
    App::with(cx, move |app, v, _, _| app.draft_change(&what, |file| f(file, v)))
}

/// The custom theme: its colours in groups beside a preview of them, its logo, its name and theme files.
pub(super) fn custom_colours(s: &Settings, draft: &ThemeDraft, cx: &Context<App>, window: &Window) -> Div {
    let p = pal();
    let file = &draft.file;
    let which = if draft.theme.only.unwrap_or(s.dark_theme) { "dark" } else { "light" };
    let own = draft.theme.look(s.dark_theme);
    // One colour: a square of it that opens the colour wheel, what it colours, and its hex or, for
    // text, how well it can be read. `place`: where it is in the file.
    let chip = |label: &str, c: Color32, place: Vec<serde_json::Value>, readable: Option<f32>| {
        let id = format!("custom-{}", place.iter().map(|v| v.to_string().replace('"', "")).collect::<Vec<_>>().join("-"));
        let set = custom_put(cx, id.clone(), move |f, c: Color32| {
            let mut at = &mut *f;
            for key in &place {
                at = match key {
                    serde_json::Value::Number(n) => &mut at[n.as_u64().unwrap_or(0) as usize],
                    key => &mut at[key.as_str().unwrap_or("")],
                };
            }
            // Solid: a theme has no see-through colours.
            *at = crate::colorpick::hex(Color32::from_rgb(c.r(), c.g(), c.b())).into();
        });
        let under = match readable {
            Some(r) if r < 4.5 => small(format!("\u{26A0} {:.1}:1, hard to read", (r * 10.0).floor() / 10.0)).text_color(p.red),
            Some(r) => small(format!("{:.1}:1", (r * 10.0).floor() / 10.0)).text_color(p.weak),
            None => small(crate::colorpick::hex(c)).text_color(p.weak),
        };
        row()
            .gap(px(SPACE_L))
            .w(px(172.0))
            .child(colour_square(id, c, s, cx, set))
            .child(col().min_w_0().child(div().truncate().child(label.to_string())).child(under))
    };
    let look = |key: &str, label: &str| {
        let c = own.colour(key);
        let readable = match key {
            "text" | "weak" => Some(own.worst_contrast(c)),
            "accent" => Some(own.worst_contrast(c).min(contrast(own.on_accent(), c))),
            _ => None,
        };
        chip(label, c, vec![which.into(), key.into()], readable)
    };
    let group = |title: &str, chips: Vec<Div>| col().gap(px(SPACE_M)).child(small(title.to_uppercase()).text_color(p.weak)).child(div().flex().flex_wrap().gap_x(px(SPACE_XL)).gap_y(px(SPACE_L)).children(chips));
    let groups = col()
        .flex_1()
        .gap(px(18.0))
        .child(group(
            "Backgrounds",
            vec![look("panel", "Window"), look("bg", "Menu and title bar"), look("tile", "Cards"), look("window", "Menus and dialogs"), look("field", "Text boxes")],
        ))
        .child(group("Text", vec![look("text", "Text"), look("weak", "Small text")]))
        .child(group("Accent and buttons", vec![look("accent", "Accent"), look("button", "Buttons"), look("button_hover", "Hovered button")]))
        .child(group("Lines and states", vec![look("sep", "Lines"), look("edge", "Edges"), look("tile_hover", "Hovered card"), look("hover", "Chosen menu item")]))
        .child(group(
            "Menu icons, from top to bottom",
            (0..5).map(|n| chip(&format!("Icon {}", n + 1), own.icons[n * 4], vec![which.into(), "icons".into(), n.into()], Some(own.worst_contrast(own.icons[n * 4])))).collect(),
        ));
    let logos = {
        let chosen = draft.theme.logo_from().clone();
        let tile = |id: String, on: bool| div().id(SharedString::from(id)).p(px(5.0)).rounded(px(ROUND_LARGE)).border_1().border_color(if on { p.accent } else { Color32::TRANSPARENT }).bg(if on { p.hover } else { Color32::TRANSPARENT }).hover(move |d| d.bg(p.tile_hover)).cursor_pointer();
        let presets = themes().iter().enumerate().map(|(i, t)| {
            let set = custom_put(cx, "logo".into(), |f, id: String| {
                if let Some(f) = f.as_object_mut() {
                    f.remove("logo_picture");
                    f.insert("logo".into(), id.into());
                }
            });
            let id = t.id.clone();
            reach(tile(format!("logo-{}", t.id), chosen == LogoFrom::Theme(t.id.clone())).tip(t.name.clone()).child(logo(i, 26.0, window))).on_click(move |_, w, cx| set(id.clone(), w, cx))
        });
        // The picture is read and made square away from the window.
        let upload = App::on(cx, |_, _, cx| {
            ask(
                cx,
                || rfd::FileDialog::new().set_title("Choose your own logo").add_filter("Drawing or picture", &crate::sys::files::kinds(&["svg", "png", "jpg", "jpeg", "webp", "bmp"])).pick_file().map(|f| read_logo(&f)),
                |app, logo, cx| app.own_logo(logo, cx),
            )
        });
        let mine = matches!(chosen, LogoFrom::Picture(_)).then(|| {
            let picture = draft.picture.borrow_mut().get_or_insert_with(|| draft.theme.logo_picture(26.0, window)).clone();
            tile("logo-own".into(), true).tip("Your own logo").child(div().size(px(26.0)).child(gpui::img(picture).size_full()))
        });
        col()
            .gap(px(SPACE_M))
            .child(small("LOGO").text_color(p.weak))
            .child(div().flex().flex_wrap().gap(px(SPACE_XS)).items_center().children(presets).children(mine).child(div().ml(px(SPACE_M)).child(btn("Your own\u{2026}").tip("An SVG drawing or a picture (PNG, JPEG, WebP or BMP), made square").click(upload))))
    };
    let body = col()
        .gap(px(18.0))
        .child(
            row()
                .gap(px(SPACE_M))
                .child(field("custom-name", file["name"].as_str().unwrap_or_default().to_string(), custom_put(cx, "name".into(), |f, v: String| f["name"] = v.into())).hint("Name").width(200.0))
                .child(btn("Save and use").tip("Ctrl+S. Keeps it under its name in Custom themes, in place of one of the same name, and Sharecrab takes its colours.").click(App::on(cx, |app, _, cx| app.save_draft(cx))))
                .child(dropdown("custom-start", themes().iter().map(|t| t.name.clone()), None, {
                    let name = file["name"].as_str().unwrap_or_default().to_string();
                    custom_put(cx, "start".into(), move |f, i: usize| {
                        let only = f["only"].take();
                        *f = with_theme(i, |t| t.to_file(&name));
                        if !only.is_null() {
                            f["only"] = only;
                        }
                    })
                })
                .says("Start again from\u{2026}")
                .width(150.0))
                .child(dropdown("custom-looks", ["Dark and light", "Always dark", "Always light"], Some(draft.theme.only.map_or(0, |dark| if dark { 1 } else { 2 })), custom_put(cx, "looks".into(), set_looks)).width(130.0)),
        )
        .child(row().items_start().gap(px(SPACE_WIDE)).child(groups).child(theme_preview(own)))
        .child(logos)
        .child(theme_files(cx));
    card_below(
        "\u{E771}",
        "Custom theme",
        &format!("Your colours for the {which} look, in the preview only until you save. Ctrl+S saves and uses it, Ctrl+Z undoes, Ctrl+Y does again.{}", if draft.theme.only.is_none() { " Switch the look above for the other one." } else { "" }),
        body,
    )
}

/// An own logo from a drawing or picture file: a square PNG in base64.
pub(super) fn read_logo(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let drawing = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    std::fs::File::open(path)
        .and_then(|f| f.take(8 * 1024 * 1024 + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())
        .and_then(|n| if n > 8 * 1024 * 1024 { Err("A logo file is at most 8 MB.".to_string()) } else { crate::icons::own_logo(&bytes, drawing) })
}

/// A small window in the custom theme's colours: the menu, a card, text, buttons and a text box.
pub(super) fn theme_preview(c: Palette) -> Div {
    let item = |glyph: &str, name: &str, at: f32, chosen: bool| {
        let r = row().relative().gap(px(7.0)).h(px(PREVIEW_ROW_H)).px(px(SPACE_M)).rounded(px(ROUND_SMALL)).child(icon(glyph, 13.0, c.icon_at(at))).child(div().text_size(px(SMALL)).text_color(c.text).child(name.to_string()));
        if chosen { r.bg(c.hover).child(div().absolute().left_0().top(px(6.0)).w(px(3.0)).h(px(12.0)).rounded(px(ROUND_MARK)).bg(c.accent)) } else { r }
    };
    let menu = col().w(px(96.0)).h_full().flex_none().bg(c.bg).border_r_1().border_color(c.edge).p(px(SPACE_S)).gap(px(SPACE_XXS)).child(item("\u{E91B}", "Gallery", 0.0, false)).child(item("\u{E722}", "Capture", 0.33, true)).child(item("\u{E898}", "Upload", 0.66, false)).child(item("\u{E713}", "Settings", 1.0, false));
    let button = |label: &str, back: Color32, ink: Color32| div().px(px(SPACE_L)).h(px(PREVIEW_ROW_H)).flex().items_center().rounded(px(ROUND_SMALL)).bg(back).text_color(ink).text_size(px(SMALL)).child(label.to_string());
    let card = col()
        .gap(px(SPACE_XXS))
        .p(px(SPACE_M))
        .rounded(px(ROUND))
        .bg(c.tile)
        .child(div().text_size(px(SMALL)).text_color(c.text).child("A card"))
        .child(div().text_size(px(11.0)).text_color(c.weak).child("Small text under it"));
    let page = col()
        .flex_1()
        .h_full()
        .gap(px(SPACE_M))
        .p(px(SPACE_L))
        .bg(c.panel)
        .child(div().text_color(c.text).child("Settings"))
        .child(card)
        .child(div().h(px(PREVIEW_ROW_H)).px(px(SPACE_M)).flex().items_center().rounded(px(ROUND_SMALL)).bg(c.field).border_1().border_color(c.sep).text_size(px(SMALL)).text_color(c.weak).child("Text box"))
        .child(row().gap(px(SPACE_S)).child(button("Save", c.accent, c.on_accent())).child(button("Cancel", c.button, c.text)));
    col()
        .flex_none()
        .gap(px(SPACE_M))
        .child(small("PREVIEW").text_color(pal().weak))
        .child(row().items_start().w(px(260.0)).h(px(200.0)).bg(c.panel).rounded(px(ROUND_LARGE)).overflow_hidden().border_1().border_color(c.edge).child(menu).child(page))
}

/// Open, save and the guide for theme files.
pub(super) fn theme_files(cx: &Context<App>) -> Div {
    let open = App::on(cx, |_, _, cx| ask(cx, || rfd::FileDialog::new().set_title("Open a theme file").add_filter("Sharecrab theme", &crate::sys::files::kinds(&["json"])).pick_file().map(|f| read_file(&f, "theme")), |app, f, cx| app.open_theme(f, cx)));
    let save = App::on(cx, |app, _, cx| {
        let Some(theme) = app.theme_draft.as_ref().map(|d| &d.theme) else { return };
        write_file(cx, "theme", &theme.to_file(&theme.name));
    });
    let guide = |_: &mut Window, _: &mut Cx| tasks::open_url(&format!("{}/blob/main/docs/themes.md", env!("CARGO_PKG_REPOSITORY").trim_end_matches('/')));
    row()
        .gap(px(SPACE_M))
        .pt(px(SPACE_XL))
        .border_t_1()
        .border_color(pal().sep)
        .child(weak("Share it as a file:"))
        .child(btn("Save as a theme file\u{2026}").click(save))
        .child(btn("Open a theme file\u{2026}").click(open))
        .child(btn("Theme guide").tip("How to make a theme and share it, on GitHub").click(guide))
}

impl App {
    pub(super) fn draft_change(&mut self, what: &str, f: impl FnOnce(&mut serde_json::Value)) {
        if let Some(d) = self.theme_draft.as_mut() {
            d.change(what, f, std::time::Instant::now());
        }
    }

    pub(super) fn draft_step(&mut self, back: bool) {
        if let Some(d) = self.theme_draft.as_mut() {
            d.step(back);
        }
    }

    /// Ctrl+S, Ctrl+Z and Ctrl+Y (or Ctrl+Shift+Z) while a custom theme is made on the Look page.
    /// Undo and redo are the text box's own while one has the keys.
    pub(in crate::ui) fn theme_key(&mut self, e: &gpui::KeyDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke;
        let look = self.page == Page::AppSettings && SETTINGS.get(self.settings_index()).is_some_and(|c| c.show == Part::General(1));
        if self.theme_draft.is_none() || !look || self.dialog_open() || !k.modifiers.control || k.modifiers.alt || e.is_held {
            return false;
        }
        match k.key.as_str() {
            "s" => self.save_draft(cx),
            "z" if !in_text(window) => self.draft_step(!k.modifiers.shift),
            "y" if !in_text(window) => self.draft_step(false),
            _ => return false,
        }
        true
    }

    /// The custom theme being made, when it was changed or is the one in use, and isn't in the list
    /// as it is, is kept there before something else opens, so it isn't lost. Whether that could be done.
    pub(super) fn keep_draft(&mut self, cx: &mut Context<Self>) -> bool {
        let s = self.shared.settings();
        let in_use = |d: &ThemeDraft| custom_file(&s).is_some_and(|f| Theme::as_saved(&f) == d.saved());
        // (After a change, the look it doesn't use counts too.)
        let kept = |d: &ThemeDraft| match d.undo.is_empty() {
            true => !in_use(d) || is_saved(&s, &d.saved()),
            false => s.saved_themes.iter().any(|t| serde_json::from_str(t).is_ok_and(|t: serde_json::Value| t == d.file)),
        };
        match &self.theme_draft {
            Some(d) if !kept(d) => {
                // (Nobody was asked, so another one of this name stays beside it.)
                let (name, in_use) = (new_name(&s.saved_themes, &file_name(&d.file)), in_use(d));
                let before = self.theme_draft.as_mut().map(|d| std::mem::replace(&mut d.file["name"], name.into()));
                let stored = self.store_draft(cx);
                if let (Some(d), Some(before), false) = (self.theme_draft.as_mut(), before, stored) {
                    d.file["name"] = before;
                }
                if let Some(d) = self.theme_draft.as_ref().filter(|_| stored && in_use) {
                    let file = d.file.to_string();
                    self.edit(cx, |s| s.custom_theme = file);
                }
                stored
            }
            _ => true,
        }
    }

    /// What was changed is only here. False: the list has no room for it.
    pub(in crate::ui) fn keep_changes(&mut self, cx: &mut Context<Self>) -> bool {
        !self.theme_draft.as_ref().is_some_and(|d| !d.undo.is_empty()) || self.keep_draft(cx)
    }

    /// The same on the way out, where nobody sees a message any more.
    pub(in crate::ui) fn keep_last_changes(&mut self, cx: &mut Context<Self>) {
        if !self.keep_changes(cx) {
            self.say_at_next_start(format!("The changes to your custom theme weren't kept: {}", list_is_full()), cx);
        }
    }

    /// Ctrl+S: the custom theme being made is kept in the list and used.
    pub(super) fn save_draft(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.theme_draft.as_ref().map(|d| d.file.to_string()) else { return };
        if self.store_draft(cx) {
            self.edit(cx, |s| {
                s.custom_theme = file;
                s.colour_theme = CUSTOM.into();
            });
            let name = self.theme_draft.as_ref().map(|d| file_name(&d.file)).unwrap_or_default();
            self.toast(format!("\u{201C}{name}\u{201D} is saved, and Sharecrab uses it now."), false);
        }
    }

    /// The custom theme being made into the list of custom themes, in place of one of the same name.
    /// Whether it is kept.
    pub(super) fn store_draft(&mut self, cx: &mut Context<Self>) -> bool {
        let s = self.shared.settings();
        let Some(file) = self.theme_draft.as_ref().map(|d| d.file.clone()) else { return false };
        let mut kept = s.saved_themes.clone();
        if !keep_file(&mut kept, &file) {
            self.toast(list_is_full(), true);
            return false;
        }
        self.edit(cx, |s| s.saved_themes = kept);
        true
    }

    /// A theme file becomes the custom theme, when it can be read.
    pub(super) fn open_theme(&mut self, file: Result<serde_json::Value, String>, cx: &mut Context<Self>) {
        let theme = file.and_then(|f| Theme::parse(&f, true));
        match theme {
            Ok(theme) => {
                let file = theme.to_file(&theme.name);
                // Opened into the one being made (Ctrl+Z goes back), else as a new one.
                match self.theme_draft {
                    Some(_) => self.draft_change("open", |f| *f = file),
                    None => self.theme_draft = ThemeDraft::new(file),
                }
                self.toast(format!("\u{201C}{}\u{201D} is open in the custom theme. Save it to use it.", theme.name), false);
            }
            Err(e) => self.toast(format!("Couldn't open the theme file. {e}"), true),
        }
        cx.notify();
    }

    /// An own logo (from `read_logo`) in the custom theme.
    pub(super) fn own_logo(&mut self, logo: Result<String, String>, cx: &mut Context<Self>) {
        match logo {
            Ok(data) => {
                self.draft_change("logo", |file| {
                    if let Some(f) = file.as_object_mut() {
                        f.remove("logo");
                        f.insert("logo_picture".into(), data.into());
                    }
                });
                cx.notify();
            }
            Err(e) => self.toast(format!("Couldn't use the logo. {e}"), true),
        }
    }
}

/// Somebody's theme that has the name of a kept one is put beside it when another opens.
#[cfg(target_os = "linux")]
#[test]
fn a_kept_theme_stays_when_another_has_its_name() {
    if crate::oldfiles::in_a_folder_of_its_own("ui::pages::themes::a_kept_theme_stays_when_another_has_its_name").is_none() {
        return;
    }
    crate::ui::ways_out::in_a_window(|app, cx| {
        let own = with_theme(0, |t| t.to_file("B"));
        let mut theirs = own.clone();
        theirs["dark"]["accent"] = "#112233".into();
        app.edit(cx, |s| s.saved_themes = vec![own.to_string()]);
        app.theme_draft = ThemeDraft::new(with_theme(0, |t| t.to_file("A")));
        app.open_theme(Ok(theirs), cx);
        assert!(app.keep_draft(cx));
        let kept = app.shared.settings().saved_themes.clone();
        assert_eq!((kept.len(), &kept[0]), (2, &own.to_string()));
    });
}
