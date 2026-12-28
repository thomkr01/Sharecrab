//! The time line of the video editor: the ruler, the row of pictures and a row for each sound
//! track, the playhead and the trim handles; what a press on them does; and the edit's own buttons'
//! work (split, delete, undo). It doesn't play anything: it says where the player should be.

use crate::style::*;
use crate::mixfirst;
use crate::cutlist::{CutList, Levels, Row, State, SHORT};
use crate::icons::{geo::*, pad, pal, At, Brush, Press, Touch};
use crate::strip::Strip;
use crate::timeline::{self as tl, clock, View, GAP, HANDLE, NAMES, PICTURES, RULER, SIDE, SMALL_TEXT, SOUND};
use crate::waves::Waves;
use gpui::{div, prelude::*, px, App, RenderImage, Window};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// The smallest crop in pixels: encoders take no less.
pub const SMALL: u32 = 48;
/// The loudest a track can be made.
const LOUDEST: f32 = 1.5;
/// A bar of a sound wave and the space after it.
const BAR: f32 = 3.;
/// The mute button of a sound row, and where its volume slider starts and ends across the names.
const BUTTON: f32 = 16.;
const SLIDER: (f32, f32) = (40., NAMES - 16.);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    Head,
    Start,
    End,
    Volume(usize),
}

/// Where the rows are, in the area the time line is drawn in.
#[derive(Clone, Copy)]
struct Layout {
    all: Rect,
    tracks: usize,
}

impl Layout {
    fn height(tracks: usize) -> f32 {
        RULER + PICTURES + tracks as f32 * (SOUND + GAP) + GAP * 2.
    }

    /// The part with the time: right of the names.
    fn time(&self) -> Rect {
        Rect::from_min_max(pos2(self.all.left() + NAMES, self.all.top()), pos2(self.all.right() - SIDE, self.all.bottom()))
    }

    /// The row of pictures (`None`) or of a sound track, across the time.
    fn row(&self, track: Option<usize>) -> Rect {
        let time = self.time();
        let (top, high) = match track {
            None => (RULER, PICTURES),
            Some(n) => (RULER + PICTURES + GAP + n as f32 * (SOUND + GAP), SOUND),
        };
        Rect::from_min_size(pos2(time.left(), self.all.top() + top), vec2(time.width(), high))
    }

    fn row_at(&self, y: f32) -> Option<Option<usize>> {
        std::iter::once(None).chain((0..self.tracks).map(Some)).find(|&t| {
            let r = self.row(t);
            y >= r.top() && y < r.bottom() + GAP
        })
    }

    /// The mute button and the volume slider of a sound row, among the names.
    fn controls(&self, track: usize) -> (Rect, Rect) {
        let r = self.row(Some(track));
        let (left, y) = (self.all.left() + SIDE, r.bottom() - 12.);
        let button = Rect::from_center_size(pos2(left + BUTTON / 2., y), Vec2::splat(BUTTON + 4.));
        let slider = Rect::from_min_max(pos2(self.all.left() + SLIDER.0, y - 8.), pos2(self.all.left() + SLIDER.1, y + 8.));
        (button, slider)
    }
}

/// A part of a piece's row of pictures.
struct Slot {
    piece: usize,
    /// On the line.
    at: f64,
    picture: Option<Arc<RenderImage>>,
}

pub struct VideoEdit {
    pub list: CutList,
    view: View,
    /// The piece that's selected, and in it the sound track; `None`: picture and sound together.
    pub selected: Option<(usize, Option<usize>)>,
    drag: Option<Drag>,
    /// Where the drag was pressed, how far that is from the edge it holds, and whether it has
    /// moved: a handle moves with the pointer, not to it.
    pressed: (f32, f32, bool),
    strip: Strip,
    waves: Waves,
    /// The pictures' width for their height.
    aspect: f32,
    /// How long one picture lasts.
    pub step: f64,
    /// Where the playhead is, in the file's own time.
    pub head: f64,
    /// A jump the player still has to make.
    pub want: Option<f64>,
    /// What the player makes heard of each sound track.
    pub levels: Levels,
    /// The crop button is on: a drag on the picture marks what's kept.
    pub cropping: bool,
    pub anchor: (f32, f32),
    /// The sound was turned off here, so what's saved has none.
    pub silent: bool,
    pub saving: bool,
    /// How far that is.
    pub look: crate::movie::Look,
    pub note: String,
    /// Where it was drawn last.
    drawn: Rc<Cell<Option<Rect>>>,
}

impl VideoEdit {
    pub fn new(path: PathBuf, length: f64, tracks: usize, aspect: f32, step: f64) -> VideoEdit {
        let list = CutList::new(length, tracks);
        let levels = Levels::default();
        VideoEdit {
            list,
            view: View::all(),
            selected: None,
            drag: None,
            pressed: (0., 0., false),
            // (Twice the row, for screens that draw it larger.)
            strip: Strip::start(path.clone(), PICTURES as u32 * 2),
            waves: Waves::start(path),
            aspect: aspect.clamp(0.2, 8.),
            step,
            head: 0.,
            want: None,
            levels,
            cropping: false,
            anchor: (0., 0.),
            silent: false,
            saving: false,
            look: Default::default(),
            note: String::new(),
            drawn: Default::default(),
        }
    }

    /// The file's sound tracks belong together like this.
    pub fn belong(&mut self, layout: mixfirst::Layout) {
        self.list.layout = layout;
        self.changed();
    }

    /// Go on with an edit that Windows ended Sharecrab over.
    pub fn go_on(&mut self, kept: State) {
        if self.list.go_on(kept) {
            self.changed();
            self.note = "Your unsaved cuts are back. Undo gives the whole video.".into();
        } else {
            self.note = "Your unsaved cuts don't fit this video any more.".into();
        }
    }

    /// The pictures it made, to be taken off the graphics card when the editor closes.
    pub fn close(&mut self) -> Vec<Arc<RenderImage>> {
        self.strip.all()
    }

    /// What a player that is `muted` means for what's saved: it can be so since another video.
    pub fn sound_note(&self, muted: bool) -> &'static str {
        match muted && !self.list.rows().is_empty() {
            true if self.silent => "    The sound is off: the video is saved without it.",
            true => "    The sound is off only while you watch: the video is saved with it.",
            false => "",
        }
    }

    /// The playhead's place in what's saved, and how long that is.
    pub fn times(&self) -> (f64, f64) {
        (self.list.result_of(self.head), self.list.length())
    }

    /// Where Play goes on: at the playhead, or at the beginning when that is at the end. `ended`: the player ran out
    /// there (the last picture can stand for long).
    pub fn plays_from(&self, ended: bool) -> Option<f64> {
        let (at, length) = self.times();
        let over = ended || at >= length - self.step.max(0.05) - 1e-6;
        self.list.goes_on(self.head).filter(|_| !over).or_else(|| self.list.kept().first().map(|p| p.from))
    }

    /// What follows a change of the list.
    fn changed(&mut self) {
        self.note.clear();
        *self.levels.lock().unwrap_or_else(|e| e.into_inner()) = self.list.gains();
        if self.selected.is_some_and(|s| s.0 >= self.list.pieces().len()) {
            self.selected = None;
        }
    }

    /// Cut at the playhead.
    pub fn split(&mut self) {
        let at = self.list.line_of(self.head);
        if self.list.split(at) {
            // (What follows the cut is selected: it's where the playhead is.)
            self.selected = Some((self.list.piece_on(at + 1e-6), None));
            self.changed();
        }
    }

    pub fn can_delete(&self) -> bool {
        match self.selected {
            Some((_, Some(_))) => true,
            Some((piece, None)) => self.list.can_delete(piece),
            None => false,
        }
    }

    /// The selected piece goes and the rest closes up; a selected sound piece turns silent.
    pub fn delete(&mut self) -> bool {
        let done = match self.selected {
            Some((piece, Some(track))) => self.list.silence(piece, track),
            Some((piece, None)) => {
                let done = self.list.delete(piece);
                if done {
                    self.selected = None;
                }
                done
            }
            None => false,
        };
        if done {
            self.changed();
        }
        done
    }

    pub fn undo(&mut self, redo: bool) {
        let done = if redo { self.list.redo() } else { self.list.undo() };
        if done {
            self.selected = None;
            self.changed();
            // (What it stood in can be gone now.)
            let at = self.list.source_of(self.list.line_of(self.head));
            if (at - self.head).abs() > 1e-6 {
                self.head = at;
                self.want = Some(at);
            }
        }
    }

    pub fn set_crop(&mut self, crop: Option<[f32; 4]>) {
        self.list.set_crop(crop);
        self.changed();
    }

    /// The video plays at `at`: the playhead goes along, and stays in view.
    pub fn follow(&mut self, at: f64) {
        self.head = at;
        let line = self.list.line_of(at);
        self.view.show(self.list.line_length(), line);
    }

    /// Move the playhead by pictures (over what's deleted). Where it is then.
    pub fn step_by(&mut self, pictures: f64) -> f64 {
        let at = (self.list.line_of(self.head) + pictures * self.step).clamp(0., (self.list.line_length() - self.step).max(0.));
        self.head = self.list.source_of(at);
        self.view.show(self.list.line_length(), at);
        self.head
    }

    /// What is held on the time line is let go.
    pub fn let_go(&mut self) {
        self.drag = None;
        self.list.let_go();
    }

    /// The wheel over the time line, at `x`: zoom in and out with Ctrl, move along without.
    pub fn wheel(&mut self, x: f32, lines: f32, ctrl: bool) {
        let Some(all) = self.drawn.get() else { return };
        let time = Layout { all, tracks: 0 }.time();
        let length = self.list.line_length();
        if ctrl {
            let at = self.view.time_at(time, length, x).clamp(0., length);
            self.view.zoom(length, at, 0.8f64.powf(lines as f64));
        } else {
            self.view.scroll(length, -lines as f64 * 0.1);
        }
    }

    /// The pointer on it. `Some`: where the player should be now (the file's own time), as a time
    /// line's press, drag or release.
    pub fn touch(&mut self, t: Touch) -> Option<(Press, f64)> {
        if self.saving {
            return None;
        }
        let layout = Layout { all: t.rect, tracks: self.list.rows().len() };
        let time = layout.time();
        let length = self.list.line_length();
        let line = self.view.time_at(time, length, t.at.x);
        match t.press {
            Press::Over => None,
            Press::Down => {
                if t.button != gpui::MouseButton::Left {
                    return None;
                }
                self.drag = None;
                for track in 0..layout.tracks {
                    let (button, slider) = layout.controls(track);
                    let row = self.list.rows()[track];
                    if button.contains(t.at) {
                        self.list.set_row(track, Row { muted: !row.muted, ..row });
                        self.changed();
                        return None;
                    }
                    if slider.contains(t.at) {
                        self.list.hold();
                        self.drag = Some(Drag::Volume(track));
                        self.volume(track, slider, t.at.x);
                        return None;
                    }
                }
                if t.at.x < time.left() - HANDLE {
                    return None;
                }
                let (start, end) = self.list.trimmed();
                let row = layout.row_at(t.at.y);
                let on = |from: f32| row.is_some() && t.at.x >= from - 2. && t.at.x <= from + HANDLE + 2.;
                let drag = if on(self.view.x_of(time, length, start) - HANDLE) {
                    Drag::Start
                } else if on(self.view.x_of(time, length, end)) {
                    Drag::End
                } else {
                    Drag::Head
                };
                self.drag = Some(drag);
                let edge = match drag {
                    Drag::Start => self.view.x_of(time, length, start),
                    Drag::End => self.view.x_of(time, length, end),
                    _ => t.at.x,
                };
                self.pressed = (t.at.x, edge - t.at.x, false);
                if drag == Drag::Head {
                    if let Some(row) = row {
                        self.selected = Some((self.list.piece_on(line.clamp(0., length)), row));
                    }
                    self.head = self.list.source_of(line.clamp(0., length));
                } else {
                    self.list.hold();
                    self.head = self.list.source_of(if drag == Drag::Start { start } else { end });
                }
                Some((Press::Down, self.head))
            }
            Press::Drag | Press::Up => {
                let drag = self.drag?;
                let (down, grab, moved) = self.pressed;
                let moved = moved || t.at.x != down;
                self.pressed.2 = moved;
                let edge = self.view.time_at(time, length, t.at.x + grab);
                match drag {
                    Drag::Head => self.head = self.list.source_of(line.clamp(0., length)),
                    Drag::Start if moved => {
                        self.list.trim_start(edge);
                        self.head = self.list.source_of(self.list.trimmed().0);
                    }
                    Drag::End if moved => {
                        self.list.trim_end(edge);
                        // (The last picture that's kept.)
                        self.head = self.list.source_of((self.list.trimmed().1 - self.step).max(0.));
                    }
                    Drag::Start | Drag::End => {}
                    Drag::Volume(track) => self.volume(track, layout.controls(track).1, t.at.x),
                }
                if drag != Drag::Head {
                    self.changed();
                }
                if t.press == Press::Up {
                    self.drag = None;
                    self.list.let_go();
                }
                (!matches!(drag, Drag::Volume(_))).then_some((t.press, self.head))
            }
        }
    }

    fn volume(&mut self, track: usize, slider: Rect, x: f32) {
        let volume = ((x - slider.left()) / slider.width().max(1.)).clamp(0., 1.) * LOUDEST;
        // (It stops at "as it is" when near it.)
        let volume = if (volume - 1.).abs() < 0.05 { 1. } else { volume };
        self.list.set_row(track, Row { volume, muted: false });
        self.changed();
    }

    fn only_first(&self) -> String {
        format!("Only {} is heard. Mute it to hear the others.", name(0, self.list.rows().len(), self.list.layout))
    }

    /// Something is on its way that it shows: how far a save is, pictures or sound.
    pub fn waits(&self) -> bool {
        self.saving || self.strip.waits() || !self.waves.done()
    }

    /// What it says under the time line.
    pub fn status(&self) -> String {
        if !self.note.is_empty() {
            return self.note.clone();
        }
        if self.cropping && self.list.crop().is_none() {
            return "Drag on the picture to mark what is kept".into();
        }
        match self.selected.and_then(|(i, track)| self.list.pieces().get(i).map(|p| (i, track, *p))) {
            Some((i, None, _)) => {
                let goes = if self.list.pieces().len() > 1 { "Delete removes it and the rest closes up." } else { "Split (S) makes more pieces." };
                format!("Piece {} selected, {}.  {goes}", i + 1, clock(self.list.stays(i)))
            }
            // (A voice that is silenced here is still in the first one.)
            Some((_, Some(track), _)) if track > 0 && self.list.only_first() => self.only_first(),
            Some((i, Some(track), p)) => {
                let silent = p.silent >> track & 1 == 1;
                format!("{} in piece {}.  Delete {}.", name(track, self.list.rows().len(), self.list.layout), i + 1, if silent { "brings its sound back" } else { "silences it" })
            }
            None if self.list.only_first() => format!("New length {}  {}", clock(self.list.length()), self.only_first()),
            None => format!("New length {}", clock(self.list.length())),
        }
    }

    /// The time line, `width` wide. `touch` gets the pointer on it (and gives it to `Self::touch`).
    pub fn element(&mut self, width: f32, retired: &mut Vec<Arc<RenderImage>>, touch: impl Fn(Touch, &mut Window, &mut App) + 'static) -> impl IntoElement {
        let tracks = self.list.rows().len();
        let area = Rect::from_min_size(pos2(0., 0.), vec2(width, Layout::height(tracks)));
        let time = Layout { all: area, tracks }.time();
        let (view, length) = (self.view, self.list.line_length());
        let (from, to) = view.range(length);
        // The pictures: as many as fit at their own shape, at places that stay while scrolling.
        let wide = PICTURES * self.aspect;
        let each = ((to - from) * (wide / time.width().max(1.)) as f64).max(1e-3);
        let pieces: Vec<(f64, f64, f64, u32)> = self.list.pieces().iter().enumerate().map(|(i, p)| (self.list.piece_at(i), p.to - p.from, p.from, p.silent)).collect();
        let mut slots = Vec::new();
        let mut times = Vec::new();
        for (i, &(at, long, source, _)) in pieces.iter().enumerate() {
            let (a, z) = (at.max(from), (at + long).min(to));
            if z <= a {
                continue;
            }
            let mut n = (a / each).floor();
            while n * each < z {
                let shows = source + (n * each - at).clamp(0., (long - self.step).max(0.));
                times.push(shows);
                slots.push((i, n * each, shows));
                n += 1.;
            }
        }
        self.strip.collect();
        retired.extend(self.strip.want(&times));
        let slots: Vec<Slot> = slots.into_iter().map(|(piece, at, shows)| Slot { piece, at, picture: self.strip.get(shows).cloned() }).collect();
        // The sound: a bar every few points of each piece in view.
        let rows: Vec<Row> = self.list.rows().to_vec();
        let per_point = (to - from) / time.width().max(1.) as f64;
        let waves: Vec<Vec<Vec<(f64, f32)>>> = (0..tracks)
            .map(|track| {
                pieces
                    .iter()
                    .map(|&(at, long, source, _)| {
                        let (a, z) = (at.max(from), (at + long).min(to));
                        let parts = ((z - a) / (per_point * BAR as f64)).ceil().max(0.) as usize;
                        let each = (z - a) / parts.max(1) as f64;
                        let peaks = self.waves.peaks(track, source + a - at, source + z - at, parts);
                        peaks.into_iter().enumerate().map(|(n, v)| (a + n as f64 * each, v)).collect()
                    })
                    .collect()
            })
            .collect();
        let (head, trimmed, selected) = (self.list.line_of(self.head), self.list.trimmed(), self.selected);
        let (drawn, belong) = (self.drawn.clone(), self.list.layout);
        let paint = move |b: &mut Brush, all: Rect, _: bool| {
            drawn.set(Some(all));
            let layout = Layout { all, tracks };
            let time = layout.time();
            let x = |t: f64| view.x_of(time, length, t);
            tl::ruler(b, Rect::from_min_size(pos2(time.left(), all.top()), vec2(time.width(), RULER)), view, length);
            // The names, and each sound row's mute button and volume.
            let name_at = |b: &mut Brush, r: Rect, y: f32, s: &str| {
                b.text(pos2(all.left() + SIDE, y.max(r.top())), At::LeftMid, s, SMALL_TEXT, pal().text);
            };
            let pictures = layout.row(None);
            name_at(b, pictures, pictures.center().y, "Video");
            for (track, row) in rows.iter().enumerate() {
                let r = layout.row(Some(track));
                name_at(b, r, r.top() + 12., &name(track, tracks, belong));
                let (button, slider) = layout.controls(track);
                b.icon(button.center(), if row.muted { "\u{E74F}" } else { "\u{E767}" }, BUTTON, pal().text);
                let y = slider.center().y;
                let knob = slider.left() + (row.volume / LOUDEST).clamp(0., 1.) * slider.width();
                let bar = |to: f32| Rect::from_min_max(pos2(slider.left(), y - 2.), pos2(to, y + 2.));
                b.fill(bar(slider.right()), ROUND_MARK, pal().button);
                b.fill(bar(knob), ROUND_MARK, if row.muted { pal().weak } else { pal().accent });
                b.dot(pos2(knob, y), 6., tl::handle_colour());
            }
            b.clip(time, |b| {
                for (i, &(at, long, _, silent)) in pieces.iter().enumerate() {
                    let (left, right) = (x(at), x(at + long));
                    if right < time.left() || left > time.right() {
                        continue;
                    }
                    for track in std::iter::once(None).chain((0..tracks).map(Some)) {
                        let r = layout.row(track);
                        let r = Rect::from_min_max(pos2(left + 1., r.top()), pos2((right - 1.).max(left + 2.), r.bottom()));
                        b.fill(r, ROUND_BAR, pal().tile);
                        b.clip(r, |b| match track {
                            None => {
                                for slot in slots.iter().filter(|s| s.piece == i) {
                                    if let Some(picture) = &slot.picture {
                                        let at = Rect::from_min_size(pos2(x(slot.at), r.top()), vec2(wide, PICTURES));
                                        let _ = b.window.paint_image(at.into(), at.into(), px(0.).into(), picture.clone(), 0, false);
                                    }
                                }
                            }
                            Some(track) => {
                                let row = rows[track];
                                let silent = silent >> track & 1 == 1;
                                let colour = if silent || row.muted { pal().weak } else { pal().accent };
                                for &(t, v) in &waves[track][i] {
                                    let high = if silent { 0. } else { (v * row.volume).min(1.) } * (r.height() - 8.);
                                    let c = pos2(x(t) + 1., r.center().y);
                                    b.fill(Rect::from_center_size(c, vec2(BAR - 1., high.max(1.))), 0., colour);
                                }
                            }
                        });
                        let chosen = selected.is_some_and(|s| s.0 == i && (s.1.is_none() || s.1 == track));
                        b.edge(r, ROUND_BAR, if chosen { 2. } else { 1. }, if chosen { tl::handle_colour() } else { pal().sep });
                    }
                }
                // What the handles cut away is dim.
                let (rows_top, rows_end) = (layout.row(None).top(), layout.row(tracks.checked_sub(1)).bottom());
                let dim = pal().field.gamma_multiply(0.75);
                b.fill(Rect::from_min_max(pos2(x(0.), rows_top), pos2(x(trimmed.0), rows_end)), 0., dim);
                b.fill(Rect::from_min_max(pos2(x(trimmed.1), rows_top), pos2(x(length), rows_end)), 0., dim);
            });
            let (rows_top, rows_end) = (layout.row(None).top(), layout.row(tracks.checked_sub(1)).bottom());
            // (The handles and the playhead reach a little over the sides.)
            b.clip(Rect::from_min_max(pos2(time.left() - HANDLE, all.top()), pos2(time.right() + HANDLE, all.bottom())), |b| {
                for (at, start) in [(trimmed.0, true), (trimmed.1, false)] {
                    let h = tl::handle(x(at), rows_top, rows_end, start);
                    b.fill(h, ROUND_SMALL, tl::handle_colour());
                    b.line(pos2(h.center().x, h.center().y - 8.), pos2(h.center().x, h.center().y + 8.), 2., pal().tile);
                }
                tl::playhead(b, x(head), all.top(), rows_end);
            });
        };
        div().h(px(Layout::height(tracks))).w_full().flex_none().child(pad("video-timeline", paint, touch))
    }
}

/// What a sound row is called. Sharecrab records what the computer plays first, the microphone second.
fn name(track: usize, tracks: usize, layout: mixfirst::Layout) -> String {
    match (tracks, track) {
        // (Another program chose what the first one holds.)
        _ if layout == mixfirst::Layout::First => format!("Sound {}", track + 1),
        (1, _) => "Sound".into(),
        (2, 0) => "PC sound".into(),
        (2, 1) => "Microphone".into(),
        _ => format!("Sound {}", track + 1),
    }
}

/// The crop in pixels, even as the encoders need them.
pub fn crop_pixels(crop: Option<[f32; 4]>, width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
    let [l, t, r, b] = crop?;
    let at = |v: f32, size: u32| (v * size as f32).round() as u32;
    let (x, y) = (at(l, width).min(width.saturating_sub(SMALL)), at(t, height).min(height.saturating_sub(SMALL)));
    let (w, h) = ((at(r, width).max(x) - x).max(SMALL) & !1, (at(b, height).max(y) - y).max(SMALL) & !1);
    (w + x <= width && h + y <= height).then_some((x, y, w, h))
}

/// The shortest video that can be edited.
pub const SHORTEST: f64 = SHORT * 3.;

#[cfg(test)]
mod tests {
    use super::*;

    /// However long the last picture stands.
    #[test]
    fn play_at_the_end_starts_over() {
        let mut e = VideoEdit::new("none.mp4".into(), 5., 0, 16. / 9., 1. / 15.);
        e.head = 4.5;
        assert_eq!((e.plays_from(false), e.plays_from(true)), (Some(4.5), Some(0.)));
        // The player stops one picture before a trimmed end.
        e.list.trim_end(4.);
        e.head = 4. - e.step;
        assert_eq!(e.plays_from(false), Some(0.));
    }

    #[test]
    fn kept_cuts_that_do_not_fit_are_told() {
        let mut edit = VideoEdit::new("none.mp4".into(), 10., 1, 1.5, 0.03);
        edit.go_on(CutList::new(10., 2).state().clone());
        assert!(!edit.note.is_empty());
    }

    fn touch(e: &mut VideoEdit, press: Press, x: f32, y: f32) -> Option<(Press, f64)> {
        let all = Rect::from_min_size(pos2(0., 0.), vec2(NAMES + 1000. + SIDE, Layout::height(e.list.rows().len())));
        e.touch(Touch { press, at: pos2(x, y), rect: all, button: gpui::MouseButton::Left, clicks: 1, mods: Default::default() })
    }

    /// Ten seconds on a time of 1000 points: 100 points a second.
    #[test]
    fn presses_move_the_playhead_the_handles_and_the_volume() {
        let mut e = VideoEdit::new("none.mp4".into(), 10., 2, 16. / 9., 0.05);
        let x = |t: f32| NAMES + t * 100.;
        let (pictures, mic) = (RULER + 10., RULER + PICTURES + GAP + SOUND + GAP + 10.);
        // A click on the ruler jumps there and selects nothing; one on a row also selects.
        assert_eq!(touch(&mut e, Press::Down, x(2.), 5.), Some((Press::Down, 2.)));
        assert_eq!(touch(&mut e, Press::Up, x(2.), 5.), Some((Press::Up, 2.)));
        assert_eq!(e.selected, None);
        e.split();
        assert_eq!((e.selected, e.list.pieces().len()), (Some((1, None)), 2));
        touch(&mut e, Press::Down, x(1.), mic);
        touch(&mut e, Press::Up, x(1.), mic);
        assert_eq!(e.selected, Some((0, Some(1))));
        assert!(e.delete());
        assert_eq!((e.list.pieces()[0].silent, e.list.length()), (2, 10.));
        assert!(e.levels.lock().unwrap().gain(1, 1.) == 0. && e.levels.lock().unwrap().gain(0, 1.) == 1.);
        // The start handle lies left of the first picture, the end handle right of the last.
        // A press on a handle alone moves nothing.
        assert!(touch(&mut e, Press::Down, x(0.) - 5., pictures).is_some());
        touch(&mut e, Press::Up, x(0.) - 5., pictures);
        assert_eq!(e.list.length(), 10.);
        touch(&mut e, Press::Down, x(0.) - 5., pictures);
        touch(&mut e, Press::Drag, x(1.), pictures);
        let (_, at) = touch(&mut e, Press::Up, x(1.5) - 5., pictures).unwrap();
        assert!((at - 1.5).abs() < 1e-3 && (e.list.length() - 8.5).abs() < 1e-3);
        touch(&mut e, Press::Down, x(10.) + 5., pictures);
        touch(&mut e, Press::Up, x(9.) + 5., pictures);
        assert!((e.list.length() - 7.5).abs() < 1e-3);
        e.undo(false);
        assert!((e.list.length() - 8.5).abs() < 1e-3, "a drag is one step");
        // Delete the first piece: the rest closes up.
        touch(&mut e, Press::Down, x(1.8), pictures);
        touch(&mut e, Press::Up, x(1.8), pictures);
        assert!(e.delete());
        assert_eq!((e.list.line_length(), e.selected), (8., None));
        assert!(!e.can_delete());
        // The volume and the mute button, among the names.
        let row = Layout { all: Rect::from_min_size(pos2(0., 0.), vec2(NAMES + 1000. + SIDE, 300.)), tracks: 2 };
        let (button, slider) = row.controls(0);
        touch(&mut e, Press::Down, slider.left(), slider.center().y);
        touch(&mut e, Press::Up, slider.center().x, slider.center().y);
        assert!((e.list.rows()[0].volume - 0.75).abs() < 0.02);
        assert_eq!(touch(&mut e, Press::Down, button.center().x, button.center().y), None);
        assert!(e.list.rows()[0].muted);
        // A step is one picture.
        e.head = 5.;
        assert!((e.step_by(1.) - 5.05).abs() < 1e-9 && (e.step_by(-2.) - 4.95).abs() < 1e-9);
    }

    /// Only a sound turned off in the editor is left out of what's saved.
    #[test]
    fn a_sound_that_was_off_before_is_saved() {
        let mut e = VideoEdit::new("a.mp4".into(), 10., 1, 16. / 9., 1. / 30.);
        assert!(!e.silent && e.sound_note(false).is_empty() && e.sound_note(true).contains("saved with it"));
        e.silent = true;
        assert!(e.sound_note(true).contains("saved without it"));
        let none = VideoEdit::new("a.mp4".into(), 10., 0, 16. / 9., 1. / 30.);
        assert_eq!(none.sound_note(true), "");
    }

    /// Redo of a deleted piece takes the playhead out of it, as deleting it does.
    #[test]
    fn redo_takes_the_playhead_along() {
        let mut e = VideoEdit::new("a.mp4".into(), 10., 1, 16. / 9., 1. / 30.);
        e.head = 4.;
        e.split();
        e.selected = Some((0, None));
        assert!(e.delete());
        e.undo(false);
        (e.head, e.want) = (2., None);
        e.undo(true);
        assert_eq!((e.head, e.want), (4., Some(4.)));
    }

    #[test]
    fn the_crop_is_even_and_inside() {
        assert_eq!(crop_pixels(None, 160, 96), None);
        assert_eq!(crop_pixels(Some([0.25, 0.5, 1., 1.]), 160, 96), Some((40, 48, 120, 48)));
        assert_eq!(crop_pixels(Some([0.999, 0.999, 1., 1.]), 161, 97), Some((113, 49, 48, 48)));
    }

    #[test]
    fn a_save_ends_a_drag() {
        let mut e = VideoEdit::new("none.mp4".into(), 10., 2, 16. / 9., 0.05);
        let y = RULER + 10.;
        touch(&mut e, Press::Down, NAMES, y);
        touch(&mut e, Press::Drag, NAMES + 100., y);
        e.let_go();
        let kept = e.list.length();
        // The save failed, and the button is still down.
        assert_eq!(touch(&mut e, Press::Drag, NAMES + 300., y), None);
        assert_eq!(e.list.length(), kept);
    }
}
