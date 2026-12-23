//! The history list.

use super::*;

/// The history's columns (the link gets the rest), and how narrow it gets before it scrolls sideways.
/// Linux has wider fonts, and they aren't all known.
pub(super) const HISTORY_COLS: [f32; 4] = [if cfg!(windows) { 135.0 } else { 160.0 }, 288.0, 45.0, 70.0];

pub(super) const HISTORY_LEAST: f32 = 840.0;

/// A row's height, and the small picture in it.
pub(super) const HISTORY_ROW: f32 = 38.0;

pub(super) const HISTORY_PICTURE: (f32, f32) = (48.0, 30.0);

/// A row of the history, every other one a shade lighter.
pub(super) fn history_row(n: usize, cells: [AnyElement; 5]) -> Stateful<Div> {
    let shade = Color32::from_rgba_unmultiplied(255, 255, 255, if n % 2 == 1 { 5 } else { 0 });
    div().id(n).flex().items_center().w_full().h(px(HISTORY_ROW)).px(px(SPACE_XL)).gap(px(SPACE_L)).bg(shade).whitespace_nowrap().children(cells.into_iter().enumerate().map(|(i, c)| {
        let d = div().child(c);
        match HISTORY_COLS.get(i) {
            Some(w) => d.flex_none().w(px(*w)),
            None => d.flex_1().min_w_0(),
        }
    }))
}

/// The last folders of a file without the repeated "Screenshots", e.g. "Sharecrab › 2026-11" or
/// "From ShareX › 2026-11".
pub(super) fn folder_words(path: &str) -> String {
    let Some(dir) = Path::new(path).parent() else { return "folder".into() };
    let mut parts: Vec<String> = dir
        .components()
        .rev()
        .map(|c| c.as_os_str().to_string_lossy().trim_end_matches('\\').to_string())
        .filter(|c| !c.eq_ignore_ascii_case("Screenshots"))
        .take(2)
        .collect();
    parts.reverse();
    if parts.is_empty() { "folder".into() } else { parts.join(" › ") }
}

impl App {
    // ------------------------------------------------------------- history

    pub(in crate::ui) fn history_page(&mut self, _s: &Settings, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let found = self.found(cx);
        let items = self.counted(found.len());
        let count = found.len() + 1;
        let rows = cx.processor(move |app, rows: std::ops::Range<usize>, window: &mut Window, cx| {
            rows.map(|n| match n.checked_sub(1) {
                None => history_row(n, ["When", "Name", "Kind", "Size", "Link"].map(|t| strong(t).into_any_element())).border_b_1().border_color(pal().sep),
                Some(i) => match found.get(i).and_then(|i| app.items.get(*i)).cloned() {
                    Some(it) => app.history_item(n, it, window.scale_factor(), cx),
                    None => div().id(n),
                },
            })
            .collect()
        });
        let list = gpui::uniform_list("history", count, rows).track_scroll(&self.seen.history).size_full();
        let at = self.seen.history.0.borrow().base_handle.clone();
        // Sideways too in a narrow window.
        let mut sideways = div().id("sideways").size_full().overflow_x_scroll().child(div().h_full().w_full().min_w(px(HISTORY_LEAST)).child(list));
        sideways.style().restrict_scroll_to_axis = Some(true);
        let table = card_box().mb_0().px(px(0.0)).py(px(0.0)).flex_1().min_h_0().overflow_hidden().child(sideways).child(scrollbar("history-bar", &at));
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .gap(px(SPACE_M))
            .pr(px(SPACE_M))
            .pb(px(SPACE_M))
            .child(row().flex_none().gap(px(SPACE_XL)).child(self.search_box(260.0, cx)).child(small(format!("{items}, newest first. Double-click a name to open it."))))
            .child(table)
            .into_any_element()
    }

    pub(super) fn history_item(&mut self, n: usize, it: Item, scale: f32, cx: &Context<Self>) -> Stateful<Div> {
        let path = it.path.clone();
        let (open, shown) = (path.clone(), path.clone());
        let there = !self.gone.contains(&it.path);
        // (A file that's gone has no picture to make.)
        let file = if there { Path::new(&path) } else { Path::new("") };
        let glyph = match it.kind {
            Kind::Image | Kind::Gif => "\u{E91B}",
            Kind::Video => "\u{E714}",
            Kind::File => "\u{E7C3}",
        };
        let picture = preview(&mut self.thumbs, file, HISTORY_PICTURE.0, HISTORY_PICTURE.1, scale, glyph);
        let words = div().id("name").flex_1().min_w_0().truncate().child(it.file_name()).on_click(move |e, _, _| {
            if e.click_count() == 2 {
                tasks::open_path(Path::new(&open));
            }
        });
        let name = row().w_full().gap(px(SPACE_L)).child(picture).child(words).id("named");
        // Where the picture is kept: its online link, or its folder on this PC.
        let place = if !it.url.is_empty() {
            hyperlink(&format!("🌐 {}", short_link(&it.url)), &it.url).tip(it.url.clone()).into_any_element()
        } else if there {
            let tip = format!("{path}\nClick to show it in its folder");
            link("folder", &format!("📁 {}", folder_words(&path)), move |_, _| tasks::show_in_folder(Path::new(&shown))).tip(tip).into_any_element()
        } else {
            weak("file moved or deleted").into_any_element()
        };
        let (when, kind, size) = (text(it.time.clone()), text(format!("{:?}", it.kind)), text(human_size(it.bytes)));
        let name = self.with_menu("menu", name, path, it, cx).full();
        history_row(n, [when.into_any_element(), name.into_any_element(), kind.into_any_element(), size.into_any_element(), place])
    }
}
