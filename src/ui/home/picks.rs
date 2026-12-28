//! Several captures selected at once, in the gallery and the history: with Ctrl, Shift, Ctrl+A or a frame
//! drawn around them, and what is done with all of them.

use super::*;
use gpui::{Modifiers, ScrollHandle};
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

/// The captures that are selected.
#[derive(Default)]
pub(in crate::ui) struct Picks {
    ids: HashSet<u64>,
    /// Chosen with Ctrl, Shift, Ctrl+A or a frame, not by a plain click: what can be done with them is shown.
    marked: bool,
    /// Where a selection with Shift begins.
    from: Option<u64>,
    /// The page they are on, and what it showed.
    shown: Option<(Page, Rc<Vec<usize>>)>,
    /// The files of the selected ones that are there, as shown.
    files: Rc<Vec<PathBuf>>,
    /// The files that were gone by then.
    gone: Rc<HashSet<String>>,
    frame: Option<Frame>,
}

/// A frame that is being drawn.
struct Frame {
    /// Where it began, from the top of the whole list, and where the pointer is in the window.
    from: Pos2,
    now: Pos2,
    /// What stays selected beside it.
    before: HashSet<u64>,
    /// The pointer went far enough for it to be one.
    moved: bool,
    over: Option<(Range<usize>, Range<usize>)>,
    /// The list moves on, as the pointer is over or under it.
    rolls: bool,
}

/// How captures lie in a list: so many side by side, each `size` large and `gap` from the next, below `head`.
#[derive(Clone, Copy)]
pub(in crate::ui) struct Laid {
    pub size: (f32, f32),
    pub gap: f32,
    pub cols: usize,
    pub head: f32,
}

impl Laid {
    /// The columns and rows that this part of the list touches.
    fn touched(&self, r: Rect) -> (Range<usize>, Range<usize>) {
        let along = |from: f32, to: f32, size: f32, most: usize| {
            let step = size + self.gap;
            let first = ((from - size) / step).floor() + 1.0;
            let end = (to / step).floor() + 1.0;
            let first = first.max(0.0) as usize;
            first..(end.max(0.0) as usize).min(most).max(first)
        };
        (along(r.min.x, r.max.x, self.size.0, self.cols), along(r.min.y - self.head, r.max.y - self.head, self.size.1, usize::MAX))
    }

    fn places(&self, (cols, rows): &(Range<usize>, Range<usize>), count: usize) -> impl Iterator<Item = usize> {
        let (cols, wide) = (cols.clone(), self.cols);
        (rows.start..rows.end.min(count.div_ceil(wide))).flat_map(move |r| cols.clone().map(move |c| r * wide + c)).filter(move |n| *n < count)
    }

    /// Whether one lies here.
    fn at(&self, p: Pos2, count: usize) -> bool {
        self.places(&self.touched(Rect::from_two_pos(p, p)), count).next().is_some()
    }
}

/// The ids of what is shown.
fn ids_of<'a>(shown: &'a [usize], items: &'a [Item]) -> impl Iterator<Item = u64> + 'a {
    shown.iter().filter_map(|n| items.get(*n)).map(|i| i.id)
}

impl Picks {
    pub(in crate::ui) fn has(&self, id: u64) -> bool {
        self.ids.contains(&id)
    }

    /// Whether what is done with one that is selected is done with all of them.
    pub(super) fn marked(&self) -> bool {
        self.marked
    }

    pub(super) fn clear(&mut self) {
        *self = Picks { shown: self.shown.take(), gone: self.gone.clone(), ..Default::default() };
    }

    /// Only this one, as after a plain click.
    pub(super) fn one(&mut self, id: u64) {
        self.clear();
        self.from = Some(id);
        self.ids.insert(id);
    }

    /// The next selection with Shift begins here.
    fn begin_at(&mut self, id: u64) {
        self.clear();
        self.from = Some(id);
    }

    fn set(&mut self, ids: HashSet<u64>, items: &[Item], gone: &HashSet<String>) {
        self.marked = !ids.is_empty();
        self.ids = ids;
        self.list_files(items, gone);
    }

    fn list_files(&mut self, items: &[Item], gone: &HashSet<String>) {
        let mut seen = HashSet::new();
        let shown = self.shown.iter().flat_map(|(_, shown)| shown.iter()).filter_map(|n| items.get(*n));
        let files = shown.filter(|i| self.ids.contains(&i.id) && !gone.contains(&i.path) && seen.insert(crate::os::files::one_name(Path::new(&i.path)))).map(|i| PathBuf::from(&i.path));
        self.files = Rc::new(if self.marked { files.collect() } else { Vec::new() });
    }

    /// The page shows these now. What isn't shown isn't selected.
    fn follow(&mut self, page: Page, found: &Rc<Vec<usize>>, items: &[Item], gone: &Rc<HashSet<String>>) {
        match &self.shown {
            Some((p, before)) if *p == page && Rc::ptr_eq(before, found) && Rc::ptr_eq(&self.gone, gone) => return,
            Some((p, _)) if *p != page => self.clear(),
            _ => {}
        }
        self.shown = Some((page, found.clone()));
        self.gone = gone.clone();
        if !self.ids.is_empty() {
            self.ids = ids_of(found, items).filter(|id| self.ids.contains(id)).collect();
            self.marked &= !self.ids.is_empty();
            self.list_files(items, gone);
        }
    }

    /// A click with Ctrl or Shift on one of those shown.
    fn clicked(&mut self, id: u64, keys: Modifiers, items: &[Item], gone: &HashSet<String>) {
        let Some((_, shown)) = self.shown.clone() else { return };
        let place = |id: u64| ids_of(&shown, items).position(|i| i == id);
        let Some(to) = place(id) else { return };
        let mut ids = std::mem::take(&mut self.ids);
        if keys.shift {
            let from = self.from.and_then(place).unwrap_or(to);
            if !keys.control {
                ids.clear();
            }
            ids.extend(ids_of(&shown, items).skip(from.min(to)).take(from.abs_diff(to) + 1));
            self.from.get_or_insert(id);
        } else {
            if !ids.remove(&id) {
                ids.insert(id);
            }
            self.from = Some(id);
        }
        self.set(ids, items, gone);
    }
}

/// Whether a click with these keys selects instead of opening.
pub(super) fn selects(keys: Modifiers) -> bool {
    keys.control || keys.shift
}

/// Behind a selected row and in the frame. (Links stay readable on it.)
pub(super) fn picked_tint() -> Color32 {
    pal().accent.gamma_multiply(0.15)
}

/// So far the pointer goes until a press is a drag.
const DRAG: f32 = 6.0;

impl App {
    /// Told what a page shows, before it's drawn.
    pub(super) fn follow_picks(&mut self, found: &Rc<Vec<usize>>) {
        self.picks.follow(self.page, found, &self.items, &self.gone);
    }

    /// A click on a capture. True: Ctrl or Shift was held, and it's done.
    pub(super) fn pick_with(&mut self, id: u64, keys: Modifiers) -> bool {
        let with = selects(keys);
        if with {
            self.picks.clicked(id, keys, &self.items, &self.gone);
        }
        with
    }

    /// A click on a row of the history. (One that ends a frame isn't one.)
    pub(super) fn row_clicked(&mut self, id: u64, keys: Modifiers) {
        if !self.picks.frame.as_ref().is_some_and(|f| f.moved) && !self.pick_with(id, keys) {
            self.picks.begin_at(id);
        }
    }

    /// Whether a click on a link in a row opens it: not when it selects, and not when it ends a frame.
    pub(super) fn is_plain_click(&self, window: &Window) -> bool {
        !selects(window.modifiers()) && !self.picks.frame.as_ref().is_some_and(|f| f.moved)
    }

    /// Before the menu of this one opens: it's about all that are selected, when this is one of them.
    pub(super) fn pick_for_menu(&mut self, id: u64) {
        if !(self.picks.marked && self.picks.has(id)) {
            self.picks.one(id);
        }
    }

    /// The files that go along when this one is dragged out.
    pub(super) fn dragged_with(&self, it: &Item) -> Rc<Vec<PathBuf>> {
        if self.picks.marked && self.picks.has(it.id) { self.picks.files.clone() } else { Rc::new(vec![PathBuf::from(&it.path)]) }
    }

    /// The selected ones, in the order they are shown.
    fn picked_items(&self) -> Vec<Item> {
        let shown = self.picks.shown.iter().flat_map(|(_, shown)| shown.iter());
        shown.filter_map(|n| self.items.get(*n)).filter(|i| self.picks.has(i.id)).cloned().collect()
    }

    /// Those whose files are there, each file once.
    fn picked_files(&self) -> Vec<Item> {
        let mut seen = HashSet::new();
        self.picked_items().into_iter().filter(|i| !self.gone.contains(&i.path) && seen.insert(crate::os::files::one_name(Path::new(&i.path)))).collect()
    }

    // ------------------------------------------------------------- what is done with them

    fn copy_picked(&mut self, cx: &mut Context<Self>) {
        let files = match self.picked_files().as_slice() {
            [] => return,
            // (A picture can be pasted into more than a folder or a chat.)
            [one] if one.kind == Kind::Image => return self.copy_picture(Path::new(&one.path), cx),
            all => all.iter().map(|i| PathBuf::from(&i.path)).collect::<Vec<_>>(),
        };
        let n = files.len();
        let copy = move || Some(tasks::copy_files(&files.iter().map(PathBuf::as_path).collect::<Vec<_>>()));
        in_background(cx, copy, move |app, copied, _| app.toast(if copied { format!("{n} file{} copied", s_of(n)) } else { "Couldn't copy to the clipboard.".into() }, !copied));
    }

    /// Several are asked about first: all of them would be online.
    fn upload_picked(&mut self) {
        let files = self.picked_files();
        match files.as_slice() {
            [] => {}
            [one] => tasks::start_upload(self.shared.clone(), one.clone()),
            _ => self.before_view.push_back(BeforeView { items: files, delete: false, by_itself: false }),
        }
    }

    fn delete_picked(&mut self) {
        let files = self.picked_files();
        if !files.is_empty() {
            self.deleting = Some((Gone::File, files));
        }
    }

    fn remove_picked(&mut self, cx: &mut Context<Self>) {
        let all = self.picked_items();
        self.remove_asked(all, cx);
    }

    /// The menu of several.
    pub(super) fn picked_menu(&self, cx: &Context<Self>) -> Vec<Mi> {
        let (there, n) = (!self.picks.files.is_empty(), self.picks.ids.len());
        vec![
            Mi::Any(weak(format!("{n} selected")).into_any_element()),
            line(cx, "Copy", |app, cx| app.copy_picked(cx)).enabled(there),
            line(cx, "Upload", |app, _| app.upload_picked()).enabled(there),
            Mi::Line,
            line(cx, "Remove from history", |app, cx| app.remove_picked(cx)),
            line(cx, delete_label(self.picks.files.len()), |app, _| app.delete_picked()).enabled(there),
        ]
    }

    /// What stands beside the search box: `says`, or what can be done with those that are selected. `room`: how
    /// wide that is.
    pub(super) fn beside_search(&self, says: Div, room: f32, cx: &Context<Self>) -> AnyElement {
        if !self.picks.marked {
            return says.into_any_element();
        }
        let files = self.picks.files.len();
        let does = |id: &'static str, sign: &str, label: &'static str, on: bool, f: fn(&mut App, &mut Context<App>)| {
            let b = if room < NAMED_FROM { btn(sign.to_string()).tip(label) } else { btn(format!("{sign} {label}")) };
            b.id(id).enabled(on).click(App::on(cx, move |app, _, cx| f(app, cx)))
        };
        row()
            .flex_none()
            .child(strong(format!("{} selected", self.picks.ids.len())).flex_none().whitespace_nowrap().mr(px(SPACE_S)))
            .child(does("copy-picked", "\u{E8C8}", "Copy", files > 0, |app, cx| app.copy_picked(cx)))
            .child(does("upload-picked", "\u{E898}", "Upload", files > 0, |app, _| app.upload_picked()))
            .child(does("remove-picked", "\u{E711}", "Remove from history", true, |app, cx| app.remove_picked(cx)))
            .child(does("delete-picked", "\u{E74D}", delete_label(files), files > 0, |app, _| app.delete_picked()))
            .into_any_element()
    }

    /// The keys of the gallery and the history, while no text box has them. Whether one was taken.
    pub(in crate::ui) fn picks_key(&mut self, e: &gpui::KeyDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        if !matches!(self.page, Page::Home | Page::History) || self.dialog_open() || in_text(window) || e.is_held {
            return false;
        }
        let (k, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        // (In the gallery a plain click shows which one it is, in the history it doesn't.)
        let some = self.picks.marked || self.page == Page::Home && !self.picks.ids.is_empty();
        match k {
            "a" | "c" | "z" if m.control && !m.alt && !m.shift => match k {
                "a" => {
                    let Some((_, shown)) = self.picks.shown.clone() else { return false };
                    self.picks.set(ids_of(&shown, &self.items).collect(), &self.items, &self.gone);
                }
                "z" => return self.undo_removal(cx),
                _ if some => self.copy_picked(cx),
                _ => return false,
            },
            "delete" if some && !m.modified() => self.delete_picked(),
            "escape" if self.picks.marked && !m.modified() => self.picks.clear(),
            _ => return false,
        }
        true
    }

    // ------------------------------------------------------------- the frame

    /// Puts what takes the frame under a list, and the frame over it.
    pub(super) fn framed(&mut self, list: impl IntoElement, laid: Laid, count: usize, scroll: &ScrollHandle, cx: &mut Context<Self>) -> Div {
        self.stretch(laid, scroll, cx);
        let (this, h) = (cx.weak_entity(), scroll.clone());
        let takes = pad(
            "frame",
            |_, _, _| {},
            move |t, _, cx| {
                if t.press != Press::Over && t.button == MouseButton::Left {
                    let _ = this.update(cx, |app, cx| app.frame_touched(t, laid, count, &h, cx));
                }
            },
        );
        let frame = self.picks.frame.as_ref().filter(|f| f.moved).map(|f| (f.from, f.now));
        let h = scroll.clone();
        let shown = gpui::canvas(|_, _, _| {}, move |b, _, window, cx| {
            if let Some((from, now)) = frame {
                let all = Rect::from(b);
                let r = Rect::from_two_pos(in_window(from, &h), now);
                Brush { window, cx }.clip(all, |b| b.rect(r, 0.0, picked_tint(), 1.0, pal().accent));
            }
        });
        let whole = || div().absolute().inset_0();
        div().relative().flex_1().min_h_0().w_full().child(whole().child(takes)).child(list).child(whole().child(shown.size_full()))
    }

    fn frame_touched(&mut self, t: Touch, laid: Laid, count: usize, scroll: &ScrollHandle, cx: &mut Context<Self>) {
        let at = in_list(t.at, scroll);
        match t.press {
            Press::Down => {
                let on_bar = t.at.x > t.rect.right() - SCROLL_BAR_ROOM;
                // (In the gallery a capture is dragged out of the window.)
                let on_tile = self.page == Page::Home && laid.at(at, count);
                if !on_bar && !on_tile {
                    let before = if selects(t.mods) { self.picks.ids.clone() } else { HashSet::new() };
                    self.picks.frame = Some(Frame { from: at, now: t.at, before, moved: false, over: None, rolls: false });
                }
            }
            Press::Drag => {
                let Some(f) = &mut self.picks.frame else { return };
                f.now = t.at;
                f.moved |= (t.at - in_window(f.from, scroll)).length() > DRAG;
            }
            Press::Up => {
                // A click beside all of them: none is selected.
                if self.picks.frame.take().is_some_and(|f| !f.moved && f.before.is_empty()) && !laid.at(at, count) {
                    self.picks.clear();
                }
            }
            Press::Over => return,
        }
        cx.notify();
    }

    /// The frame's selection, as the list lies now. While the pointer is over or under the list, it moves on.
    fn stretch(&mut self, laid: Laid, scroll: &ScrollHandle, cx: &mut Context<Self>) {
        let Picks { frame: Some(f), shown: Some((_, shown)), .. } = &mut self.picks else { return };
        if !f.moved {
            return;
        }
        let over = laid.touched(Rect::from_two_pos(f.from, in_list(f.now, scroll)));
        let shown = shown.clone();
        let ids = (f.over.as_ref() != Some(&over)).then(|| {
            let touched = laid.places(&over, shown.len()).filter_map(|n| self.items.get(shown[n])).map(|i| i.id);
            f.before.iter().copied().chain(touched).collect::<HashSet<u64>>()
        });
        f.over = Some(over);
        let view = Rect::from(scroll.bounds());
        let out = f.now.y - f.now.y.clamp(view.top(), view.bottom());
        let rolls = out != 0.0 && !std::mem::replace(&mut f.rolls, true);
        if let Some(ids) = ids {
            self.picks.set(ids, &self.items, &self.gone);
        }
        if out == 0.0 {
            self.picks.frame.iter_mut().for_each(|f| f.rolls = false);
        }
        if rolls {
            let scroll = scroll.clone();
            cx.spawn(async move |this, cx| {
                let on = |app: &App| app.picks.frame.as_ref().filter(|f| f.rolls).map(|f| f.now.y);
                while let Ok(Some(y)) = this.update(cx, |app, _| on(app)) {
                    let view = Rect::from(scroll.bounds());
                    let out = y - y.clamp(view.top(), view.bottom());
                    let (o, most) = (scroll.offset(), scroll.max_offset().y);
                    // (Faster the further away the pointer is.)
                    let to = (o.y - px(out.clamp(-ROLL, ROLL) * ROLL_PART)).clamp(-most, px(0.0));
                    if to != o.y {
                        scroll.set_offset(gpui::point(o.x, to));
                        let _ = this.update(cx, |_, cx| cx.notify());
                    }
                    cx.background_executor().timer(FRAME).await;
                }
            })
            .detach();
        }
    }
}

/// Where a place in the window is in the whole list, and the other way round.
fn in_list(p: Pos2, scroll: &ScrollHandle) -> Pos2 {
    p - top_of(scroll)
}

fn in_window(p: Pos2, scroll: &ScrollHandle) -> Pos2 {
    p + top_of(scroll)
}

fn top_of(scroll: &ScrollHandle) -> Vec2 {
    Pos2::from(scroll.bounds().origin).to_vec2() + vec2(0.0, scroll.offset().y.into())
}

/// Beyond this far from the list it moves no faster, and it moves this part of that at each picture.
const ROLL: f32 = 120.0;
const ROLL_PART: f32 = 0.25;
const FRAME: Duration = Duration::from_millis(16);

/// In less room the buttons beside the search box show only their signs.
const NAMED_FROM: f32 = 540.0;

fn delete_label(n: usize) -> &'static str {
    if n > 1 { "Delete files" } else { "Delete file" }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Modifiers = Modifiers { control: true, alt: false, shift: false, platform: false, function: false };
    const SHIFT: Modifiers = Modifiers { control: false, alt: false, shift: true, platform: false, function: false };

    fn items(n: u64) -> Vec<Item> {
        (1..=n).map(|id| serde_json::from_str(&format!(r#"{{"id":{id},"kind":"Image","path":"/x/{id}.png","unix":{id}}}"#)).unwrap()).collect()
    }

    fn sorted(p: &Picks) -> Vec<u64> {
        let mut ids: Vec<u64> = p.ids.iter().copied().collect();
        ids.sort_unstable();
        ids
    }

    #[test]
    fn clicks_with_ctrl_and_shift() {
        let (items, gone) = (items(9), Rc::new(HashSet::from(["/x/4.png".to_string()])));
        let mut p = Picks::default();
        // (The search turned the order round.)
        p.follow(Page::Home, &Rc::new((0..9).rev().collect()), &items, &gone);
        p.one(3);
        assert!(!p.marked && sorted(&p) == [3]);
        p.clicked(5, CTRL, &items, &gone);
        assert!(p.marked && sorted(&p) == [3, 5]);
        p.clicked(3, CTRL, &items, &gone);
        assert_eq!(sorted(&p), [5]);
        p.clicked(5, CTRL, &items, &gone);
        assert!(!p.marked && p.ids.is_empty(), "the last one is taken away");
        p.one(3);
        p.clicked(6, SHIFT, &items, &gone);
        assert_eq!(sorted(&p), [3, 4, 5, 6]);
        assert_eq!(*p.files, ["/x/6.png", "/x/5.png", "/x/3.png"].map(PathBuf::from), "as shown, without the one that is gone");
        // Shift goes on from the same one, and with Ctrl it adds.
        p.clicked(1, SHIFT, &items, &gone);
        assert_eq!(sorted(&p), [1, 2, 3]);
        p.clicked(8, CTRL, &items, &gone);
        p.clicked(9, Modifiers { shift: true, ..CTRL }, &items, &gone);
        assert_eq!(sorted(&p), [1, 2, 3, 8, 9]);
        let mut p = Picks { shown: p.shown.clone(), ..Default::default() };
        p.clicked(7, SHIFT, &items, &gone);
        assert_eq!(sorted(&p), [7], "nothing before it");
    }

    /// What the search hides must not be deleted with the rest.
    #[test]
    fn only_what_is_shown_is_selected() {
        let (items, gone) = (items(9), Rc::new(HashSet::new()));
        let mut p = Picks::default();
        p.follow(Page::Home, &Rc::new((0..9).collect()), &items, &gone);
        p.one(2);
        p.clicked(5, SHIFT, &items, &gone);
        p.follow(Page::Home, &Rc::new(vec![3, 4, 8]), &items, &gone);
        assert!(p.marked && sorted(&p) == [4, 5] && p.files.len() == 2);
        // One of the files is deleted elsewhere, and the list stays the same.
        let found = p.shown.as_ref().unwrap().1.clone();
        p.follow(Page::Home, &found, &items, &Rc::new(HashSet::from(["/x/4.png".to_string()])));
        assert_eq!((sorted(&p), p.files.len()), (vec![4, 5], 1));
        p.follow(Page::Home, &Rc::new(vec![8]), &items, &gone);
        assert!(!p.marked && p.ids.is_empty() && p.files.is_empty());
        p.one(9);
        p.follow(Page::History, &Rc::new(vec![8]), &items, &gone);
        assert!(p.ids.is_empty(), "another page");
    }

    #[test]
    fn a_frame_takes_what_it_touches() {
        let laid = Laid { size: (100.0, 50.0), gap: 10.0, cols: 3, head: 0.0 };
        let takes = |a: (f32, f32), b: (f32, f32)| laid.places(&laid.touched(Rect::from_two_pos(pos2(a.0, a.1), pos2(b.0, b.1))), 8).collect::<Vec<_>>();
        assert_eq!(takes((105.0, 55.0), (115.0, 65.0)), [4]);
        assert_eq!(takes((115.0, 65.0), (90.0, 40.0)), [0, 1, 3, 4], "drawn in any direction");
        assert_eq!(takes((-50.0, -90.0), (2000.0, 5.0)), [0, 1, 2]);
        assert_eq!(takes((105.0, 0.0), (107.0, 900.0)), [0; 0], "between two columns");
        assert_eq!(takes((300.0, 125.0), (330.0, 900.0)), [0; 0], "the last row isn't full");
        assert_eq!(takes((0.0, -90.0), (300.0, -5.0)), [0; 0]);
        assert!(laid.at(pos2(5.0, 5.0), 8) && !laid.at(pos2(105.0, 5.0), 8) && !laid.at(pos2(5.0, 900.0), 8));
        let rows = Laid { size: (1e6, 38.0), gap: 0.0, cols: 1, head: 38.0 };
        let takes = |a: f32, b: f32| rows.places(&rows.touched(Rect::from_two_pos(pos2(400.0, a), pos2(500.0, b))), 10_000).collect::<Vec<_>>();
        assert_eq!(takes(40.0, 80.0), [0, 1]);
        assert_eq!(takes(5.0, 30.0), [0; 0], "the names of the columns");
        assert_eq!(takes(0.0, 1e7).len(), 10_000);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn all_selected_entries_of_a_file_leave_with_it() {
        crate::ui::ways_out::in_a_window(|app, cx| {
            *app.items = items(2);
            app.items.iter_mut().for_each(|i| i.path = "/x/1.png".into());
            app.picks.shown = Some((Page::Home, Rc::new(vec![0, 1])));
            app.picks.set([1, 2].into(), &app.items, &HashSet::new());
            let one = app.picked_files();
            assert_eq!(one.len(), 1);
            app.files_deleted(&[("/x/1.png".to_string(), (one[0].id, None))].into(), std::time::Instant::now(), cx);
            assert!(app.items.is_empty());
        });
    }

    #[cfg(windows)]
    #[test]
    fn a_file_in_two_spellings_is_one() {
        let mut items = items(2);
        (items[0].path, items[1].path) = ("C:/x/a.png".into(), r"c:\X\A.png".into());
        let mut p = Picks::default();
        p.follow(Page::Home, &Rc::new(vec![0, 1]), &items, &Rc::new(HashSet::new()));
        p.set([1, 2].into(), &items, &HashSet::new());
        assert_eq!(p.files.len(), 1);
    }
}
