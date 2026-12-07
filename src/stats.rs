//! The Stats page: every diagram (bars, lines, rings, heat maps) on one page to scroll through, in
//! as many columns as fit, sized so whole rows fill the window. Everything is worked out from the
//! history on this PC.

use crate::history::{Item, Kind};
use crate::icons;
use crate::stats_filter::{size_of, Filter, Pick};
use crate::settings::Settings;
use crate::ui::{human_size, Palette, ICONS};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontFamily, FontId, Mesh, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Span {
    Days,
    Weeks,
    #[default]
    Months,
    Years,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shape1 {
    Bars,
    Total,
}

/// What the page needs of one history item.
pub struct Rec {
    /// Days since 1970 (local time), None when the time isn't known.
    pub day: Option<i64>,
    pub hour: usize,
    pub bytes: u64,
    pub kind: usize,
    pub format: String,
    pub program: String,
    pub source: String,
    pub host: String,
    pub path: String,
    /// The same capture (name, time and size) is in the history already, in another folder: its
    /// file takes space too, but it's one capture.
    pub copy: bool,
}

#[derive(Default)]
pub struct StatsPage {
    by_space: bool,
    span: Span,
    pub filter: Filter,
    key: (usize, u64, usize),
    recs: Vec<Rec>,
}

pub const KINDS: [&str; 4] = ["Screenshots", "Videos", "GIFs and exact copies", "Other files"];
/// Sizes captures are sorted into: below so many KB, short and full name.
pub const SIZES: [(u64, &str, &str); 8] = [
    (50, "50 KB", "Under 50 KB"),
    (100, "100", "50\u{2013}100 KB"),
    (250, "250", "100\u{2013}250 KB"),
    (500, "500", "250\u{2013}500 KB"),
    (1024, "1 MB", "500 KB\u{2013}1 MB"),
    (2048, "2", "1\u{2013}2 MB"),
    (5120, "5", "2\u{2013}5 MB"),
    (u64::MAX / 1024, "more", "Over 5 MB"),
];
const OTHERS: &str = "All others";
const NO_PROGRAM: &str = "Regions and whole screens";

/// Days since 1970 of a date, and back (Howard Hinnant's civil-day formulas).
pub fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

pub fn date(day: i64) -> (i64, i64, i64) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, doy - (153 * mp + 2) / 5 + 1)
}

/// 0 = Monday.
pub fn weekday(day: i64) -> usize {
    (day + 3).rem_euclid(7) as usize
}

pub const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

pub fn day_text(day: i64) -> String {
    let (y, m, d) = date(day);
    format!("{} {d} {} {y}", WEEKDAYS[weekday(day)], MONTHS[(m - 1) as usize])
}

/// The program a capture is of, when its name says so ("firefox_AbC123xYz9.png").
pub fn program(stem: &str) -> Option<String> {
    // A name that was already taken has " (2)" behind it.
    let stem = match stem.rsplit_once(" (") {
        Some((s, n)) if n.ends_with(')') && n[..n.len() - 1].chars().all(|c| c.is_ascii_digit()) => s,
        _ => stem,
    };
    let (name, rest) = stem.rsplit_once('_')?;
    (!name.is_empty() && rest.len() == 10 && rest.chars().all(|c| c.is_ascii_alphanumeric())).then(|| name.replace('_', " "))
}

fn record(it: &Item) -> Rec {
    let n = |a: usize, b: usize| it.time.get(a..b).and_then(|t| t.parse::<i64>().ok());
    let day = match (n(0, 4), n(5, 7), n(8, 10)) {
        (Some(y), Some(m), Some(d)) if (1..=12).contains(&m) && (1..=31).contains(&d) && y > 1970 => Some(days(y, m, d)),
        _ => None,
    };
    let p = std::path::Path::new(&it.path);
    let part = |o: Option<&std::ffi::OsStr>| o.map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let host = it.url.split("://").nth(1).unwrap_or("").split('/').next().unwrap_or("").trim_start_matches("www.").to_string();
    Rec {
        day,
        hour: n(11, 13).unwrap_or(0).clamp(0, 23) as usize,
        bytes: it.bytes,
        kind: match it.kind {
            Kind::Image => 0,
            Kind::Video => 1,
            Kind::Gif => 2,
            Kind::File => 3,
        },
        format: {
            let e = part(p.extension()).to_ascii_uppercase();
            if e.is_empty() { "No ending".into() } else { e }
        },
        program: program(&part(p.file_stem())).unwrap_or_else(|| NO_PROGRAM.into()),
        source: match it.source.as_str() {
            "" => "Unknown".into(),
            "ShareX" | "Imported" => "Brought over from ShareX".into(),
            s => s.to_string(),
        },
        host,
        path: it.path.clone(),
        copy: false,
    }
}

/// Every item, with second copies of the same capture marked.
fn records(items: &[Item]) -> Vec<Rec> {
    let mut seen = std::collections::HashSet::new();
    items
        .iter()
        .map(|it| {
            let mut r = record(it);
            r.copy = it.bytes > 0 && !seen.insert((it.file_name().to_lowercase(), it.unix, it.bytes));
            r
        })
        .collect()
}

/// Totals by name, biggest first; beyond `most`, the rest is added up as one.
fn totals<'a>(list: impl Iterator<Item = (&'a str, f64)>, most: usize) -> Vec<(String, f64)> {
    let mut m: HashMap<&str, f64> = HashMap::new();
    for (k, v) in list {
        *m.entry(k).or_default() += v;
    }
    let mut v: Vec<(String, f64)> = m.into_iter().map(|(k, n)| (k.to_string(), n)).collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if v.len() > most {
        let rest: f64 = v[most - 1..].iter().map(|x| x.1).sum();
        v.truncate(most - 1);
        v.push((OTHERS.into(), rest));
    }
    v
}

/// One bar of a time diagram: its short name, full name, value, and its first and last day.
type Bucket = (String, String, f64, (i64, i64));

/// The step that shows a stretch of days with a readable number of bars.
fn step(first: i64, last: i64) -> Span {
    match last - first {
        ..=45 => Span::Days,
        46..=250 => Span::Weeks,
        251..=1100 => Span::Months,
        _ => Span::Years,
    }
}

/// Time from `today` back (to `first`, or as far as usual), in steps of `span`, without gaps.
fn buckets(recs: &[(i64, f64)], span: Span, today: i64, first: Option<i64>) -> Vec<Bucket> {
    let (ty, tm, _) = date(today);
    let index = |d: i64| -> Option<i64> {
        let (y, m, _) = date(d);
        Some(match span {
            Span::Days => today - d,
            Span::Weeks => (today - weekday(today) as i64 - (d - weekday(d) as i64)) / 7,
            Span::Months => (ty * 12 + tm) - (y * 12 + m),
            Span::Years => ty - y,
        })
        .filter(|i| *i >= 0)
    };
    let count = match span {
        _ if first.is_some() => first.and_then(index).unwrap_or(0).clamp(0, 400) + 1,
        Span::Days => 30,
        Span::Weeks => 26,
        Span::Months => 12,
        Span::Years => recs.iter().filter_map(|(d, _)| index(*d)).max().unwrap_or(0).clamp(4, 30) + 1,
    };
    let mut sums = vec![0f64; count as usize];
    for (d, v) in recs {
        if let Some(i) = index(*d).filter(|i| *i < count && *d <= today) {
            sums[i as usize] += v;
        }
    }
    (0..count)
        .rev()
        .map(|i| {
            let (short, long, range) = match span {
                Span::Days => {
                    let (_, m, d) = date(today - i);
                    (format!("{d} {}", MONTHS[(m - 1) as usize]), day_text(today - i), (today - i, today - i))
                }
                Span::Weeks => {
                    let first = today - weekday(today) as i64 - i * 7;
                    let (_, m, d) = date(first);
                    (format!("{d} {}", MONTHS[(m - 1) as usize]), format!("Week from {}", day_text(first)), (first, first + 6))
                }
                Span::Months => {
                    let k = ty * 12 + tm - 1 - i;
                    let (y, m) = (k.div_euclid(12), k.rem_euclid(12));
                    let next = k + 1;
                    let range = (days(y, m + 1, 1), days(next.div_euclid(12), next.rem_euclid(12) + 1, 1) - 1);
                    (MONTHS[m as usize].to_string(), format!("{} {y}", MONTHS[m as usize]), range)
                }
                Span::Years => ((ty - i).to_string(), (ty - i).to_string(), (days(ty - i, 1, 1), days(ty - i + 1, 1, 1) - 1)),
            };
            (short, long, sums[i as usize], range)
        })
        .collect()
}

/// Round marks for an axis up to `max`.
fn ticks(max: f64, space: bool) -> Vec<f64> {
    let max = max.max(if space { 1024.0 } else { 1.0 });
    // Space is counted in steps of 1024.
    let unit = if space { 1024f64.powi(max.log(1024.0).floor() as i32) } else { 1.0 };
    let raw = max / unit / 4.0;
    let mag = 10f64.powf(raw.log10().floor());
    let mut step = [1.0, 2.0, 5.0, 10.0].iter().map(|k| k * mag).find(|s| *s >= raw * 0.999).unwrap_or(raw) * unit;
    if !space {
        step = step.max(1.0).round();
    }
    let mut v = vec![0.0];
    while *v.last().unwrap_or(&0.0) < max - step * 1e-6 {
        v.push(v.len() as f64 * step);
    }
    v
}

fn value(v: f64, space: bool) -> String {
    if space { human_size(v.round() as u64) } else { format!("{}", v.round() as u64) }
}

fn plural(v: f64, space: bool) -> String {
    match (space, v.round() as u64) {
        (true, _) => value(v, true),
        (false, 1) => "1 capture".into(),
        (false, n) => format!("{n} captures"),
    }
}

/// Distinct colours for the parts of a ring.
fn colour(i: usize, pal: &Palette) -> Color32 {
    const C: [(u8, u8, u8); 8] = [(0, 0, 0), (0xFF, 0xB7, 0x4D), (0x81, 0xC7, 0x84), (0xE5, 0x73, 0x73), (0xBA, 0x68, 0xC8), (0x4D, 0xB6, 0xAC), (0xF0, 0x62, 0x92), (0x90, 0xA4, 0xAE)];
    if i % 8 == 0 {
        return pal.accent;
    }
    let (r, g, b) = C[i % 8];
    Color32::from_rgb(r, g, b)
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

fn small() -> FontId {
    FontId::proportional(11.0)
}

// ---------------------------------------------------------------- diagrams

/// Upright bars or a growing area, with an axis; hovering shows the value.
fn time_chart(ui: &mut Ui, pal: &Palette, b: &[Bucket], look: Shape1, space: bool) -> Option<usize> {
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click());
    let p = ui.painter_at(rect);
    let mut sum = 0.0;
    let vals: Vec<f64> = b
        .iter()
        .map(|x| {
            sum += x.2;
            if look == Shape1::Total { sum } else { x.2 }
        })
        .collect();
    let max = vals.iter().copied().fold(0.0, f64::max);
    let marks = ticks(max, space);
    let top = marks.last().copied().unwrap_or(1.0).max(1e-9);
    let left = marks.iter().map(|m| p.layout_no_wrap(value(*m, space), small(), pal.weak).size().x).fold(0.0, f32::max) + 8.0;
    let plot = Rect::from_min_max(rect.min + Vec2::new(left, 8.0), rect.max - Vec2::new(4.0, 20.0));
    let y = |v: f64| plot.bottom() - (v / top) as f32 * plot.height();
    for m in &marks {
        p.line_segment([Pos2::new(plot.left(), y(*m)), Pos2::new(plot.right(), y(*m))], Stroke::new(1.0, pal.sep));
        p.text(Pos2::new(plot.left() - 6.0, y(*m)), Align2::RIGHT_CENTER, value(*m, space), small(), pal.weak);
    }
    let n = b.len().max(1);
    let w = plot.width() / n as f32;
    let hover = resp.hover_pos().filter(|q| plot.x_range().contains(q.x)).map(|q| (((q.x - plot.left()) / w) as usize).min(n - 1));
    let x = |i: usize| plot.left() + (i as f32 + 0.5) * w;
    if look == Shape1::Bars {
        for (i, v) in vals.iter().enumerate() {
            if *v > 0.0 {
                let half = (w * 0.36).min(24.0);
                let r = Rect::from_min_max(Pos2::new(x(i) - half, y(*v).min(plot.bottom() - 2.0)), Pos2::new(x(i) + half, plot.bottom()));
                let c = if hover == Some(i) { mix(pal.accent, pal.text, 0.35) } else { pal.accent };
                p.rect_filled(r, CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, c);
            }
        }
    } else if n > 1 {
        let pts: Vec<Pos2> = vals.iter().enumerate().map(|(i, v)| Pos2::new(x(i), y(*v))).collect();
        let mut m = Mesh::default();
        for q in &pts {
            m.colored_vertex(*q, pal.accent.gamma_multiply(0.35));
            m.colored_vertex(Pos2::new(q.x, plot.bottom()), pal.accent.gamma_multiply(0.05));
        }
        for i in 0..pts.len() as u32 - 1 {
            m.add_triangle(i * 2, i * 2 + 1, i * 2 + 2);
            m.add_triangle(i * 2 + 1, i * 2 + 2, i * 2 + 3);
        }
        p.add(Shape::mesh(m));
        p.add(Shape::line(pts.clone(), Stroke::new(2.0, pal.accent)));
        for (i, q) in pts.iter().enumerate() {
            if n <= 31 || hover == Some(i) {
                p.circle_filled(*q, if hover == Some(i) { 5.0 } else { 2.5 }, pal.accent);
            }
        }
    }
    // As many names as fit.
    let widest = b.iter().map(|x| p.layout_no_wrap(x.0.clone(), small(), pal.weak).size().x).fold(1.0, f32::max) + 10.0;
    let every = ((widest / w).ceil() as usize).max(1);
    for (i, x1) in b.iter().enumerate() {
        if (n - 1 - i) % every == 0 {
            p.text(Pos2::new(x(i), plot.bottom() + 5.0), Align2::CENTER_TOP, &x1.0, small(), pal.weak);
        }
    }
    if let Some(i) = hover {
        let t = format!("{}\n{}", b[i].1, if look == Shape1::Total { format!("{} up to here", plural(vals[i], space)) } else { plural(vals[i], space) });
        let clicked = resp.clicked();
        resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text_at_pointer(t);
        if clicked {
            return Some(i);
        }
    }
    if max <= 0.0 {
        p.text(plot.center(), Align2::CENTER_CENTER, "Nothing in this time", FontId::proportional(13.0), pal.weak);
    }
    None
}

/// A ring with its names and shares beside it.
fn ring(ui: &mut Ui, pal: &Palette, parts: &[(String, f64)], space: bool, middle: &str) -> Option<usize> {
    let total: f64 = parts.iter().map(|p| p.1).sum();
    if total <= 0.0 {
        ui.label(egui::RichText::new("Nothing yet").color(pal.weak));
        return None;
    }
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click());
    let each = (rect.height() / parts.len() as f32).clamp(16.0, 24.0);
    let rows = parts.len() as f32 * each;
    let p = ui.painter_at(rect);
    let d = (rect.height() - 12.0).min(rect.width() * 0.42).clamp(60.0, 300.0);
    let c = Pos2::new(rect.left() + d / 2.0 + 6.0, rect.center().y);
    let (thick, r) = (d * 0.17, d / 2.0 - d * 0.085);
    let names = c.x + d / 2.0 + 24.0;
    let row = |i: usize| Rect::from_min_size(Pos2::new(names - 8.0, rect.center().y - rows / 2.0 + i as f32 * each), Vec2::new(rect.right() - names + 8.0, each));
    // What the pointer is on: a part of the ring or its name.
    let mut on = None;
    if let Some(q) = resp.hover_pos() {
        let v = q - c;
        if (v.length() - r).abs() < thick / 2.0 + 2.0 {
            let turn = (v.x.atan2(-v.y) as f64 / std::f64::consts::TAU).rem_euclid(1.0) * total;
            let mut a = 0.0;
            on = parts.iter().position(|x| {
                a += x.1;
                turn < a
            });
        } else {
            on = (0..parts.len()).find(|i| row(*i).contains(q));
        }
    }
    // The colours meet exactly: one mesh, each part from its start angle to its end angle, worked
    // out from the running total (the last ends at exactly a full turn, where the first starts).
    // Neighbours share the very same edge points, so there's no gap and no overlap; only the
    // ring's outer and inner rims get a soft edge, a pixel wide.
    let spans = ring_spans(&parts.iter().map(|x| x.1).collect::<Vec<_>>());
    let feather = 1.0 / ui.ctx().pixels_per_point();
    let colours: Vec<(usize, f64, f64, f32, Color32)> = spans
        .iter()
        .map(|&(i, a, b)| (i, a, b, if on == Some(i) { thick + 6.0 } else { thick }, colour(i, pal)))
        .collect();
    p.add(Shape::mesh(ring_mesh(c, r, &colours, feather)));
    let (big, below) = match on {
        Some(i) => (format!("{:.0} %", parts[i].1 * 100.0 / total), value(parts[i].1, space)),
        None => (value(total, space), middle.to_string()),
    };
    p.text(c - Vec2::new(0.0, 7.0), Align2::CENTER_CENTER, big, FontId::proportional((d * 0.11).clamp(13.0, 24.0)), pal.text);
    p.text(c + Vec2::new(0.0, 13.0), Align2::CENTER_CENTER, below, small(), pal.weak);
    for (i, (name, v)) in parts.iter().enumerate() {
        let q = row(i);
        if on == Some(i) {
            p.rect_filled(q, CornerRadius::same(4), pal.hover);
        }
        let font = FontId::proportional(13.0);
        let y = q.center().y + icons::cap_offset(&p, &font);
        p.rect_filled(Rect::from_center_size(Pos2::new(names + 5.0, y), Vec2::splat(10.0)), CornerRadius::same(3), colour(i, pal));
        let share = format!("{}   {:.0} %", value(*v, space), v * 100.0 / total);
        let wr = p.text(Pos2::new(q.right() - 6.0, q.center().y), Align2::RIGHT_CENTER, share, font.clone(), pal.weak);
        fitted(&p, Pos2::new(names + 18.0, q.center().y), name, font, pal.text, wr.left() - names - 26.0);
    }
    let i = on?;
    let clicked = resp.clicked();
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text_at_pointer(&parts[i].0);
    clicked.then_some(i)
}

fn fitted(p: &egui::Painter, at: Pos2, text: &str, font: FontId, color: Color32, room: f32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(20.0));
    let g = p.layout_job(job);
    p.galley(Pos2::new(at.x, at.y - g.size().y / 2.0), g, color);
}

/// Lying bars, one per name. Gives back the one that was clicked.
fn bars(ui: &mut Ui, pal: &Palette, parts: &[(String, f64)], space: bool, coloured: bool, hint: Option<&str>) -> Option<usize> {
    let max = parts.iter().map(|p| p.1).fold(0.0, f64::max);
    if max <= 0.0 {
        ui.label(egui::RichText::new("Nothing yet").color(pal.weak));
        return None;
    }
    let total: f64 = parts.iter().map(|p| p.1).sum();
    let names = (ui.available_width() * 0.36).min(230.0);
    let mut hit = None;
    let each = (ui.available_height() / parts.len() as f32).clamp(18.0, 34.0);
    let thick = (each * 0.52).clamp(9.0, 16.0);
    for (i, (name, v)) in parts.iter().enumerate() {
        let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), each), Sense::click());
        let p = ui.painter_at(r);
        if resp.hovered() {
            p.rect_filled(r, CornerRadius::same(4), pal.hover);
        }
        let font = FontId::proportional(13.0);
        fitted(&p, Pos2::new(r.left() + 4.0, r.center().y), name, font.clone(), pal.text, names - 10.0);
        let room = (r.width() - names - 64.0).max(20.0);
        let full = Rect::from_min_size(Pos2::new(r.left() + names, r.center().y - thick / 2.0), Vec2::new(room, thick));
        p.rect_filled(full, CornerRadius::same(4), pal.tile);
        let bar = Rect::from_min_size(full.min, Vec2::new((room * (*v / max) as f32).max(3.0), thick));
        p.rect_filled(bar, CornerRadius::same(4), if coloured { colour(i, pal) } else { pal.accent });
        p.text(Pos2::new(full.right() + 8.0, r.center().y), Align2::LEFT_CENTER, value(*v, space), font, pal.weak);
        let tip = match hint {
            Some(h) => format!("{name}\n{}\n{h}", value(*v, space)),
            None => format!("{name}\n{} ({:.1} %)", plural(*v, space), v * 100.0 / total),
        };
        let clicked = resp.clicked();
        resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text_at_pointer(tip);
        if clicked {
            hit = Some(i);
        }
    }
    hit
}

fn heat(v: f64, max: f64, pal: &Palette) -> Color32 {
    if v <= 0.0 { pal.tile } else { mix(pal.tile, pal.accent, 0.22 + 0.78 * (v / max.max(1e-9)).sqrt() as f32) }
}

/// Weekdays down, hours across.
fn hours_map(ui: &mut Ui, pal: &Palette, cells: &[[f64; 24]; 7], space: bool) -> Option<(usize, usize)> {
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click());
    // Fills the card: squares where there's room, else taller or wider ones.
    let cell = Vec2::new(((rect.width() - 32.0) / 24.0).max(4.0), ((rect.height() - 18.0) / 7.0).clamp(8.0, 56.0));
    let p = ui.painter_at(rect);
    let max = cells.iter().flatten().copied().fold(0.0, f64::max);
    let o = rect.min + Vec2::new(32.0, ((rect.height() - 18.0 - cell.y * 7.0) / 2.0).max(0.0));
    let on = resp.hover_pos().map(|q| (q - o) / cell).filter(|q| q.x >= 0.0 && q.y >= 0.0 && q.x < 24.0 && q.y < 7.0).map(|q| (q.x as usize, q.y as usize));
    for (d, row) in cells.iter().enumerate() {
        p.text(Pos2::new(rect.left(), o.y + (d as f32 + 0.5) * cell.y), Align2::LEFT_CENTER, WEEKDAYS[d], small(), pal.weak);
        for (h, v) in row.iter().enumerate() {
            let r = Rect::from_min_size(o + Vec2::new(h as f32, d as f32) * cell, cell).shrink(1.0);
            p.rect_filled(r, CornerRadius::same(3), heat(*v, max, pal));
            if on == Some((h, d)) {
                p.rect_stroke(r, CornerRadius::same(3), Stroke::new(1.5, pal.text), egui::StrokeKind::Outside);
            }
        }
    }
    for h in (0..24).step_by(3) {
        p.text(Pos2::new(o.x + (h as f32 + 0.5) * cell.x, o.y + cell.y * 7.0 + 4.0), Align2::CENTER_TOP, format!("{h:02}"), small(), pal.weak);
    }
    let (h, d) = on?;
    let clicked = resp.clicked();
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text_at_pointer(format!("{} {h:02}:00\u{2013}{:02}:00\n{}", WEEKDAYS[d], h + 1, plural(cells[d][h], space)));
    clicked.then_some((d, h))
}

/// The last year, a square a day.
fn year_map(ui: &mut Ui, pal: &Palette, per_day: &HashMap<i64, f64>, today: i64, space: bool) -> Option<i64> {
    let (rect, resp) = ui.allocate_exact_size(ui.available_size() - Vec2::new(0.0, 20.0), Sense::click());
    let wide = ((rect.width() - 32.0) / 53.0).max(3.0);
    let cell = Vec2::new(wide, ((rect.height() - 22.0) / 7.0).clamp(4.0, (wide * 2.2).max(14.0)));
    let p = ui.painter_at(rect);
    let o = rect.min + Vec2::new(32.0, 18.0 + ((rect.height() - 22.0 - cell.y * 7.0) / 2.0).max(0.0));
    let first = today - weekday(today) as i64 - 52 * 7;
    let max = (first..=today).filter_map(|d| per_day.get(&d)).copied().fold(0.0, f64::max);
    let on = resp
        .hover_pos()
        .map(|q| (q - o) / cell)
        .filter(|q| q.x >= 0.0 && q.y >= 0.0 && q.x < 53.0 && q.y < 7.0)
        .map(|q| first + q.x as i64 * 7 + q.y as i64)
        .filter(|d| *d <= today);
    for d in [0, 2, 4, 6] {
        p.text(Pos2::new(rect.left(), o.y + (d as f32 + 0.5) * cell.y), Align2::LEFT_CENTER, WEEKDAYS[d], FontId::proportional(10.0), pal.weak);
    }
    let mut last = 0;
    for day in first..=today {
        let (col, row) = ((day - first) / 7, (day - first) % 7);
        let (_, m, _) = date(day);
        if row == 0 && m != last {
            // Not over the edge, and not onto the month before it.
            if col < 51 && (last != 0 || date(day + 14).1 == m) {
                p.text(Pos2::new(o.x + col as f32 * cell.x, o.y - 18.0), Align2::LEFT_TOP, MONTHS[(m - 1) as usize], FontId::proportional(10.0), pal.weak);
            }
            last = m;
        }
        let r = Rect::from_min_size(o + Vec2::new(col as f32, row as f32) * cell, cell).shrink(if cell.x < 7.0 { 0.5 } else { 1.0 });
        p.rect_filled(r, CornerRadius::same(2), heat(per_day.get(&day).copied().unwrap_or(0.0), max, pal));
        if on == Some(day) {
            p.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.5, pal.text), egui::StrokeKind::Outside);
        }
    }
    let mut hit = None;
    if let Some(d) = on {
        hit = resp.clicked().then_some(d);
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text_at_pointer(format!("{}\n{}", day_text(d), plural(per_day.get(&d).copied().unwrap_or(0.0), space)));
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(egui::RichText::new("Less").small().color(pal.weak));
        for k in [0.0, 0.1, 0.35, 0.65, 1.0] {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(11.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(2), heat(k, 1.0, pal));
        }
        ui.label(egui::RichText::new("More").small().color(pal.weak));
    });
    hit
}

/// A button of a row of choices.
pub fn pick(ui: &mut Ui, pal: &Palette, on: bool, text: &str) -> Response {
    let font = FontId::proportional(13.0);
    let w = ui.painter().layout_no_wrap(text.into(), font.clone(), pal.text).size().x;
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w + 24.0, 28.0), Sense::click());
    let fill = if on { mix(pal.bg, pal.accent, 0.55) } else if resp.hovered() { pal.tile_hover } else { pal.tile };
    ui.painter().rect_filled(r, CornerRadius::same(6), fill);
    ui.painter().text(Pos2::new(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, text, font, pal.text);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn choices<T: PartialEq + Copy>(ui: &mut Ui, pal: &Palette, now: &mut T, all: &[(T, &str)]) {
    for (v, t) in all {
        if pick(ui, pal, *now == *v, t).clicked() {
            *now = *v;
        }
    }
    ui.add_space(10.0);
}

const CARD_H: f32 = 52.0;

fn card(ui: &mut Ui, pal: &Palette, w: f32, big: &str, below: &str) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, CARD_H), Sense::hover());
    let p = ui.painter_at(r);
    p.rect_filled(r, CornerRadius::same(8), pal.tile);
    fitted(&p, Pos2::new(r.left() + 12.0, r.top() + 19.0), big, FontId::proportional(18.0), pal.text, w - 20.0);
    fitted(&p, Pos2::new(r.left() + 12.0, r.top() + 39.0), below, FontId::proportional(11.5), pal.weak, w - 20.0);
}

// ---------------------------------------------------------------- the page

/// The diagrams in the order they're shown, and how many columns each takes when there are that
/// many: the wide ones fill two.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Chart {
    Time,
    Total,
    ProgramRing,
    ProgramBars,
    Week,
    Hours,
    Days,
    Calendar,
    Kinds,
    Formats,
    How,
    Where,
    Sizes,
    Biggest,
}

const CHARTS: [Chart; 14] = [
    Chart::Time,
    Chart::Total,
    Chart::ProgramRing,
    Chart::ProgramBars,
    Chart::Week,
    Chart::Hours,
    Chart::Days,
    Chart::Calendar,
    Chart::Kinds,
    Chart::Formats,
    Chart::How,
    Chart::Where,
    Chart::Sizes,
    Chart::Biggest,
];

const GAP: f32 = 10.0;
/// Two columns and more only while each stays this wide.
const COLUMN: f32 = 320.0;

impl Chart {
    fn name(self) -> &'static str {
        match self {
            Chart::Time => "Over time",
            Chart::Total => "Running total",
            Chart::ProgramRing => "Programs, shares",
            Chart::ProgramBars => "Programs",
            Chart::Week => "Through the week",
            Chart::Hours => "Hours of the day",
            Chart::Days => "Days of the week",
            Chart::Calendar => "The last year, day by day",
            Chart::Kinds => "Kinds",
            Chart::Formats => "File formats",
            Chart::How => "How captured",
            Chart::Where => "Online or here",
            Chart::Sizes => "How big captures are",
            Chart::Biggest => "Biggest files",
        }
    }

    /// How the settings name it.
    fn id(self) -> String {
        format!("{self:?}")
    }

    fn columns(self, of: usize) -> usize {
        match self {
            Chart::Time if of >= 3 => 2,
            Chart::Calendar if of >= 2 => 2,
            _ => 1,
        }
    }
}

/// The diagrams to show: pinned ones first, in the order they were pinned, then the rest but the
/// hidden ones.
fn shown(pinned: &[String], hidden: &[String]) -> Vec<Chart> {
    let mut v: Vec<Chart> = pinned.iter().filter_map(|p| CHARTS.into_iter().find(|c| c.id() == *p)).collect();
    for c in CHARTS {
        if !v.contains(&c) {
            v.push(c);
        }
    }
    v.retain(|c| !hidden.contains(&c.id()));
    v
}

fn flip(list: &mut Vec<String>, id: String) {
    match list.iter().position(|x| *x == id) {
        Some(i) => {
            list.remove(i);
        }
        None => list.push(id),
    }
}

/// Which diagrams are shown, which come first, and in how many columns.
fn diagrams_menu(ui: &mut Ui, pal: &Palette, s: &mut Settings) {
    ui.set_max_width(280.0);
    ui.strong("Columns");
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (n, t) in [(0, "As fits"), (1, "1"), (2, "2"), (3, "3"), (4, "4")] {
            if pick(ui, pal, s.stats_columns == n, t).clicked() {
                s.stats_columns = n;
            }
        }
    });
    ui.add_space(6.0);
    ui.strong("Show, and pin to the top");
    let order = shown(&s.stats_pinned, &[]);
    let high = (ui.ctx().content_rect().height() - 300.0).clamp(120.0, 400.0);
    egui::ScrollArea::vertical().max_height(high).show(ui, |ui| {
    for c in order {
        let id = c.id();
        ui.horizontal(|ui| {
            ui.set_min_width(250.0);
            let mut on = !s.stats_hidden.contains(&id);
            if ui.checkbox(&mut on, c.name()).changed() {
                flip(&mut s.stats_hidden, id.clone());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let at = s.stats_pinned.iter().position(|p| *p == id);
                let (r, resp) = ui.allocate_exact_size(Vec2::new(24.0, 20.0), Sense::click());
                tool(ui, pal, r, &resp, PIN, at.is_some());
                let tip = if at.is_some() { "Unpin" } else { "Pin to the top" };
                if resp.on_hover_text(tip).clicked() {
                    flip(&mut s.stats_pinned, id.clone());
                }
                if let Some(i) = at {
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(24.0, 20.0), Sense::click());
                    if i > 0 {
                        tool(ui, pal, r, &resp, "\u{E70E}", false);
                        if resp.on_hover_text("Further up").clicked() {
                            s.stats_pinned.swap(i, i - 1);
                        }
                    }
                }
            });
        });
    }
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if pick(ui, pal, false, "Show all").clicked() {
            s.stats_hidden.clear();
        }
        if pick(ui, pal, false, "Unpin all").clicked() {
            s.stats_pinned.clear();
        }
    });
}

const PIN: &str = "\u{E718}";
const HIDE: &str = "\u{ED1A}";

/// A small icon button.
fn tool(ui: &Ui, pal: &Palette, r: Rect, resp: &Response, icon: &str, on: bool) {
    if resp.hovered() {
        ui.painter().rect_filled(r, CornerRadius::same(4), pal.sep);
    }
    let c = if on { pal.accent } else if resp.hovered() { pal.text } else { pal.weak };
    icons::draw(ui.painter(), r.center(), icon, FontId::new(13.0, FontFamily::Name(ICONS.into())), c);
}

/// The rows of diagrams for a number of columns: (diagram, columns it takes). A row that would
/// end with a hole gets its last diagram widened.
fn rows(columns: usize, list: &[Chart]) -> Vec<Vec<(Chart, usize)>> {
    let mut all: Vec<Vec<(Chart, usize)>> = Vec::new();
    let mut left = 0;
    for &c in list {
        let n = c.columns(columns);
        if n > left {
            if let Some((_, w)) = all.last_mut().and_then(|r| r.last_mut()) {
                *w += left;
            }
            all.push(Vec::new());
            left = columns;
        }
        if let Some(r) = all.last_mut() {
            r.push((c, n));
        }
        left -= n;
    }
    if let Some((_, w)) = all.last_mut().and_then(|r| r.last_mut()) {
        *w += left;
    }
    all
}

/// How high each row is so that whole rows fill the screen, as many as stay readable.
fn row_height(room: f32, count: usize) -> f32 {
    let fit = (((room + GAP) / (200.0 + GAP)).floor() as usize).clamp(1, count.max(1));
    ((room + GAP) / fit as f32 - GAP).clamp(200.0, 460.0)
}

impl StatsPage {
    pub fn show(&mut self, ui: &mut Ui, pal: &Palette, items: &[Item], s: &mut Settings) {
        let key = (items.len(), items.iter().map(|i| i.bytes).fold(0u64, u64::wrapping_add), items.iter().filter(|i| !i.url.is_empty()).count());
        if key != self.key || self.recs.len() != items.len() {
            self.recs = records(items);
            self.key = key;
        }
        if self.recs.is_empty() {
            ui.add_space(20.0);
            ui.label(egui::RichText::new("No captures yet. The diagrams fill up as you take screenshots and recordings.").color(pal.weak));
            return;
        }
        let n = crate::naming::now();
        let today = days(n.year as i64, n.month as i64, n.day as i64);
        // Preview of the filter menus' contents, for checking how they look.
        if std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() == Ok("stats-menus") {
            self.filter.preview(ui, pal, &self.recs, today);
            ui.add_space(10.0);
            egui::Frame::menu(ui.style()).show(ui, |ui| diagrams_menu(ui, pal, s));
            return;
        }
        // What every diagram counts, how far back the time ones look, and the filters. Always in reach.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
            choices(ui, pal, &mut self.by_space, &[(false, "Captures"), (true, "Space")]);
            // With dates picked, the time diagrams show exactly those.
            if self.filter.range.is_none() {
                choices(ui, pal, &mut self.span, &[(Span::Days, "30 days"), (Span::Weeks, "26 weeks"), (Span::Months, "12 months"), (Span::Years, "Years")]);
            }
            ui.label(egui::RichText::new("Filter").color(pal.weak));
            self.filter.bar(ui, pal, &self.recs, today);
            ui.add_space(10.0);
            crate::stats_filter::menu(ui, pal, "Diagrams", 0, |ui| diagrams_menu(ui, pal, s));
        });
        if self.filter.any() {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                self.filter.chips(ui, pal);
            });
        }
        ui.add_space(4.0);
        let recs: Vec<&Rec> = self.recs.iter().filter(|r| self.filter.keeps(r)).collect();
        if recs.is_empty() {
            ui.add_space(20.0);
            ui.label(egui::RichText::new("Nothing matches all of these filters.").color(pal.weak));
            return;
        }
        let look = Look { recs, by_space: self.by_space, span: self.span, range: self.filter.range, today };
        let mut picked: Option<Pick> = None;
        let room = ui.available_height();
        egui::ScrollArea::vertical().id_salt("stats").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(GAP, 0.0);
            let width = ui.available_width() - 12.0;
            let strip = look.numbers(ui, pal, width);
            ui.add_space(GAP);
            let fit = (((width + GAP) / (COLUMN + GAP)) as usize).clamp(1, 4);
            // A chosen number of columns holds while they stay readable.
            let most = (((width + GAP) / (200.0 + GAP)) as usize).clamp(1, 4);
            let columns = if s.stats_columns > 0 { (s.stats_columns as usize).min(most) } else { fit };
            let list = shown(&s.stats_pinned, &s.stats_hidden);
            let all = rows(columns, &list);
            if all.is_empty() {
                ui.label(egui::RichText::new("All diagrams are hidden; the Diagrams button at the top shows them again.").color(pal.weak));
            }
            let h = row_height(room - strip - GAP - 4.0, all.len());
            let one = (width - GAP * (columns - 1) as f32) / columns as f32;
            let inside = Palette { bg: pal.tile, tile: mix(pal.tile, pal.text, 0.08), hover: mix(pal.tile, pal.text, 0.05), sep: mix(pal.tile, pal.text, 0.12), ..*pal };
            for row in all {
                let (line, _) = ui.allocate_exact_size(Vec2::new(width, h), Sense::hover());
                ui.add_space(GAP);
                if !ui.is_rect_visible(line) {
                    continue;
                }
                let mut x = line.left();
                for (c, n) in row {
                    let w = one * n as f32 + GAP * (n - 1) as f32;
                    let r = Rect::from_min_size(Pos2::new(x, line.top()), Vec2::new(w, h));
                    x += w + GAP;
                    ui.painter().rect_filled(r, CornerRadius::same(8), pal.tile);
                    let mut part = ui.new_child(egui::UiBuilder::new().id_salt(format!("{c:?}")).max_rect(r.shrink2(Vec2::new(12.0, 10.0))).layout(egui::Layout::top_down(egui::Align::LEFT)));
                    part.set_clip_rect(r.intersect(ui.clip_rect()));
                    part.spacing_mut().item_spacing = Vec2::ZERO;
                    // Pointing at a diagram shows its pin and hide buttons; a pinned one always its pin.
                    let pinned = s.stats_pinned.contains(&c.id());
                    let over = ui.rect_contains_pointer(r);
                    let tools = if over { 50.0 } else if pinned { 26.0 } else { 0.0 };
                    if let Some(p) = look.chart(&mut part, &inside, c, tools) {
                        picked = Some(p);
                    }
                    if tools > 0.0 {
                        let place = |i: f32| Rect::from_min_size(Pos2::new(r.right() - 32.0 - i * 24.0, r.top() + 9.0), Vec2::new(24.0, 20.0));
                        let resp = ui.interact(place(0.0), ui.scope_id().with(("pin", c.id())), Sense::click());
                        tool(ui, &inside, place(0.0), &resp, PIN, pinned);
                        if resp.on_hover_text(if pinned { "Unpin" } else { "Pin to the top" }).clicked() {
                            flip(&mut s.stats_pinned, c.id());
                        }
                        if over {
                            let resp = ui.interact(place(1.0), ui.scope_id().with(("hide", c.id())), Sense::click());
                            tool(ui, &inside, place(1.0), &resp, HIDE, false);
                            if resp.on_hover_text("Hide this diagram (the Diagrams button shows it again)").clicked() {
                                s.stats_hidden.push(c.id());
                            }
                        }
                    }
                }
            }
            let mut notes = vec!["Click a part of a diagram to filter by it; the buttons at the top take filters away again.".to_string(), "Sizes are those noted in the history; files moved or deleted since are still counted. A program's name is in the file name when its window was captured.".to_string()];
            let copies = look.recs.iter().filter(|r| r.copy).count();
            if copies > 0 {
                let b: u64 = look.recs.iter().filter(|r| r.copy).map(|r| r.bytes).sum();
                notes.insert(0, format!("{copies} captures are on this PC twice, in different folders; the second copies take {}. They count as one capture each.", human_size(b)));
            }
            for t in notes {
                ui.label(egui::RichText::new(t).small().color(pal.weak));
                ui.add_space(4.0);
            }
            ui.add_space(10.0);
        });
        drop(look);
        if let Some(p) = picked {
            self.filter.pick(p);
        }
    }
}

/// What the diagrams draw: the captures the filters leave, and how they're counted.
struct Look<'a> {
    recs: Vec<&'a Rec>,
    by_space: bool,
    span: Span,
    range: Option<(i64, i64)>,
    today: i64,
}

impl Look<'_> {
    /// The numbers at the top: as many beside each other as fit. Gives back their height.
    fn numbers(&self, ui: &mut Ui, pal: &Palette, width: f32) -> f32 {
        let today = self.today;
        let bytes: u64 = self.recs.iter().map(|x| x.bytes).sum();
        let r: Vec<&Rec> = self.recs.iter().copied().filter(|x| !x.copy).collect();
        let since = |d: i64| r.iter().filter(|x| x.day.is_some_and(|y| y > today - d && y <= today)).count();
        let sized: Vec<u64> = r.iter().filter(|x| x.kind == 0 && x.bytes > 0).map(|x| x.bytes).collect();
        let average = if sized.is_empty() { "\u{2014}".to_string() } else { human_size(sized.iter().sum::<u64>() / sized.len() as u64) };
        let (streak, longest) = streaks(r.iter().filter_map(|x| x.day), today);
        let d = |n: i64| if n == 1 { "1 day".to_string() } else { format!("{n} days") };
        let cards = [
            (r.len().to_string(), "captures in all"),
            (since(7).to_string(), "in the last 7 days"),
            (since(1).to_string(), "today"),
            (human_size(bytes), "space used"),
            (average, "average screenshot"),
            (r.iter().filter(|x| !x.host.is_empty()).count().to_string(), "uploaded"),
            (d(streak), "in a row right now"),
            (d(longest), "longest in a row"),
        ];
        let per = [8usize, 4, 2].into_iter().find(|n| (width + GAP) / *n as f32 - GAP >= 118.0).unwrap_or(2);
        let w = (width - GAP * (per - 1) as f32) / per as f32;
        let mut height = 0.0;
        for (i, row) in cards.chunks(per).enumerate() {
            if i > 0 {
                ui.add_space(GAP);
                height += GAP;
            }
            ui.horizontal(|ui| {
                for (big, below) in row {
                    card(ui, pal, w, big, below);
                }
            });
            height += CARD_H;
        }
        height
    }

    /// Draw one diagram; what was clicked in it, to filter by.
    fn chart(&self, ui: &mut Ui, pal: &Palette, c: Chart, tools: f32) -> Option<Pick> {
        // Up to today, or the dates picked.
        let today = self.range.map(|(_, b)| b.min(self.today)).unwrap_or(self.today);
        let first = self.range.map(|(a, _)| {
            // Not from long before the first capture.
            let seen = self.recs.iter().filter_map(|r| r.day).min().unwrap_or(a);
            if today - a > 400 { a.max(seen) } else { a }.min(today)
        });
        let steps = first.map(|f| step(f, today)).unwrap_or(self.span);
        let space = self.by_space;
        let amount = |r: &Rec| if space { r.bytes as f64 } else { f64::from(u8::from(!r.copy)) };
        let dated = || -> Vec<(i64, f64)> { self.recs.iter().filter_map(|r| r.day.map(|d| (d, amount(r)))).collect() };
        let what = if space { "space" } else { "captures" };
        let middle = if space { "in all" } else { "captures" };
        let title = |ui: &mut Ui, t: &str, side: &str| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
            let p = ui.painter();
            let s = p.text(Pos2::new(r.right() - tools, r.top() + 9.0), Align2::RIGHT_CENTER, side, small(), pal.weak);
            fitted(p, Pos2::new(r.left(), r.top() + 9.0), t, FontId::proportional(14.0), pal.text, s.left() - r.left() - 8.0);
        };
        let names = |f: &dyn Fn(&Rec) -> &str, most: usize| -> Vec<(String, f64)> {
            let mut list = totals(self.recs.iter().map(|r| (f(r), amount(r))), most);
            list.retain(|x| x.1 > 0.0);
            list
        };
        let cells = || {
            let mut cells = [[0f64; 24]; 7];
            for r in &self.recs {
                if let Some(d) = r.day {
                    cells[weekday(d)][r.hour] += amount(r);
                }
            }
            cells
        };
        let span = match (steps, first) {
            (Span::Days, None) => "30 days",
            (Span::Weeks, None) => "26 weeks",
            (Span::Months, None) => "12 months",
            (Span::Days, _) => "by day",
            (Span::Weeks, _) => "by week",
            (Span::Months, _) => "by month",
            (Span::Years, _) => "by year",
        };
        // A name that stands for itself (not "All others").
        let named = |list: &[(String, f64)], i: Option<usize>| i.and_then(|i| list.get(i)).map(|x| x.0.clone()).filter(|n| n != OTHERS);
        // How many names fit in what's left of the card.
        let fits = |ui: &Ui, each: f32| (((ui.available_height() - 24.0) / each) as usize).clamp(3, 14);
        match c {
            Chart::Time => {
                let b = buckets(&dated(), steps, today, first);
                let best = b.iter().max_by(|a, b| a.2.total_cmp(&b.2)).filter(|x| x.2 > 0.0);
                title(ui, &format!("Over time ({span})"), &best.map(|x| format!("most: {}, {}", x.0, value(x.2, space))).unwrap_or_default());
                time_chart(ui, pal, &b, Shape1::Bars, space).map(|i| Pick::Days(b[i].3.0, b[i].3.1))
            }
            Chart::Total => {
                let list = dated();
                let mut b = buckets(&list, steps, today, first);
                // The running total starts with everything from before.
                let before = list.iter().filter(|x| x.0 <= today).map(|x| x.1).sum::<f64>() - b.iter().map(|x| x.2).sum::<f64>();
                if let Some(f) = b.first_mut() {
                    f.2 += before;
                }
                title(ui, "Running total", what);
                time_chart(ui, pal, &b, Shape1::Total, space).map(|i| Pick::Days(b[i].3.0, b[i].3.1))
            }
            Chart::ProgramRing => {
                title(ui, "Programs, shares", what);
                let n = fits(ui, 20.0).min(8);
                let l = names(&|r| r.program.as_str(), n);
                named(&l, ring(ui, pal, &l, space, middle)).map(Pick::Program)
            }
            Chart::ProgramBars => {
                title(ui, "Programs", what);
                let n = fits(ui, 22.0);
                let l = names(&|r| r.program.as_str(), n);
                named(&l, bars(ui, pal, &l, space, true, None)).map(Pick::Program)
            }
            Chart::Week => {
                title(ui, "Through the week", what);
                hours_map(ui, pal, &cells(), space).map(|(d, h)| Pick::Moment(d, h))
            }
            Chart::Hours => {
                let c = cells();
                title(ui, "Hours of the day", what);
                let b: Vec<Bucket> = (0..24).map(|h| (format!("{h:02}"), format!("{h:02}:00\u{2013}{:02}:00", h + 1), c.iter().map(|d| d[h]).sum(), (0, 0))).collect();
                time_chart(ui, pal, &b, Shape1::Bars, space).map(Pick::Hour)
            }
            Chart::Days => {
                let c = cells();
                title(ui, "Days of the week", what);
                let full = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
                let b: Vec<Bucket> = (0..7).map(|d| (WEEKDAYS[d].into(), full[d].into(), c[d].iter().sum(), (0, 0))).collect();
                time_chart(ui, pal, &b, Shape1::Bars, space).map(Pick::Weekday)
            }
            Chart::Calendar => {
                let mut per: HashMap<i64, f64> = HashMap::new();
                for (d, v) in dated() {
                    *per.entry(d).or_default() += v;
                }
                let best = per.iter().max_by(|a, b| a.1.total_cmp(b.1).then(a.0.cmp(b.0)));
                title(ui, "The last year, day by day", &best.map(|(d, v)| format!("busiest: {}, {}", day_text(*d), value(*v, space))).unwrap_or_default());
                year_map(ui, pal, &per, today, space).map(|d| Pick::Days(d, d))
            }
            Chart::Kinds => {
                title(ui, "Kinds", what);
                let l = names(&|r| KINDS[r.kind], 4);
                named(&l, ring(ui, pal, &l, space, middle)).and_then(|n| KINDS.iter().position(|k| *k == n)).map(Pick::Kind)
            }
            Chart::Formats => {
                title(ui, "File formats", what);
                let n = fits(ui, 20.0).min(8);
                let l = names(&|r| r.format.as_str(), n);
                named(&l, ring(ui, pal, &l, space, middle)).map(Pick::Format)
            }
            Chart::How => {
                title(ui, "How captured", what);
                let n = fits(ui, 22.0);
                let l = names(&|r| r.source.as_str(), n);
                named(&l, bars(ui, pal, &l, space, true, None)).map(Pick::Source)
            }
            Chart::Where => {
                title(ui, "Online or here", what);
                let n = fits(ui, 22.0);
                const HERE: &str = "Only on this PC";
                let l = names(&|r| if r.host.is_empty() { HERE } else { r.host.as_str() }, n);
                named(&l, bars(ui, pal, &l, space, true, None)).map(|n| Pick::Host(if n == HERE { String::new() } else { n }))
            }
            Chart::Sizes => {
                let mut counts = [0f64; 8];
                for r in self.recs.iter().filter(|r| r.bytes > 0 && !r.copy) {
                    counts[size_of(r.bytes)] += 1.0;
                }
                title(ui, "How big captures are", "captures up to this size");
                let b: Vec<Bucket> = (0..8).map(|i| (SIZES[i].1.to_string(), SIZES[i].2.to_string(), counts[i], (0, 0))).collect();
                time_chart(ui, pal, &b, Shape1::Bars, false).map(Pick::Size)
            }
            Chart::Biggest => {
                title(ui, "Biggest files", "click to show in folder");
                let mut big: Vec<&Rec> = self.recs.iter().copied().filter(|r| r.bytes > 0 && !r.copy).collect();
                big.sort_by(|a, b| b.bytes.cmp(&a.bytes));
                big.truncate(fits(ui, 22.0));
                let parts: Vec<(String, f64)> = big
                    .iter()
                    .map(|r| (std::path::Path::new(&r.path).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default(), r.bytes as f64))
                    .collect();
                if let Some(i) = bars(ui, pal, &parts, true, false, Some("Click to show it in its folder")) {
                    crate::tasks::show_in_folder(std::path::Path::new(&big[i].path));
                }
                None
            }
        }
    }
}

/// Days in a row with captures: up to today (or yesterday), and the longest ever.
fn streaks(list: impl Iterator<Item = i64>, today: i64) -> (i64, i64) {
    let mut v: Vec<i64> = list.filter(|d| *d <= today).collect();
    v.sort_unstable();
    v.dedup();
    let (mut run, mut longest, mut last) = (0, 0, i64::MIN);
    for d in &v {
        run = if last != i64::MIN && *d == last + 1 { run + 1 } else { 1 };
        longest = longest.max(run);
        last = *d;
    }
    (if last >= today - 1 { run } else { 0 }, longest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_weekdays() {
        assert_eq!(days(1970, 1, 1), 0);
        for d in [-400, 0, 59, 11_016, 20_781, 30_000] {
            let (y, m, dd) = date(d);
            assert_eq!(days(y, m, dd), d);
        }
        // 24 November 2026 is a Tuesday.
        assert_eq!(weekday(days(2026, 11, 24)), 1);
        assert_eq!(day_text(days(2026, 11, 24)), "Tue 24 Nov 2026");
    }

    #[test]
    fn programs_from_names() {
        assert_eq!(program("firefox_AbC123xYz9").as_deref(), Some("firefox"));
        assert_eq!(program("My_Game_AbC123xYz9 (2)").as_deref(), Some("My Game"));
        assert_eq!(program("AbC123xYz9"), None);
        assert_eq!(program("holiday_2026"), None);
    }

    #[test]
    fn times_fall_into_their_places() {
        let today = days(2026, 11, 24);
        let r = vec![(today, 1.0), (today - 1, 2.0), (today - 30, 5.0), (days(2025, 12, 1), 7.0), (days(2025, 11, 30), 9.0), (today + 3, 50.0)];
        let d = buckets(&r, Span::Days, today, None);
        assert_eq!((d.len(), d[29].2, d[28].2), (30, 1.0, 2.0));
        assert_eq!(d.iter().map(|x| x.2).sum::<f64>(), 3.0);
        let m = buckets(&r, Span::Months, today, None);
        assert_eq!((m.len(), m[0].1.as_str(), m[0].2, m[11].2), (12, "Dec 2025", 7.0, 3.0));
        let w = buckets(&r, Span::Weeks, today, None);
        assert_eq!((w.len(), w[25].2), (26, 3.0));
        let y = buckets(&r, Span::Years, today, None);
        assert_eq!((y[y.len() - 1].2, y[y.len() - 2].2), (8.0, 16.0));
    }

    /// Any number of columns: every diagram once, every row full, whole rows on the screen.
    #[test]
    fn diagrams_fill_the_rows() {
        for n in 1..=4 {
            let all = rows(n, &CHARTS);
            assert_eq!(all.iter().flatten().map(|c| c.0).collect::<Vec<_>>(), CHARTS);
            for r in &all {
                assert_eq!(r.iter().map(|c| c.1).sum::<usize>(), n, "{r:?}");
            }
        }
        let ids = |v: &[Chart]| v.iter().map(|c| c.id()).collect::<Vec<_>>();
        let v = shown(&ids(&[Chart::Biggest, Chart::Week]), &ids(&[Chart::Time, Chart::Kinds]));
        assert_eq!((v.len(), v[0], v[1], v[2]), (12, Chart::Biggest, Chart::Week, Chart::Total));
        assert!(shown(&["Gone".into()], &[]).len() == 14, "names from another version are passed over");
        for n in 1..=4 {
            assert_eq!(rows(n, &v).iter().flatten().count(), 12);
            assert!(rows(n, &v).iter().all(|r| r.iter().map(|c| c.1).sum::<usize>() == n));
            assert!(rows(n, &[]).is_empty());
        }
        for room in [200.0f32, 430.0, 600.0, 900.0, 1300.0, 2000.0] {
            let h = row_height(room, 4);
            assert!((199.9..=460.0).contains(&h));
            // So many whole rows that nothing is cut, unless the window is tiny or huge.
            let fit = (room + GAP) / (h + GAP);
            assert!(room < 200.0 || h == 460.0 || (fit - fit.round()).abs() < 0.01, "{room}: {h}");
        }
    }

    #[test]
    fn picked_dates_fill_the_diagram() {
        let (a, b) = (days(2026, 11, 10), days(2026, 11, 16));
        let v = buckets(&[(a, 2.0), (b, 1.0), (b + 1, 9.0)], step(a, b), b, Some(a));
        assert_eq!((v.len(), v[0].2, v[6].2, v[6].3), (7, 2.0, 1.0, (b, b)));
        let m = buckets(&[], Span::Months, days(2026, 3, 15), Some(days(2025, 12, 1)));
        assert_eq!((m.len(), m[0].3, m[2].3), (4, (days(2025, 12, 1), days(2025, 12, 31)), (days(2026, 2, 1), days(2026, 2, 28))));
        assert_eq!((step(0, 30), step(0, 100), step(0, 400), step(0, 5000)), (Span::Days, Span::Weeks, Span::Months, Span::Years));
    }

    #[test]
    fn second_copies_count_once() {
        let it = |path: &str, bytes| Item { id: 1, kind: Kind::Image, path: path.into(), time: "2026-11-24 10:00:00".into(), unix: 5, url: String::new(), source: String::new(), width: 0, height: 0, bytes };
        let r = records(&[it("C:/a/x.png", 10), it("C:/b/X.png", 10), it("C:/b/x.png", 11), it("C:/c/y.png", 0), it("C:/d/y.png", 0)]);
        assert_eq!(r.iter().map(|x| x.copy).collect::<Vec<_>>(), [false, true, false, false, false]);
    }

    #[test]
    fn marks_totals_and_streaks() {
        assert_eq!(ticks(7.0, false), vec![0.0, 2.0, 4.0, 6.0, 8.0]);
        assert_eq!(ticks(0.0, false), vec![0.0, 1.0]);
        assert_eq!(ticks(3.0 * 1048576.0, true).last().copied(), Some(3.0 * 1048576.0));
        let t = totals([("a", 1.0), ("b", 5.0), ("a", 3.0), ("c", 1.0), ("d", 1.0)].into_iter(), 3);
        assert_eq!(t, vec![("b".into(), 5.0), ("a".into(), 4.0), (OTHERS.into(), 2.0)]);
        assert_eq!(streaks([1, 2, 3, 7, 9, 10].into_iter(), 10), (2, 3));
        assert_eq!(streaks([1, 2, 3].into_iter(), 10), (0, 3));
    }
}

/// Where each part of a ring starts and ends, in turns (0 at the top, going clockwise): from the
/// running total, so each part starts exactly where the one before it ends, and the last ends at
/// exactly 1 (a full turn, where the first starts). Parts worth nothing are left out.
fn ring_spans(values: &[f64]) -> Vec<(usize, f64, f64)> {
    let total: f64 = values.iter().filter(|v| **v > 0.0).sum();
    if total <= 0.0 {
        return Vec::new();
    }
    let last = values.iter().rposition(|v| *v > 0.0);
    let mut out = Vec::new();
    let mut sum = 0.0f64;
    let mut from = 0.0f64;
    for (i, v) in values.iter().enumerate() {
        if *v <= 0.0 {
            continue;
        }
        sum += v;
        let to = if Some(i) == last { 1.0 } else { sum / total };
        out.push((i, from, to));
        from = to;
    }
    out
}

/// A point on a circle at `turn` (0 at the top, clockwise). A full turn is the same point as 0.
fn ring_point(c: Pos2, turn: f64, radius: f32) -> Pos2 {
    let t = if turn >= 1.0 { 0.0 } else { turn } * std::f64::consts::TAU;
    c + Vec2::new(t.sin() as f32, -t.cos() as f32) * radius
}

/// Half of one colour and half of the other.
fn half_and_half(a: Color32, b: Color32) -> Color32 {
    let (x, y) = (a.to_array(), b.to_array());
    Color32::from_rgba_premultiplied(
        ((x[0] as u16 + y[0] as u16 + 1) / 2) as u8,
        ((x[1] as u16 + y[1] as u16 + 1) / 2) as u8,
        ((x[2] as u16 + y[2] as u16 + 1) / 2) as u8,
        ((x[3] as u16 + y[3] as u16 + 1) / 2) as u8,
    )
}

/// How many steps a part of the ring takes: about one every 2 points along its outside.
fn ring_steps(a: f64, b: f64, outer: f32) -> usize {
    (((b - a) * std::f64::consts::TAU * outer as f64 / 2.0).ceil() as usize).max(1)
}

/// The ring as one mesh: each part (index, start, end, thickness, colour) a band between its start
/// and end angles. A part's edge points come from its start and end turn only, so two parts that
/// meet share exactly the same points: no gap, no overlap. The outer and inner rims fade out over
/// `feather` (a pixel) so the circle is smooth.
fn ring_mesh(c: Pos2, r: f32, parts: &[(usize, f64, f64, f32, Color32)], feather: f32) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    for m in ring_part_meshes(c, r, parts, feather) {
        mesh.append(m);
    }
    mesh
}

/// The ring's parts, each its own mesh (in order).
fn ring_part_meshes(c: Pos2, r: f32, parts: &[(usize, f64, f64, f32, Color32)], feather: f32) -> Vec<egui::Mesh> {
    let mut out = Vec::new();
    let clear = Color32::TRANSPARENT;
    let n = parts.len();
    for (j, &(_, a, b, thick, col)) in parts.iter().enumerate() {
        let mut mesh = egui::Mesh::default();
        let (ro, ri) = (r + thick / 2.0, r - thick / 2.0);
        // Where two colours meet, they blend over one pixel across the dividing line (half on
        // each side): the line is straight and smooth, and still nothing shows through. At the
        // line itself both parts use the same half-and-half colour, so they join seamlessly.
        let (prev, next) = (parts[(j + n - 1) % n].4, parts[(j + 1) % n].4);
        let (start_col, end_col) = if n > 1 { (half_and_half(prev, col), half_and_half(col, next)) } else { (col, col) };
        // Half a pixel, as a turn, at a given radius (smaller turns further out); kept within a
        // third of a thin part.
        let half = |radius: f32| ((feather as f64 / 2.0) / (radius.max(0.5) as f64 * std::f64::consts::TAU)).min((b - a) / 3.0);
        let inner = (ri - feather).max(0.0);
        let radii = [ro + feather, ro, ri, inner];
        // Columns across the band: (turn, how many half pixels to step from it, colour).
        let mut columns: Vec<(f64, f64, Color32)> = Vec::new();
        columns.push((a, 0.0, start_col));
        if n > 1 {
            columns.push((a, 1.0, col));
        }
        let steps = ring_steps(a, b, ro + feather);
        let widest = half(inner);
        for k in 1..steps {
            let t = a + (b - a) * k as f64 / steps as f64;
            if n == 1 || (t > a + widest && t < b - widest) {
                columns.push((t, 0.0, col));
            }
        }
        if n > 1 {
            columns.push((b, -1.0, col));
        }
        columns.push((b, 0.0, end_col));
        let first = mesh.vertices.len() as u32;
        for &(t, side, colr) in &columns {
            for (k, &radius) in radii.iter().enumerate() {
                let turn = t + side * half(radius);
                let shade = if k == 0 || k == 3 { clear } else { colr };
                mesh.colored_vertex(ring_point(c, turn, radius), shade);
            }
        }
        let steps = columns.len() - 1;
        for k in 0..steps as u32 {
            let s = first + k * 4;
            let n = s + 4;
            for band in 0..3 {
                mesh.add_triangle(s + band, s + band + 1, n + band + 1);
                mesh.add_triangle(s + band, n + band + 1, n + band);
            }
        }
        out.push(mesh);
    }
    out
}

#[cfg(test)]
mod ring_tests {
    use super::*;

    /// Each part starts at exactly the turn the one before ends; together a full turn; in the mesh
    /// the parts' meeting points are the very same points.
    #[test]
    fn ring_parts_meet_exactly() {
        let values = [404.0, 231.0, 55.0, 26.0, 9.0, 6.0, 0.0, 2.0, 4.0];
        let spans = ring_spans(&values);
        assert_eq!(spans.len(), 8, "the empty part is left out");
        assert_eq!(spans[0].1, 0.0);
        assert_eq!(spans.last().unwrap().2, 1.0);
        for w in spans.windows(2) {
            assert_eq!(w[0].2.to_bits(), w[1].1.to_bits(), "no gap, no overlap");
            assert!(w[0].2 > w[0].1);
        }
        let total: f64 = values.iter().sum();
        for &(i, a, b) in &spans {
            assert!(((b - a) - values[i] / total).abs() < 1e-12, "each part's share");
        }
        let c = Pos2::new(100.0, 100.0);
        let parts: Vec<_> = spans.iter().map(|&(i, a, b)| (i, a, b, 20.0f32, Color32::from_gray(i as u8 * 20 + 40))).collect();
        let mesh = ring_mesh(c, 60.0, &parts, 1.0);
        // Where one part ends the next starts: the same points, the same blended colour.
        let pieces = ring_part_meshes(c, 60.0, &parts, 1.0);
        for k in 0..pieces.len() {
            let next = (k + 1) % pieces.len();
            let end = &pieces[k].vertices[pieces[k].vertices.len() - 4..];
            let start = &pieces[next].vertices[..4];
            for j in 0..4 {
                assert_eq!(end[j].pos, start[j].pos, "part {k} meets part {next} exactly");
                assert_eq!(end[j].color, start[j].color, "the same blend on both sides of the line");
            }
            // A pixel's blend across the line: the next column is half a pixel along.
            let into = pieces[next].vertices[5].pos;
            let at = start[1].pos;
            // (Less on a part thinner than a pixel and a half, so the blend fits inside it.)
            let d = into.distance(at);
            assert!(d > 0.0 && d < 0.55, "half a pixel: {d}");
            let (_, a, b, _, _) = parts[next];
            if (b - a) * std::f64::consts::TAU * 70.0 > 3.0 {
                assert!((d - 0.5).abs() < 0.05, "half a pixel: {d}");
            }
        }
        // Drawn: every pixel in the middle of the band is covered by exactly one part.
        let tri_has = |p: Pos2| {
            mesh.indices
                .chunks(3)
                .filter(|t| {
                    let [a, b, c] = [0, 1, 2].map(|k| mesh.vertices[t[k] as usize].pos);
                    let s = |p1: Pos2, p2: Pos2, p3: Pos2| (p1.x - p3.x) * (p2.y - p3.y) - (p2.x - p3.x) * (p1.y - p3.y);
                    let (d1, d2, d3) = (s(p, a, b), s(p, b, c), s(p, c, a));
                    let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
                    let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
                    !(neg && pos) && mesh.vertices[t[0] as usize].color != Color32::TRANSPARENT && mesh.vertices[t[1] as usize].color != Color32::TRANSPARENT
                })
                .count()
        };
        for k in 0..720 {
            let t = (k as f64 + 0.37) / 720.0 * std::f64::consts::TAU;
            let p = c + Vec2::new(t.sin() as f32, -t.cos() as f32) * 60.0;
            assert!(tri_has(p) >= 1, "a gap at {k}/720 of a turn");
        }
    }
}
