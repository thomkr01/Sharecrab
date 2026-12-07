//! The colour picker: a rainbow circle that opens a panel with a colour wheel, brightness and
//! opacity, a box that reads every common way of writing a colour (hex, rgb, hsl, hsv, names),
//! and the recent and favourite colours.

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};

/// Most recent colours kept, and most favourites.
pub const MAX_RECENT: usize = 12;
pub const MAX_FAVORITES: usize = 24;

/// Previews (pictures of the app) show the panel open.
pub static PREVIEW_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The panel's state while it's open (kept by egui between frames).
#[derive(Clone, Default)]
struct PickState {
    hsva: [f32; 4],
    text: String,
    text_bad: bool,
    open: bool,
    /// The colour when the panel opened (a changed one goes to the recent colours on closing).
    start: Option<Color32>,
    /// The colour last shown, to notice a change made elsewhere (a swatch click).
    last: Option<Color32>,
}

/// The rainbow circle and its panel. Returns true when the colour changed.
pub fn button(ui: &mut Ui, color: &mut Color32, recent: &mut Vec<Color32>, favorites: &mut Vec<Color32>) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    paint_button(ui.painter(), rect, *color, resp.hovered());
    let resp = resp.on_hover_text("More colours: a colour wheel, opacity, hex, RGB or HSL, and your recent and favourite colours");
    let id = resp.id.with("colour-panel");
    let mut st: PickState = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let mut popup = egui::Popup::from_toggle_button_response(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).width(256.0);
    if PREVIEW_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
        popup = popup.open_memory(egui::SetOpenCommand::Bool(true));
    }
    let open = popup.is_open() || PREVIEW_OPEN.load(std::sync::atomic::Ordering::Relaxed);
    let mut changed = false;
    if open {
        if !st.open || st.last != Some(*color) {
            // Opened, or changed elsewhere: start from the colour as it is.
            st.hsva = to_hsva(*color);
            st.text = hex(*color);
            st.text_bad = false;
            if !st.open {
                st.start = Some(*color);
            }
        }
        st.open = true;
        popup.show(|ui| {
            changed = panel(ui, &mut st, color, recent, favorites);
        });
        st.last = Some(*color);
    } else if st.open {
        // Closed: a new colour goes to the front of the recent ones.
        st.open = false;
        if st.start.is_some_and(|s| s != *color) {
            remember(recent, *color);
        }
    }
    ui.data_mut(|d| d.insert_temp(id, st));
    changed
}

/// Put a colour first among the recent ones.
pub fn remember(recent: &mut Vec<Color32>, c: Color32) {
    recent.retain(|&r| r != c);
    recent.insert(0, c);
    recent.truncate(MAX_RECENT);
}

fn paint_button(p: &egui::Painter, rect: Rect, color: Color32, hover: bool) {
    let c = rect.center();
    let r = rect.width() / 2.0 - 1.0;
    // A ring of every hue around the colour in use.
    let mut mesh = egui::Mesh::default();
    let n = 48;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let a = t * std::f32::consts::TAU;
        let col = from_hsva([t, 1.0, 1.0, 1.0]);
        let dir = Vec2::new(a.cos(), -a.sin());
        mesh.colored_vertex(c + dir * r, col);
        mesh.colored_vertex(c + dir * (r * 0.55), col);
        if i > 0 {
            let k = (i * 2) as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k + 1, k);
        }
    }
    p.add(egui::Shape::mesh(mesh));
    checker(p, Rect::from_center_size(c, Vec2::splat(r * 1.1)).intersect(rect), 3.0, Some(r * 0.55));
    p.circle_filled(c, r * 0.55, color);
    if hover {
        p.circle_stroke(c, r + 0.5, Stroke::new(1.0, Color32::WHITE));
    }
}

/// A grey checkerboard (what shows through a see-through colour), in a circle when given.
fn checker(p: &egui::Painter, rect: Rect, cell: f32, circle: Option<f32>) {
    let (cols, rows) = ((rect.width() / cell).ceil() as i32, (rect.height() / cell).ceil() as i32);
    for y in 0..rows {
        for x in 0..cols {
            let r = Rect::from_min_size(rect.min + Vec2::new(x as f32 * cell, y as f32 * cell), Vec2::splat(cell)).intersect(rect);
            if let Some(rad) = circle {
                if r.center().distance(rect.center()) > rad {
                    continue;
                }
            }
            let g = if (x + y) % 2 == 0 { 200 } else { 140 };
            p.rect_filled(r, CornerRadius::ZERO, Color32::from_gray(g));
        }
    }
}

/// The panel. Returns true when the colour changed.
fn panel(ui: &mut Ui, st: &mut PickState, color: &mut Color32, recent: &mut Vec<Color32>, favorites: &mut Vec<Color32>) -> bool {
    let mut changed = false;
    let weak = ui.visuals().weak_text_color();
    // The colour as it was and as it is now, the text box and the favourite star.
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::new(44.0, 26.0), Sense::hover());
        checker(ui.painter(), r, 6.0, None);
        let half = r.width() / 2.0;
        ui.painter().rect_filled(Rect::from_min_size(r.min, Vec2::new(half, r.height())), CornerRadius::ZERO, st.start.unwrap_or(*color));
        ui.painter().rect_filled(Rect::from_min_size(r.min + Vec2::new(half, 0.0), Vec2::new(half, r.height())), CornerRadius::ZERO, *color);
        let edit = egui::TextEdit::singleline(&mut st.text).desired_width(150.0).hint_text("#FF8800, rgb(255 136 0), hsl(32 100% 50%), orange");
        let edit = if st.text_bad { edit.text_color(Color32::from_rgb(0xE5, 0x73, 0x73)) } else { edit };
        let r = ui.add(edit).on_hover_text("Type a colour: hex (#F80, #FF8800, #FF880080), rgb(255, 136, 0), rgba(…, 0.5), hsl(32, 100%, 50%), hsv(32, 100%, 100%), a name, or three numbers");
        if r.changed() {
            match parse(&st.text) {
                Some(c) => {
                    *color = c;
                    st.hsva = to_hsva(c);
                    st.text_bad = false;
                    changed = true;
                }
                None => st.text_bad = !st.text.trim().is_empty(),
            }
        }
        let fav = favorites.contains(color);
        let star = if fav { "★" } else { "☆" };
        if ui.button(star).on_hover_text(if fav { "Remove from favourites" } else { "Add to favourites" }).clicked() {
            if fav {
                favorites.retain(|c| c != color);
            } else {
                favorites.push(*color);
                if favorites.len() > MAX_FAVORITES {
                    favorites.remove(0);
                }
            }
        }
    });
    ui.add_space(6.0);

    // The wheel: hue around, strength out from the middle.
    let d = 236.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(d), Sense::click_and_drag());
    let c = rect.center();
    let rad = d / 2.0 - 4.0;
    let [h, s, v, a] = st.hsva;
    paint_wheel(ui.painter(), c, rad, v);
    if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked() || resp.is_pointer_button_down_on()) {
        let q = p - c;
        st.hsva[0] = (-q.y).atan2(q.x).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
        st.hsva[1] = (q.length() / rad).clamp(0.0, 1.0);
        if st.hsva[2] < 0.05 {
            // Picking a colour on the wheel while black: show it.
            st.hsva[2] = 1.0;
        }
        changed = true;
    }
    let ang = st.hsva[0] * std::f32::consts::TAU;
    let mark = c + Vec2::new(ang.cos(), -ang.sin()) * st.hsva[1] * rad;
    ui.painter().circle_stroke(mark, 6.0, Stroke::new(2.0, Color32::WHITE));
    ui.painter().circle_stroke(mark, 7.5, Stroke::new(1.0, Color32::BLACK));
    let _ = (h, s);

    // Brightness and opacity.
    ui.add_space(4.0);
    let bar = |ui: &mut Ui, label: &str, value: &mut f32, paint: &dyn Fn(&egui::Painter, Rect)| -> bool {
        ui.label(egui::RichText::new(label).small().color(weak));
        let (r, resp) = ui.allocate_exact_size(Vec2::new(d, 16.0), Sense::click_and_drag());
        paint(ui.painter(), r);
        ui.painter().rect_stroke(r, CornerRadius::same(3), Stroke::new(1.0, Color32::from_gray(90)), StrokeKind::Outside);
        let mut moved = false;
        if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked() || resp.is_pointer_button_down_on()) {
            *value = ((p.x - r.left()) / r.width()).clamp(0.0, 1.0);
            moved = true;
        }
        let x = r.left() + *value * r.width();
        ui.painter().rect_stroke(Rect::from_center_size(Pos2::new(x, r.center().y), Vec2::new(6.0, 20.0)), CornerRadius::same(2), Stroke::new(2.0, Color32::WHITE), StrokeKind::Middle);
        moved
    };
    let [h, s, _, _] = st.hsva;
    let mut v = st.hsva[2];
    if bar(ui, "Brightness", &mut v, &|p, r| gradient(p, r, from_hsva([h, s, 0.0, 1.0]), from_hsva([h, s, 1.0, 1.0]))) {
        st.hsva[2] = v;
        changed = true;
    }
    let v = st.hsva[2];
    let mut alpha = st.hsva[3];
    if bar(ui, "Opacity", &mut alpha, &|p, r| {
        checker(p, r, 8.0, None);
        gradient(p, r, from_hsva([h, s, v, 0.0]), from_hsva([h, s, v, 1.0]));
    }) {
        st.hsva[3] = alpha;
        changed = true;
    }
    let _ = a;

    if changed {
        let c = from_hsva(st.hsva);
        if c != *color || parse(&st.text) != Some(c) {
            *color = c;
            // The text follows unless it's what was just typed.
            if parse(&st.text) != Some(c) {
                st.text = hex(c);
                st.text_bad = false;
            }
        }
    }

    // The colour written every way, to copy.
    ui.add_space(4.0);
    let [r8, g8, b8, a8] = color.to_srgba_unmultiplied();
    let (hh, ss, ll) = rgb_to_hsl(r8 as f32 / 255.0, g8 as f32 / 255.0, b8 as f32 / 255.0);
    ui.label(
        egui::RichText::new(format!(
            "{}   rgb({r8}, {g8}, {b8})   hsl({:.0}, {:.0}%, {:.0}%)   opacity {:.0}%",
            hex(*color),
            hh * 360.0,
            ss * 100.0,
            ll * 100.0,
            a8 as f32 / 2.55
        ))
        .small()
        .color(weak),
    );

    // Recent and favourite colours.
    let mut pick: Option<Color32> = None;
    if !recent.is_empty() {
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Recent").small().color(weak));
        ui.horizontal_wrapped(|ui| {
            for &c in recent.iter() {
                if swatch(ui, c, c == *color).clicked() {
                    pick = Some(c);
                }
            }
        });
    }
    ui.add_space(4.0);
    ui.label(egui::RichText::new("Favourites").small().color(weak));
    ui.horizontal_wrapped(|ui| {
        let mut remove = None;
        for (i, &c) in favorites.iter().enumerate() {
            let r = swatch(ui, c, c == *color).on_hover_text("Right-click to remove");
            if r.clicked() {
                pick = Some(c);
            }
            if r.secondary_clicked() {
                remove = Some(i);
            }
        }
        if let Some(i) = remove {
            favorites.remove(i);
        }
        if favorites.is_empty() {
            ui.label(egui::RichText::new("☆ adds the colour in use").small().color(weak));
        }
    });
    if let Some(c) = pick {
        *color = c;
        st.hsva = to_hsva(c);
        st.text = hex(c);
        st.text_bad = false;
        changed = true;
    }
    changed
}

fn swatch(ui: &mut Ui, c: Color32, on: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
    checker(ui.painter(), r.shrink(1.0), 4.0, None);
    ui.painter().rect_filled(r.shrink(1.0), CornerRadius::same(3), c);
    let edge = if on { ui.visuals().selection.bg_fill } else if resp.hovered() { Color32::WHITE } else { Color32::from_gray(70) };
    ui.painter().rect_stroke(r, CornerRadius::same(4), Stroke::new(if on { 2.0 } else { 1.0 }, edge), StrokeKind::Inside);
    resp
}

fn paint_wheel(p: &egui::Painter, c: Pos2, rad: f32, v: f32) {
    let mut mesh = egui::Mesh::default();
    let (rings, segs) = (12u32, 96u32);
    mesh.colored_vertex(c, from_hsva([0.0, 0.0, v, 1.0]));
    for ring in 1..=rings {
        let s = ring as f32 / rings as f32;
        for k in 0..segs {
            let t = k as f32 / segs as f32;
            let a = t * std::f32::consts::TAU;
            mesh.colored_vertex(c + Vec2::new(a.cos(), -a.sin()) * rad * s, from_hsva([t, s, v, 1.0]));
        }
    }
    let at = |ring: u32, k: u32| if ring == 0 { 0 } else { 1 + (ring - 1) * segs + (k % segs) };
    for ring in 0..rings {
        for k in 0..segs {
            if ring == 0 {
                mesh.add_triangle(0, at(1, k), at(1, k + 1));
            } else {
                mesh.add_triangle(at(ring, k), at(ring + 1, k), at(ring + 1, k + 1));
                mesh.add_triangle(at(ring, k), at(ring + 1, k + 1), at(ring, k + 1));
            }
        }
    }
    p.add(egui::Shape::mesh(mesh));
    p.circle_stroke(c, rad, Stroke::new(1.0, Color32::from_gray(80)));
}

/// Left to right from one colour to another.
fn gradient(p: &egui::Painter, r: Rect, from: Color32, to: Color32) {
    let mut mesh = egui::Mesh::default();
    let n = 32;
    let (a, b) = (from.to_srgba_unmultiplied(), to.to_srgba_unmultiplied());
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let mix = |k: usize| (a[k] as f32 + (b[k] as f32 - a[k] as f32) * t).round() as u8;
        let col = Color32::from_rgba_unmultiplied(mix(0), mix(1), mix(2), mix(3));
        let x = r.left() + t * r.width();
        mesh.colored_vertex(Pos2::new(x, r.top()), col);
        mesh.colored_vertex(Pos2::new(x, r.bottom()), col);
        if i > 0 {
            let k = (i * 2) as u32;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k + 1, k);
        }
    }
    p.add(egui::Shape::mesh(mesh));
}

// ------------------------------------------------------------ colour arithmetic and reading

/// Hue, saturation, value and alpha (all 0..1) of a colour.
fn to_hsva(c: Color32) -> [f32; 4] {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    let (h, s, v) = rgb_to_hsv(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    [h, s, v, a as f32 / 255.0]
}

fn from_hsva([h, s, v, a]: [f32; 4]) -> Color32 {
    let (r, g, b) = hsv_to_rgb(h, s, v);
    let q = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(q(r), q(g), q(b), q(a))
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h6 = h.rem_euclid(1.0) * 6.0;
    let i = h6.floor();
    let f = h6 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as i32 % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = hue(r, g, b, max, d);
    (h, if max > 0.0 { d / max } else { 0.0 }, max)
}

fn hue(r: f32, g: f32, b: f32, max: f32, d: f32) -> f32 {
    if d <= 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    }
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let l = (max + min) / 2.0;
    let s = if d <= 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    (hue(r, g, b, max, d), s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    // Through HSV: the same colour, written the other way.
    let v = l + s * l.min(1.0 - l);
    let sv = if v > 0.0 { 2.0 * (1.0 - l / v) } else { 0.0 };
    hsv_to_rgb(h, sv, v)
}

/// "#RRGGBB", or "#RRGGBBAA" when it's see-through.
pub fn hex(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

const NAMES: &[(&str, [u8; 3])] = &[
    ("black", [0, 0, 0]),
    ("white", [255, 255, 255]),
    ("red", [255, 0, 0]),
    ("green", [0, 128, 0]),
    ("lime", [0, 255, 0]),
    ("blue", [0, 0, 255]),
    ("yellow", [255, 255, 0]),
    ("orange", [255, 165, 0]),
    ("purple", [128, 0, 128]),
    ("violet", [238, 130, 238]),
    ("pink", [255, 192, 203]),
    ("magenta", [255, 0, 255]),
    ("fuchsia", [255, 0, 255]),
    ("cyan", [0, 255, 255]),
    ("aqua", [0, 255, 255]),
    ("teal", [0, 128, 128]),
    ("navy", [0, 0, 128]),
    ("maroon", [128, 0, 0]),
    ("olive", [128, 128, 0]),
    ("brown", [165, 42, 42]),
    ("gold", [255, 215, 0]),
    ("silver", [192, 192, 192]),
    ("gray", [128, 128, 128]),
    ("grey", [128, 128, 128]),
    ("indigo", [75, 0, 130]),
    ("coral", [255, 127, 80]),
    ("salmon", [250, 128, 114]),
    ("turquoise", [64, 224, 208]),
    ("beige", [245, 245, 220]),
    ("crimson", [220, 20, 60]),
];

/// Read a colour written any common way: #RGB, #RGBA, #RRGGBB, #RRGGBBAA (with or without #, or
/// 0x), rgb()/rgba(), hsl()/hsla(), hsv()/hsb(), a colour name, "transparent", or three or four
/// numbers (0-255, or percentages; opacity 0-1, a percentage or 0-255).
pub fn parse(text: &str) -> Option<Color32> {
    let s = text.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if s == "transparent" {
        return Some(Color32::TRANSPARENT);
    }
    if let Some((_, [r, g, b])) = NAMES.iter().find(|(n, _)| *n == s) {
        return Some(Color32::from_rgb(*r, *g, *b));
    }
    let hexpart = s.strip_prefix('#').or_else(|| s.strip_prefix("0x")).unwrap_or(&s);
    if matches!(hexpart.len(), 3 | 4 | 6 | 8) && hexpart.chars().all(|c| c.is_ascii_hexdigit()) && (s.starts_with('#') || s.starts_with("0x") || hexpart.chars().any(|c| c.is_ascii_alphabetic()) || hexpart.len() >= 6) {
        let digits: Vec<u8> = hexpart.chars().map(|c| c.to_digit(16).unwrap_or(0) as u8).collect();
        let v: Vec<u8> = if digits.len() <= 4 { digits.iter().map(|d| d * 17).collect() } else { digits.chunks(2).map(|p| p[0] * 16 + p[1]).collect() };
        return Some(Color32::from_rgba_unmultiplied(v[0], v[1], v[2], v.get(3).copied().unwrap_or(255)));
    }
    let (name, inner) = match s.find('(') {
        Some(i) if s.ends_with(')') => (s[..i].trim(), &s[i + 1..s.len() - 1]),
        Some(_) => return None,
        None => ("", s.as_str()),
    };
    let parts: Vec<&str> = inner.split(|c: char| c == ',' || c == '/' || c == ';' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    // A number, and whether it was a percentage.
    let num = |p: &str| -> Option<(f32, bool)> {
        match p.strip_suffix('%') {
            Some(x) => Some((x.parse().ok()?, true)),
            None => Some((p.trim_end_matches("deg").trim_end_matches('°').parse().ok()?, false)),
        }
    };
    let alpha = |p: Option<&str>| -> Option<f32> {
        match p {
            None => Some(1.0),
            Some(p) => {
                let (v, pct) = num(p)?;
                Some(if pct { v / 100.0 } else if v > 1.0 { v / 255.0 } else { v }.clamp(0.0, 1.0))
            }
        }
    };
    // A share (0..1): a percentage, a fraction, or 0..100.
    let share = |p: &str| -> Option<f32> {
        let (v, pct) = num(p)?;
        Some(if pct || v > 1.0 { v / 100.0 } else { v }.clamp(0.0, 1.0))
    };
    let a = alpha(parts.get(3).copied())?;
    let q = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    match name {
        "" | "rgb" | "rgba" => {
            let ch = |p: &str| -> Option<u8> {
                let (v, pct) = num(p)?;
                Some((if pct { v * 2.55 } else { v }).round().clamp(0.0, 255.0) as u8)
            };
            Some(Color32::from_rgba_unmultiplied(ch(parts[0])?, ch(parts[1])?, ch(parts[2])?, q(a)))
        }
        "hsl" | "hsla" => {
            let (r, g, b) = hsl_to_rgb(num(parts[0])?.0 / 360.0, share(parts[1])?, share(parts[2])?);
            Some(Color32::from_rgba_unmultiplied(q(r), q(g), q(b), q(a)))
        }
        "hsv" | "hsva" | "hsb" | "hsba" => {
            let (r, g, b) = hsv_to_rgb(num(parts[0])?.0 / 360.0, share(parts[1])?, share(parts[2])?);
            Some(Color32::from_rgba_unmultiplied(q(r), q(g), q(b), q(a)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(c: Color32) -> [u8; 4] {
        c.to_srgba_unmultiplied()
    }

    /// Equal within one step (see-through colours are kept premultiplied, which rounds).
    fn near(a: [u8; 4], b: [u8; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (*x as i32 - y as i32).abs() <= 1)
    }

    #[test]
    fn reads_every_way_of_writing_a_colour() {
        let orange = [255, 136, 0, 255];
        for t in ["#FF8800", "#f80", "ff8800", "0xFF8800", "rgb(255, 136, 0)", "rgb(255 136 0)", "255, 136, 0", "255 136 0", "rgb(100%, 53.33%, 0%)", "hsl(32, 100%, 50%)", "hsv(32 100% 100%)", "hsb(32, 1, 1)"] {
            let c = parse(t).unwrap_or_else(|| panic!("{t} not read"));
            let got = rgba(c);
            assert!(got.iter().zip(orange).all(|(a, b)| (*a as i32 - b as i32).abs() <= 1), "{t}: {got:?}");
        }
        assert!(near(rgba(parse("#FF880080").unwrap()), [255, 136, 0, 128]));
        assert!(near(rgba(parse("#f808").unwrap()), [255, 136, 0, 136]));
        assert_eq!(rgba(parse("rgba(255, 136, 0, 0.5)").unwrap())[3], 128);
        assert_eq!(rgba(parse("rgb(255 136 0 / 50%)").unwrap())[3], 128);
        assert!(near(rgba(parse("hsla(0, 100%, 50%, 0.25)").unwrap()), [255, 0, 0, 64]));
        assert_eq!(rgba(parse("Navy").unwrap()), [0, 0, 128, 255]);
        assert_eq!(rgba(parse("transparent").unwrap())[3], 0);
        for bad in ["", "#12", "rgb(1,2)", "nonsense", "hsl(1,2,3,4,5)", "#GGGGGG"] {
            assert!(parse(bad).is_none(), "{bad} read");
        }
    }

    #[test]
    fn colours_go_round_unchanged() {
        for c in [Color32::from_rgb(229, 57, 53), Color32::from_rgb(0, 0, 0), Color32::from_rgb(255, 255, 255), Color32::from_rgba_unmultiplied(30, 136, 229, 100)] {
            assert!(near(rgba(from_hsva(to_hsva(c))), rgba(c)));
            assert!(near(parse(&hex(c)).map(rgba).unwrap(), rgba(c)));
        }
        let mut recent = vec![];
        for i in 0..20u8 {
            remember(&mut recent, Color32::from_rgb(i, 0, 0));
        }
        remember(&mut recent, Color32::from_rgb(5, 0, 0));
        assert_eq!(recent.len(), MAX_RECENT);
        assert_eq!(recent[0], Color32::from_rgb(5, 0, 0));
        assert_eq!(recent.iter().filter(|c| **c == Color32::from_rgb(5, 0, 0)).count(), 1);
    }
}
