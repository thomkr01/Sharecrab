//! What the area picker shows: the frozen screens, darker around the area, and the lines, labels and the magnifier
//! over them. Only what is another than before is drawn again, and there is one picture of all this.

use super::livepick::{Look, HINT_GAP};
use super::native::wide;
use crate::capture::Rect;
use crate::cores;
use image::RgbaImage;
use std::ffi::c_void;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;

/// How bright the region picker keeps what's outside the selection (one colour channel).
pub fn dim_value(v: u8) -> u8 {
    (v as u16 * 4 / 5) as u8
}

/// The zoomed square follows the pointer, and is as large on a
/// screen with a larger scale.
const MAGNIFIER_CELL: i32 = 10;
const MAGNIFIER_PIXELS: i32 = 15;
/// The frame of an area or of the magnifier: one pixel around it, and one more in an area.
const FRAME: i32 = 1;
/// So many pixels are worth other cores.
const MANY: i32 = 1 << 18;

/// What the picker is to show.
pub struct State<'a> {
    pub look: &'a Look,
    /// Where the pointer is in the picture.
    pub cursor: (i32, i32),
    pub area: Option<Rect>,
    /// The lines through the pointer.
    pub lines: bool,
    /// The keys that do something here.
    pub help: Vec<&'static str>,
}

/// Where everything is that lies over the picture.
#[derive(PartialEq)]
struct Shown {
    area: Option<Rect>,
    /// The area's numbers.
    name: Option<(String, Rect)>,
    lines: Option<(i32, i32)>,
    cursor: (i32, i32),
    zoom: Rect,
    /// The pointer's place and colour.
    info: (String, Rect),
    help: (String, Rect),
}

/// The frozen screens. Whoever makes a `Paint` keeps them until it's gone.
struct Frozen {
    pixels: *const u8,
    bytes: usize,
}

pub struct Paint {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    /// The pixels of `bitmap` (B,G,R,X), the top row first.
    bits: *mut u8,
    w: i32,
    h: i32,
    /// Where the picture is on the desktop.
    origin: Rect,
    frozen: Frozen,
    /// None: nothing is drawn yet.
    shown: Option<Shown>,
}

impl Paint {
    /// None: there is no memory for it. SAFETY: `img` stays where it is until this is dropped.
    pub unsafe fn new(img: &RgbaImage, origin: Rect) -> Option<Paint> {
        let (w, h) = (img.width() as i32, img.height() as i32);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = head(w, h);
        let mut bits: *mut c_void = null_mut();
        let bitmap = CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            return None;
        }
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            DeleteObject(bitmap as _);
            return None;
        }
        let old = SelectObject(dc, bitmap as _);
        let frozen = Frozen { pixels: img.as_raw().as_ptr(), bytes: img.as_raw().len() };
        Some(Paint { dc, bitmap, old, bits: bits as *mut u8, w, h, origin, frozen, shown: None })
    }

    fn frozen(&self) -> &[u8] {
        // SAFETY: see `new`.
        unsafe { std::slice::from_raw_parts(self.frozen.pixels, self.frozen.bytes) }
    }

    /// A pixel of the screen (R,G,B); None beside it.
    fn pixel(&self, x: i32, y: i32) -> Option<[u8; 3]> {
        let inside = (0..self.w).contains(&x) && (0..self.h).contains(&y);
        inside.then(|| self.frozen()[(y as usize * self.w as usize + x as usize) * 4..].first_chunk().copied()).flatten()
    }

    /// Draws what is another than before. The places where that is.
    pub unsafe fn draw(&mut self, state: &State) -> Vec<Rect> {
        let all = Rect { x: 0, y: 0, w: self.w, h: self.h };
        let now = self.place(state);
        let mut changed = match &self.shown {
            None => vec![all],
            Some(before) if *before == now => return Vec::new(),
            Some(before) => differs(before, &now, all),
        };
        changed.retain_mut(|r| {
            let inside = r.intersect(&all);
            *r = inside.unwrap_or(*r);
            inside.is_some()
        });
        GdiFlush();
        for r in &changed {
            self.screen(*r, now.area);
        }
        let region = region_of(&changed);
        SelectClipRgn(self.dc, region);
        self.draw_over(state.look, &now);
        SelectClipRgn(self.dc, null_mut());
        DeleteObject(region as _);
        self.shown = Some(now);
        changed
    }

    /// Puts the picture on a window, as far as that is to be drawn.
    pub unsafe fn show(&self, to: HDC) {
        BitBlt(to, 0, 0, self.w, self.h, self.dc, 0, 0, SRCCOPY);
    }

    /// The frozen screens in `part`: as they are in the area, and darker around it.
    fn screen(&mut self, part: Rect, area: Option<Rect>) {
        let row = self.w as usize * 4;
        let (from, to) = (part.x as usize * 4, (part.x + part.w) as usize * 4);
        // SAFETY: the bitmap has as many pixels, and GDI does nothing with it now (`GdiFlush`).
        let all = unsafe { std::slice::from_raw_parts_mut(self.bits, row * self.h as usize) };
        let frozen = self.frozen();
        let lines = &mut all[part.y as usize * row..][..part.h as usize * row];
        let make = |first: usize, lines: &mut [u8]| {
            for (n, line) in lines.chunks_exact_mut(row).enumerate() {
                let y = part.y as usize + first + n;
                let was = &frozen[y * row..][..row];
                let bright = area.filter(|a| (a.y..a.y + a.h).contains(&(y as i32)));
                let at = |x: i32| (x.max(0) as usize * 4).clamp(from, to);
                let (left, right) = bright.map_or((to, to), |a| (at(a.x), at(a.x + a.w)));
                darker(&was[from..left], &mut line[from..left]);
                cores::copy_swapped(&was[left..right], &mut line[left..right]);
                darker(&was[right..to], &mut line[right..to]);
            }
        };
        cores::rows_on(if part.w * part.h < MANY { 1 } else { cores::MOST }, lines, row, make);
    }

    /// Works out where everything goes.
    unsafe fn place(&self, state: &State) -> Shown {
        let (look, (cx, cy)) = (state.look, state.cursor);
        let label = |text: String, at: &dyn Fn((i32, i32)) -> (i32, i32)| {
            let (w, h) = self.label_size(look, &text);
            let (x, y) = at((w, h));
            (text, Rect { x, y, w, h })
        };
        // Selection info as the original words it: "X: … Y: … W: … H: …".
        let name = state.area.map(|a| {
            let text = format!(" X: {} Y: {} W: {} H: {} ", a.x + self.origin.x, a.y + self.origin.y, a.w, a.h);
            label(text, &|size| look.label_at(a, size))
        });
        // Pointer info under the magnifier: position and colour.
        let size = look.px(MAGNIFIER_CELL) * MAGNIFIER_PIXELS;
        let [r, g, b] = self.pixel(cx, cy).unwrap_or([255; 3]);
        let text = format!(" X: {} Y: {}  #{r:02X}{g:02X}{b:02X} ", cx + self.origin.x, cy + self.origin.y);
        let (info_w, info_h) = self.label_size(look, &text);
        let gap = look.px(4);
        let (x, y) = look.beside(state.cursor, (size.max(info_w), size + gap + info_h));
        // On a narrow screen the keys before the last one, Esc, go first.
        let mut keys = state.help.clone();
        let line = |keys: &[&str]| format!(" {} ", keys.join(HINT_GAP));
        while keys.len() > 1 && self.label_size(look, &line(&keys)).0 > look.screen.w {
            keys.remove(keys.len() - 2);
        }
        Shown {
            area: state.area,
            name,
            lines: state.lines.then_some(state.cursor),
            cursor: state.cursor,
            zoom: Rect { x, y, w: size, h: size },
            info: (text, Rect { x, y: y + size + gap, w: info_w, h: info_h }),
            help: label(line(&keys), &|size| look.hint_at(size)),
        }
    }

    unsafe fn draw_over(&self, look: &Look, now: &Shown) {
        let dc = self.dc;
        if let Some(a) = now.area {
            let [b, g, r, _] = super::livepick::accent();
            let brush = CreateSolidBrush(u32::from_be_bytes([0, b, g, r]));
            for i in 0..=FRAME {
                let rc = RECT { left: a.x - i, top: a.y - i, right: a.x + a.w + i, bottom: a.y + a.h + i };
                FrameRect(dc, &rc, brush);
            }
            DeleteObject(brush as _);
        }
        if let Some((x, y)) = now.lines {
            let pen = CreatePen(PS_DOT, 1, 0x00FFFFFF);
            let old = SelectObject(dc, pen as _);
            SetBkMode(dc, TRANSPARENT as _);
            MoveToEx(dc, 0, y, null_mut());
            LineTo(dc, self.w, y);
            MoveToEx(dc, x, 0, null_mut());
            LineTo(dc, x, self.h);
            SelectObject(dc, old);
            DeleteObject(pen as _);
        }
        self.draw_label(look, &now.help);
        // (Over the help: the area can be under it.)
        now.name.iter().for_each(|name| self.draw_label(look, name));
        self.draw_magnifier(look, now);
        self.draw_label(look, &now.info);
    }

    unsafe fn draw_magnifier(&self, look: &Look, now: &Shown) {
        let (dc, half, cell) = (self.dc, MAGNIFIER_PIXELS / 2, look.px(MAGNIFIER_CELL));
        let Rect { x, y, w: size, .. } = now.zoom;
        // (Beside the screens there is nothing to zoom.)
        let inside = |at: i32, most: i32| (at - half).max(0)..(at + half + 1).min(most);
        let (across, down) = (inside(now.cursor.0, self.w), inside(now.cursor.1, self.h));
        let pixels: Vec<[u8; 4]> = down.clone().flat_map(|y| across.clone().filter_map(move |x| self.pixel(x, y))).map(|[r, g, b]| [b, g, r, 0]).collect();
        let (wide, high) = (across.len() as i32, down.len() as i32);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = head(wide, high);
        let (left, top) = (x + (across.start - now.cursor.0 + half) * cell, y + (down.start - now.cursor.1 + half) * cell);
        if !pixels.is_empty() {
            SetStretchBltMode(dc, COLORONCOLOR as _);
            StretchDIBits(dc, left, top, wide * cell, high * cell, 0, 0, wide, high, pixels.as_ptr().cast(), &bmi, DIB_RGB_COLORS, SRCCOPY);
        }
        // Grid between the zoomed pixels and a box around the centre pixel.
        let grid = CreatePen(PS_SOLID, 1, 0x00404040);
        let old = SelectObject(dc, grid as _);
        for o in (1..MAGNIFIER_PIXELS).map(|i| i * cell) {
            MoveToEx(dc, x + o, y, null_mut());
            LineTo(dc, x + o, y + size);
            MoveToEx(dc, x, y + o, null_mut());
            LineTo(dc, x + size, y + o);
        }
        SelectObject(dc, old);
        DeleteObject(grid as _);
        let white = CreateSolidBrush(0x00FFFFFF);
        let (c0, c1) = (half * cell, (half + 1) * cell);
        FrameRect(dc, &RECT { left: x + c0, top: y + c0, right: x + c1 + 1, bottom: y + c1 + 1 }, white);
        FrameRect(dc, &RECT { left: x - FRAME, top: y - FRAME, right: x + size + FRAME, bottom: y + size + FRAME }, white);
        DeleteObject(white as _);
    }

    unsafe fn label_size(&self, look: &Look, text: &str) -> (i32, i32) {
        let old = SelectObject(self.dc, look.font as _);
        let w = wide(text);
        let mut sz = SIZE { cx: 0, cy: 0 };
        GetTextExtentPoint32W(self.dc, w.as_ptr(), w.len() as i32 - 1, &mut sz);
        SelectObject(self.dc, old);
        let pad = look.px(8);
        (sz.cx + pad, sz.cy + pad)
    }

    unsafe fn draw_label(&self, look: &Look, (text, at): &(String, Rect)) {
        let (dc, pad) = (self.dc, look.px(8) / 2);
        let rc = RECT { left: at.x, top: at.y, right: at.x + at.w, bottom: at.y + at.h };
        let bg = CreateSolidBrush(0x00202020);
        FillRect(dc, &rc, bg);
        DeleteObject(bg as _);
        let old = SelectObject(dc, look.font as _);
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, 0x00FFFFFF);
        let w = wide(text);
        // (No text goes beyond its box, which is what is drawn again.)
        ExtTextOutW(dc, at.x + pad, at.y + pad, ETO_CLIPPED, &rc, w.as_ptr(), w.len() as u32 - 1, std::ptr::null());
        SelectObject(dc, old);
    }

    /// The picture as it is now (R,G,B).
    pub unsafe fn shows(&self, x: i32, y: i32) -> [u8; 3] {
        GdiFlush();
        let at = self.bits.add((y as usize * self.w as usize + x as usize) * 4);
        [*at.add(2), *at.add(1), *at]
    }
}

impl Drop for Paint {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap as _);
            DeleteDC(self.dc);
        }
    }
}

/// 32 bits for each pixel, the top row first.
fn head(w: i32, h: i32) -> BITMAPINFOHEADER {
    // SAFETY: numbers alone.
    let zero: BITMAPINFOHEADER = unsafe { std::mem::zeroed() };
    BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB as _, ..zero }
}

/// Copies pixels with red and blue in each other's place, a fifth darker.
fn darker(from: &[u8], to: &mut [u8]) {
    for (to, &[r, g, b, _]) in to.as_chunks_mut::<4>().0.iter_mut().zip(from.as_chunks::<4>().0) {
        *to = [dim_value(b), dim_value(g), dim_value(r), 255];
    }
}

unsafe fn region_of(places: &[Rect]) -> HRGN {
    let all = CreateRectRgn(0, 0, 0, 0);
    for r in places {
        let one = CreateRectRgn(r.x, r.y, r.x + r.w, r.y + r.h);
        CombineRgn(all, all, one, RGN_OR);
        DeleteObject(one as _);
    }
    all
}

/// Where one looks another than the other.
fn differs(before: &Shown, now: &Shown, all: Rect) -> Vec<Rect> {
    let mut places = Vec::new();
    if before.area != now.area {
        for (one, other) in [(before.area, now.area), (now.area, before.area)] {
            let Some(one) = one else { continue };
            places.extend(edges(one));
            places.extend(other.map_or(vec![one], |other| without(one, other)));
        }
    }
    if before.name != now.name {
        places.extend([&before.name, &now.name].into_iter().flatten().map(|(_, at)| *at));
    }
    if before.lines != now.lines {
        for (x, y) in [before.lines, now.lines].into_iter().flatten() {
            places.extend([Rect { y, h: 1, ..all }, Rect { x, w: 1, ..all }]);
        }
    }
    if (before.cursor, before.zoom, &before.info) != (now.cursor, now.zoom, &now.info) {
        places.extend([before, now].into_iter().flat_map(|s| [around(s.zoom), s.info.1]));
    }
    if before.help != now.help {
        places.extend([before.help.1, now.help.1]);
    }
    places
}

/// With its frame.
fn around(r: Rect) -> Rect {
    Rect { x: r.x - FRAME, y: r.y - FRAME, w: r.w + 2 * FRAME, h: r.h + 2 * FRAME }
}

/// The frame of an area: a pixel in it, and one around it.
fn edges(area: Rect) -> [Rect; 4] {
    let (all, wide) = (around(area), 2 * FRAME);
    [Rect { h: wide, ..all }, Rect { y: all.y + all.h - wide, h: wide, ..all }, Rect { w: wide, ..all }, Rect { x: all.x + all.w - wide, w: wide, ..all }]
}

/// The parts of one that aren't in the other: above it, below it, and on both sides.
fn without(one: Rect, other: Rect) -> Vec<Rect> {
    let Some(both) = one.intersect(&other) else { return vec![one] };
    let (right, bottom) = (both.x + both.w, both.y + both.h);
    let beside = Rect { y: both.y, h: both.h, ..one };
    let parts = [
        Rect { h: both.y - one.y, ..one },
        Rect { y: bottom, h: one.y + one.h - bottom, ..one },
        Rect { w: both.x - one.x, ..beside },
        Rect { x: right, w: one.x + one.w - right, ..beside },
    ];
    parts.into_iter().filter(|r| r.w > 0 && r.h > 0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Rect = Rect { x: 0, y: 0, w: 900, h: 600 };

    fn screens() -> RgbaImage {
        RgbaImage::from_fn(ALL.w as u32, ALL.h as u32, |x, y| image::Rgba([(x * 7 + y) as u8, (y * 5 + x / 3) as u8, (x ^ y) as u8, 255]))
    }

    unsafe fn all_of(paint: &Paint) -> Vec<u8> {
        GdiFlush();
        std::slice::from_raw_parts(paint.bits, (ALL.w * ALL.h * 4) as usize).chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect()
    }

    /// After each move the picture is the same as one that is drawn whole, and nothing else than the places that are
    /// told has changed.
    #[test]
    fn what_changed_is_enough() {
        let (img, origin) = (screens(), Rect { x: -300, y: 40, ..ALL });
        let on = |cursor| Look::on(vec![(Rect { w: 500, ..ALL }, 96), (Rect { x: 500, w: 400, ..ALL }, 144)], cursor);
        let area = |x, y, w, h| Some(Rect { x, y, w, h });
        let long = vec!["Drag = area", "Click = window", "F = this screen", "Enter = everything", "Esc = cancel"];
        // The pointer, the area, whether it's dragged, and the help.
        let steps = [
            ((100, 100), None, false, 5),
            ((101, 100), None, false, 5),
            ((250, 20), area(200, 0, 300, 400), false, 5),
            ((260, 30), area(200, 0, 300, 400), false, 5),
            ((600, 300), area(550, 250, 350, 350), false, 5),
            ((600, 300), area(600, 300, 1, 1), true, 5),
            ((700, 420), area(600, 300, 101, 121), true, 5),
            ((700, 420), area(600, 300, 101, 121), true, 2),
            ((650, 500), area(600, 300, 51, 201), true, 2),
            ((20, 10), area(20, 10, 581, 291), true, 2),
            ((899, 599), area(600, 300, 300, 300), true, 2),
            ((0, 0), area(0, 0, 900, 600), false, 5),
            ((0, 0), None, false, 5),
            ((-50, 700), None, false, 5),
        ];
        unsafe {
            let mut paint = Paint::new(&img, origin).unwrap();
            let mut before = vec![0; (ALL.w * ALL.h * 3) as usize];
            for (n, (cursor, area, drags, keys)) in steps.into_iter().enumerate() {
                let look = on(cursor);
                let state = State { look: &look, cursor, area, lines: !drags, help: long[..keys].to_vec() };
                let places = paint.draw(&state);
                let mut whole = Paint::new(&img, origin).unwrap();
                whole.draw(&state);
                let (now, right) = (all_of(&paint), all_of(&whole));
                assert!(now == right, "step {n}");
                for (i, (a, b)) in before.chunks(3).zip(now.chunks(3)).enumerate() {
                    let (x, y) = (i as i32 % ALL.w, i as i32 / ALL.w);
                    assert!(a == b || places.iter().any(|r| r.contains(x, y)), "step {n}: {x} {y}");
                }
                let told: i32 = places.iter().map(|r| r.w * r.h).sum();
                assert!(n != 1 || told < ALL.w * ALL.h / 4, "a small move draws {told} pixels");
                assert!(paint.draw(&state).is_empty(), "nothing has changed");
                before = now;
            }
        }
    }

    /// The area is as it is on the screen, the rest darker.
    #[test]
    fn the_area_is_bright() {
        let img = screens();
        let look = Look::on(vec![(ALL, 96)], (400, 300));
        unsafe {
            let mut paint = Paint::new(&img, ALL).unwrap();
            paint.draw(&State { look: &look, cursor: (400, 300), area: Some(Rect { x: 300, y: 200, w: 101, h: 101 }), lines: false, help: vec!["Esc = cancel"] });
            let was = |x: u32, y: u32| [img[(x, y)][0], img[(x, y)][1], img[(x, y)][2]];
            for (x, y) in [(302, 202), (350, 250), (398, 298)] {
                assert_eq!(paint.shows(x, y), was(x as u32, y as u32));
            }
            for (x, y) in [(100, 500), (298, 250), (402, 210), (350, 302), (899, 599)] {
                assert_eq!(paint.shows(x, y), was(x as u32, y as u32).map(dim_value));
            }
        }
    }

    /// Near the top of the screen, the size of the area is where the help is.
    #[test]
    fn the_size_is_over_the_help() {
        let img = screens();
        let look = Look::on(vec![(ALL, 96)], (850, 550));
        unsafe {
            let size_in = |help| {
                let mut paint = Paint::new(&img, ALL).unwrap();
                paint.draw(&State { look: &look, cursor: (850, 550), area: Some(Rect { x: 500, y: 60, w: 350, h: 490 }), lines: false, help });
                let Shown { name, help, .. } = paint.shown.take().unwrap();
                let at = name.unwrap().1;
                let pixels: Vec<_> = (at.y..at.y + at.h).flat_map(|y| (at.x..at.x + at.w).map(move |x| (x, y))).map(|(x, y)| paint.shows(x, y)).collect();
                (pixels, at.intersect(&help.1).is_some())
            };
            let (alone, under) = size_in(vec!["Esc"]);
            assert!(!under, "the short help is beside the size");
            let (size, under) = size_in(vec!["Drag = area", "Click = window", "F = this screen", "Enter = everything", "Esc = cancel"]);
            assert!(under, "the help is where the size is");
            assert!(size == alone, "the help covers the size");
        }
    }
}
