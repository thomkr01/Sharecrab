//! "Pick from gallery": the gallery in place of a tool's page, with only the files the tool can
//! take.

use super::*;
use std::collections::HashSet;
use std::rc::Rc;

/// The picker while it's open.
pub struct Picking {
    /// The tool it was opened for (another tool chosen meanwhile closes it).
    pub tool: crate::toolpage::Tool,
    pub filter: String,
    /// Picked with Ctrl+click so far.
    pub chosen: Vec<PathBuf>,
    pub shown: Option<Shown>,
}

/// What the tool can take, and what that was made from: with many captures it takes too long for each draw.
pub struct Shown {
    found: Rc<Vec<usize>>,
    gone: Rc<HashSet<String>>,
    choices: Rc<Vec<usize>>,
}

impl Shown {
    /// `found` is a new one after each change of the history or the search, and `gone` after each look at the files.
    fn follow(this: &mut Option<Shown>, found: Rc<Vec<usize>>, gone: &Rc<HashSet<String>>, items: &[Item], takes: &[&str]) -> Rc<Vec<usize>> {
        match this {
            Some(s) if Rc::ptr_eq(&s.found, &found) && Rc::ptr_eq(&s.gone, gone) => s.choices.clone(),
            _ => {
                let choices = Rc::new(choices(&found, items, takes, gone));
                *this = Some(Shown { found, gone: gone.clone(), choices: choices.clone() });
                choices
            }
        }
    }
}

/// The gallery's items that can be taken, in the order the search gave them, each file once.
/// `takes` holds the endings; none means every file.
fn choices(found: &[usize], items: &[Item], takes: &[&str], gone: &HashSet<String>) -> Vec<usize> {
    let mut seen = HashSet::new();
    found
        .iter()
        .copied()
        .filter(|i| {
            let Some(it) = items.get(*i) else { return false };
            let ending = Path::new(&it.path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            (takes.is_empty() || takes.contains(&ending.as_str())) && !gone.contains(&it.path) && seen.insert(crate::os::files::one_name(Path::new(&it.path)))
        })
        .collect()
}

/// What a click on a file does: the files to go back with, or none while more are being picked.
fn clicked(chosen: &mut Vec<PathBuf>, path: PathBuf, one: bool, ctrl: bool) -> Option<Vec<PathBuf>> {
    if one || (!ctrl && chosen.is_empty()) {
        return Some(vec![path]);
    }
    match chosen.iter().position(|p| *p == path) {
        Some(at) => drop(chosen.remove(at)),
        None => chosen.push(path),
    }
    None
}

impl App {
    /// Is the picker up (on the tools page, for the tool it was opened for)?
    pub(super) fn picking_files(&self) -> bool {
        self.page == Page::Tools && self.tool_page.picking.as_ref().is_some_and(|p| p.tool == self.tool_page.tool)
    }

    fn picked(&mut self, files: Vec<PathBuf>) {
        self.tool_page.picking = None;
        self.tool_page.set_files(files);
    }

    fn pick_clicked(&mut self, path: PathBuf, ctrl: bool) {
        let one = self.tool_page.tool.one_file();
        let Some(picking) = &mut self.tool_page.picking else { return };
        if let Some(files) = clicked(&mut picking.chosen, path, one, ctrl) {
            self.picked(files);
        }
    }

    pub(super) fn pick_view(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tool = self.tool_page.tool;
        let (filter, chosen) = self.tool_page.picking.as_ref().map(|k| (k.filter.clone(), k.chosen.clone())).unwrap_or_default();
        let found = self.found_for(&filter, cx);
        // (For another tool there is another `Picking`.)
        let mut shown = self.tool_page.picking.as_mut().and_then(|k| k.shown.take());
        let found = Shown::follow(&mut shown, found, &self.gone, &self.items, tool.takes());
        if let Some(k) = &mut self.tool_page.picking {
            k.shown = shown;
        }
        self.thumbs.sharp = s.sharp_gallery;
        let one = tool.one_file();
        let cancel = App::on(cx, |app, _, _| app.tool_page.picking = None);
        let cancel = bar_button("cancel-pick", "\u{E711}", "Cancel".into()).on_click(move |_, w, cx| cancel(w, cx)).tip("Back without choosing (Esc)");
        let use_these = (!chosen.is_empty()).then(|| {
            let files = chosen.clone();
            btn(format!("Use these ({})", chosen.len())).id("use-picked").main().click(App::on(cx, move |app, _, _| app.picked(files.clone())))
        });
        let right = use_these.map(IntoElement::into_any_element).into_iter().chain([cancel.into_any_element()]).collect();
        let bar = page_bar("\u{EB9F}", format!("Pick {}", tool.takes_name()), right);
        let how = if one { "Click one to use it." } else { "Click one to use it, Ctrl+click to pick several." };
        let order = if filter.trim().is_empty() { ", newest first" } else { "" };
        let count = format!("{} file{}{order}. {how}", found.len(), s_of(found.len()));
        let search = search_field("pick-filter", &filter, "Search names, text and dates", Some(260.0), App::with(cx, |app, t, _, _| {
            if let Some(k) = &mut app.tool_page.picking {
                k.filter = t;
            }
        }));
        let top = wrap().flex_none().mb(px(SPACE_S)).child(search).child(weak(count));
        let page = under_bar(bar).child(top);
        if found.is_empty() {
            let why = if filter.trim().is_empty() { "Nothing in the gallery that this tool can use." } else { "Nothing matches the search." };
            return page.child(weak(why)).into_any_element();
        }
        // As wide as the gallery's tiles come out.
        let room = f32::from(window.viewport_size().width) - self.beside_page(window) - 24.0;
        let (w, h, cols) = home::grid(room);
        let count = found.len().div_ceil(cols);
        let rows = cx.processor(move |app, rows: std::ops::Range<usize>, window, cx| {
            rows.map(|r| {
                let tiles: Vec<_> = found.iter().skip(r * cols).take(cols).filter_map(|i| app.items.get(*i).cloned()).collect();
                div().flex().gap(px(TILE_GAP)).h(px(h + TILE_GAP)).children(tiles.into_iter().map(|it| {
                    let path = PathBuf::from(&it.path);
                    let picked = app.tool_page.picking.as_ref().is_some_and(|k| k.chosen.contains(&path));
                    let face = app.tile_face(&it, w, h, picked, window);
                    let click = cx.listener(move |app, e: &gpui::ClickEvent, _, cx| {
                        app.pick_clicked(path.clone(), e.modifiers().control);
                        cx.notify();
                    });
                    div().id(("pick", it.id)).flex_none().cursor_pointer().child(face).on_click(click)
                }))
            })
            .collect()
        });
        let list = gpui::uniform_list("picks", count, rows).size_full();
        page.child(div().relative().flex_1().min_h_0().w_full().child(list)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64, path: &str) -> Item {
        Item { id, kind: Kind::File, path: path.into(), time: String::new(), unix: 0, url: String::new(), source: String::new(), width: 0, height: 0, bytes: 0, uploads: Vec::new(), window: String::new(), more: Default::default() }
    }

    #[test]
    fn only_what_the_tool_takes_each_once() {
        let items = [item(1, r"C:\a.mp4"), item(2, r"C:\b.png"), item(3, r"C:\A.MP4"), item(4, r"C:\gone.mp4"), item(5, r"C:\c.WebM")];
        let gone = HashSet::from([r"C:\gone.mp4".to_string()]);
        let found = [4, 3, 2, 1, 0];
        // (On Linux A.MP4 is another file than a.mp4.)
        let one = cfg!(windows);
        assert_eq!(choices(&found, &items, &["mp4", "webm"], &gone), if one { &[4, 2][..] } else { &[4, 2, 0] });
        assert_eq!(choices(&found, &items, &[], &gone), if one { &[4, 2, 1][..] } else { &[4, 2, 1, 0] });
        let twice = [item(1, "/a.mp4"), item(2, "/a.mp4")];
        assert_eq!(choices(&[1, 0], &twice, &[], &gone), [1]);
        assert_eq!(choices(&[9], &items, &[], &gone), [0usize; 0]);
    }

    #[test]
    fn made_again_when_something_changed() {
        let items = [item(1, "/a.mp4"), item(2, "/b.png"), item(3, "/c.mp4")];
        let (all, none) = (Rc::new(vec![0, 1, 2]), Rc::new(HashSet::new()));
        let mut shown = None;
        let first = Shown::follow(&mut shown, all.clone(), &none, &items, &["mp4"]);
        assert_eq!(*first, [0, 2]);
        assert!(Rc::ptr_eq(&first, &Shown::follow(&mut shown, all.clone(), &none, &items, &["mp4"])));
        let gone = Rc::new(HashSet::from(["/a.mp4".to_string()]));
        assert_eq!(*Shown::follow(&mut shown, all, &gone, &items, &["mp4"]), [2]);
        assert_eq!(*Shown::follow(&mut shown, Rc::new(vec![0]), &none, &items, &["mp4"]), [0]);
    }

    #[test]
    fn a_click_takes_one_and_ctrl_picks_several() {
        let (a, b) = (PathBuf::from("a"), PathBuf::from("b"));
        let mut chosen = Vec::new();
        assert_eq!(clicked(&mut chosen, a.clone(), false, false), Some(vec![a.clone()]));
        assert_eq!(clicked(&mut chosen, a.clone(), true, true), Some(vec![a.clone()]), "a tool for one file");
        assert_eq!(clicked(&mut chosen, a.clone(), false, true), None);
        assert_eq!(clicked(&mut chosen, b.clone(), false, false), None, "while picking, a click adds too");
        assert_eq!(chosen, [a.clone(), b.clone()]);
        assert_eq!(clicked(&mut chosen, a, false, true), None);
        assert_eq!(chosen, [b]);
    }
}
