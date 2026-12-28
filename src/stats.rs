//! The Stats page: every diagram (bars, lines, rings, heat maps) on one page to scroll through, in
//! as many columns as fit, sized so whole rows fill the window. Everything is worked out from the
//! history on this PC.

use crate::dates::{date, day_text, days, weekday, MONTHS, WEEKDAYS};
use crate::style::*;
use crate::history::{Item, Kind};
use crate::icons::{check, col, geo::*, icon, icon_over, pad, pal, row, scroll, small, strong, text_font, weak, wrap, At, Brush, Press, Tipped, SMALL};
use crate::settings::Settings;
use crate::stats_filter::{does, host_name, menu, pick, Change, Filter, Pick, Rec, KINDS, SIZES};
use crate::plaintext::human_size;
use crate::ui::{App, Items, Palette, CARD_ROUND};
use gpui::{
    anchored, canvas, deferred, div, linear_color_stop, linear_gradient, point, prelude::*, px, quad, relative, AnyElement, App as Cx, BorderStyle, Bounds, Context, Corners, CursorStyle, Div, MouseButton, ScrollHandle,
    SharedString, Stateful, Task, Window,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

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

#[derive(Default)]
pub struct StatsPage {
    by_space: bool,
    span: Span,
    pub filter: Filter,
    /// The version of the history that `recs` was made from.
    version: Option<u64>,
    followed: Option<std::time::Instant>,
    recs: Rc<Vec<Rec>>,
    worked: Rc<RefCell<Option<(Key, Rc<Numbers>)>>>,
    pointer: Rc<Pointer>,
    scroll: ScrollHandle,
}

const OTHERS: &str = "All others";
const NO_PROGRAM: &str = "Regions and whole screens";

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
        capture: 0,
        copy: false,
        file: 0,
        again: false,
    }
}

/// Every item, with the numbers of its capture and its file.
fn records(items: &[Item]) -> Vec<Rec> {
    let (mut seen, mut files) = (HashMap::new(), HashMap::new());
    items
        .iter()
        .enumerate()
        .map(|(n, it)| {
            let mut r = record(it);
            // (Without a size nobody knows.)
            r.capture = if it.bytes > 0 { *seen.entry((it.file_name().to_lowercase(), it.unix, it.bytes)).or_insert(n) } else { n };
            let many = files.len();
            r.file = *files.entry(crate::os::files::one_name(std::path::Path::new(&it.path))).or_insert(many);
            r
        })
        .collect()
}

/// Those whose file or capture comes before them in what is looked at, marked so: the second entries of files that are
/// uploaded twice, as a file takes its space once, and second copies in another folder.
fn second_entries(all: &[&Rec]) -> HashMap<usize, Rec> {
    let (mut files, mut captures) = (std::collections::HashSet::new(), std::collections::HashSet::new());
    let marked = all.iter().enumerate().filter_map(|(n, r)| {
        let (again, copy) = (!files.insert(r.file), !captures.insert(r.capture));
        (again || copy).then(|| (n, Rec { again, copy, ..(*r).clone() }))
    });
    marked.collect()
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

// ---------------------------------------------------------------- diagrams

/// Which part of a diagram is at a point.
type Hit = Box<dyn Fn(Pos2) -> Option<usize>>;

/// What a diagram is drawn from.
enum Plot {
    Time { names: Vec<String>, vals: Vec<f64>, look: Shape1, space: bool },
    Ring { parts: Vec<(String, f64)>, space: bool, middle: &'static str },
    Bars { parts: Vec<(String, f64)>, space: bool, coloured: bool },
    Hours([[f64; 24]; 7]),
    Year { days: Vec<f64>, first: i64 },
}

const TINY: f32 = 11.0;

impl Plot {
    /// Draws it; `at` is the pointer when it's on it. Gives back where its parts are.
    fn draw(&self, b: &mut Brush, r: Rect, at: Option<Pos2>, pal: &Palette) -> Hit {
        match self {
            Plot::Time { names, vals, look, space } => time_chart(b, r, at, pal, names, vals, *look, *space),
            Plot::Ring { parts, space, middle } => ring(b, r, at, pal, parts, *space, middle),
            Plot::Bars { parts, space, coloured } => bars(b, r, at, pal, parts, *space, *coloured),
            Plot::Hours(cells) => hours_map(b, r, at, pal, cells),
            Plot::Year { days, first } => year_map(b, r, at, pal, days, *first),
        }
    }

    fn empty(&self) -> bool {
        matches!(self, Plot::Ring { parts, .. } | Plot::Bars { parts, .. } if parts.iter().all(|p| p.1 <= 0.0))
    }
}

/// Upright bars or a growing area, with an axis.
fn time_chart(b: &mut Brush, rect: Rect, at: Option<Pos2>, pal: &Palette, names: &[String], vals: &[f64], look: Shape1, space: bool) -> Hit {
    let max = vals.iter().copied().fold(0.0, f64::max);
    let marks = ticks(max, space);
    let top = marks.last().copied().unwrap_or(1.0).max(1e-9);
    let left = marks.iter().map(|m| b.measure(&value(*m, space), TINY).x).fold(0.0, f32::max) + 8.0;
    let plot = Rect::from_min_max(rect.min + Vec2::new(left, 8.0), rect.max - Vec2::new(4.0, 20.0));
    let y = |v: f64| plot.bottom() - (v / top) as f32 * plot.height();
    for m in &marks {
        b.line(Pos2::new(plot.left(), y(*m)), Pos2::new(plot.right(), y(*m)), 1.0, pal.sep);
        b.text(Pos2::new(plot.left() - 6.0, y(*m)), At::RightMid, &value(*m, space), TINY, pal.weak);
    }
    let n = vals.len().max(1);
    let w = plot.width() / n as f32;
    let hit = move |q: Pos2| (rect.contains(q) && q.x >= plot.left() && q.x <= plot.right()).then(|| (((q.x - plot.left()) / w) as usize).min(n - 1));
    let hover = at.and_then(hit);
    let x = |i: usize| plot.left() + (i as f32 + 0.5) * w;
    if look == Shape1::Bars {
        for (i, v) in vals.iter().enumerate().filter(|v| *v.1 > 0.0) {
            let half = (w * 0.36).min(24.0);
            let r = Rect::from_min_max(Pos2::new(x(i) - half, y(*v).min(plot.bottom() - 2.0)), Pos2::new(x(i) + half, plot.bottom()));
            let c = if hover == Some(i) { pal.accent.towards(pal.text, 0.35) } else { pal.accent };
            let round = px(ROUND_BAR.min(r.height()));
            let corners = Corners { top_left: round, top_right: round, ..Default::default() };
            b.window.paint_quad(quad(Bounds::from(r), corners, c, px(0.0), Color32::TRANSPARENT, BorderStyle::Solid));
        }
    } else if n > 1 {
        let pts: Vec<Pos2> = vals.iter().enumerate().map(|(i, v)| Pos2::new(x(i), y(*v))).collect();
        // Under the line in upright strips two screen pixels wide, each fading out downwards.
        let one = 2.0 / b.window.scale_factor();
        let fade = linear_gradient(180.0, linear_color_stop(pal.accent.gamma_multiply(0.35), 0.0), linear_color_stop(pal.accent.gamma_multiply(0.05), 1.0));
        let mut from = (pts[0].x / one).round() * one;
        while from < pts[n - 1].x {
            let along = ((from + one / 2.0 - pts[0].x) / w).clamp(0.0, (n - 1) as f32);
            let i = (along as usize).min(n - 2);
            let high = pts[i].lerp(pts[i + 1], along - i as f32).y;
            if high < plot.bottom() {
                let strip = Rect::from_min_max(Pos2::new(from, high), Pos2::new(from + one, plot.bottom()));
                b.window.paint_quad(quad(Bounds::from(strip), px(0.0), fade, px(0.0), Color32::TRANSPARENT, BorderStyle::Solid));
            }
            from += one;
        }
        b.path(&pts, false, 2.0, pal.accent);
        for (i, q) in pts.iter().enumerate() {
            if n <= 31 || hover == Some(i) {
                b.dot(*q, if hover == Some(i) { 5.0 } else { 2.5 }, pal.accent);
            }
        }
    }
    // As many names as fit.
    let widest = names.iter().map(|x| b.measure(x, TINY).x).fold(1.0, f32::max) + 10.0;
    let every = ((widest / w).ceil() as usize).max(1);
    for (i, name) in names.iter().enumerate() {
        if (n - 1 - i) % every == 0 {
            b.text(Pos2::new(x(i), plot.bottom() + 5.0), At::MidTop, name, TINY, pal.weak);
        }
    }
    if max <= 0.0 && hover.is_none() {
        b.text(plot.center(), At::Mid, "Nothing in this time", 13.0, pal.weak);
    }
    Box::new(hit)
}

/// A ring with its names and shares beside it.
fn ring(b: &mut Brush, rect: Rect, at: Option<Pos2>, pal: &Palette, parts: &[(String, f64)], space: bool, middle: &str) -> Hit {
    let total: f64 = parts.iter().map(|p| p.1).sum();
    let count = parts.len();
    let each = (rect.height() / count as f32).clamp(16.0, 24.0);
    let rows = count as f32 * each;
    let d = (rect.height() - 12.0).min(rect.width() * 0.42).clamp(60.0, 300.0);
    let c = Pos2::new(rect.left() + d / 2.0 + 6.0, rect.center().y);
    let (thick, r) = (d * 0.17, d / 2.0 - d * 0.085);
    let names = c.x + d / 2.0 + 24.0;
    let row = move |i: usize| Rect::from_min_size(Pos2::new(names - 8.0, rect.center().y - rows / 2.0 + i as f32 * each), Vec2::new(rect.right() - names + 8.0, each));
    let spans = ring_spans(&parts.iter().map(|x| x.1).collect::<Vec<_>>());
    // What the pointer is on: a part of the ring or its name.
    let hit = {
        let spans = spans.clone();
        move |q: Pos2| {
            let v = q - c;
            if (v.length() - r).abs() < thick / 2.0 + 2.0 {
                let turn = (v.x.atan2(-v.y) as f64 / std::f64::consts::TAU).rem_euclid(1.0);
                spans.iter().find(|s| turn < s.2).map(|s| s.0)
            } else {
                (0..count).find(|i| row(*i).contains(q))
            }
        }
    };
    let on = at.and_then(&hit);
    for &(i, from, to) in &spans {
        b.poly(&ring_part(c, r, from, to, if on == Some(i) { thick + 6.0 } else { thick }), colour(i, pal));
    }
    let (big, below) = match on {
        Some(i) => (format!("{:.0} %", parts[i].1 * 100.0 / total), value(parts[i].1, space)),
        None => (value(total, space), middle.to_string()),
    };
    b.text(c - Vec2::new(0.0, 7.0), At::Mid, &big, (d * 0.11).clamp(13.0, 24.0), pal.text);
    b.text(c + Vec2::new(0.0, 13.0), At::Mid, &below, TINY, pal.weak);
    for (i, (name, v)) in parts.iter().enumerate() {
        let q = row(i);
        if on == Some(i) {
            b.fill(q, ROUND_SMALL, pal.hover);
        }
        let y = q.center().y;
        b.fill(Rect::from_center_size(Pos2::new(names + 5.0, y), Vec2::splat(10.0)), ROUND_BAR, colour(i, pal));
        let share = format!("{}   {:.0} %", value(*v, space), v * 100.0 / total);
        let wr = b.text(Pos2::new(q.right() - 6.0, y), At::RightMid, &share, 13.0, pal.weak);
        fitted(b, Pos2::new(names + 18.0, y), name, 13.0, pal.text, wr.left() - names - 26.0);
    }
    Box::new(hit)
}

/// Text that ends in dots when there's no room for all of it.
fn fitted(b: &mut Brush, at: Pos2, text: &str, size: f32, color: Color32, room: f32) {
    let room = room.max(20.0);
    if b.measure(text, size).x <= room {
        b.text(at, At::LeftMid, text, size, color);
        return;
    }
    let all: Vec<char> = text.chars().collect();
    let cut = |n: usize| all[..n].iter().collect::<String>() + "\u{2026}";
    let (mut fits, mut over) = (0, all.len());
    while over - fits > 1 {
        let n = (fits + over) / 2;
        if b.measure(&cut(n), size).x <= room { fits = n } else { over = n }
    }
    b.text(at, At::LeftMid, &cut(fits), size, color);
}

/// Lying bars, one per name.
fn bars(b: &mut Brush, rect: Rect, at: Option<Pos2>, pal: &Palette, parts: &[(String, f64)], space: bool, coloured: bool) -> Hit {
    let max = parts.iter().map(|p| p.1).fold(0.0, f64::max);
    let names = (rect.width() * 0.36).min(230.0);
    let count = parts.len();
    let each = (rect.height() / count as f32).clamp(18.0, 34.0);
    let thick = (each * 0.52).clamp(9.0, 16.0);
    let hit = move |q: Pos2| rect.contains(q).then(|| ((q.y - rect.top()) / each) as usize).filter(|i| *i < count);
    let on = at.and_then(hit);
    for (i, (name, v)) in parts.iter().enumerate() {
        let r = Rect::from_min_size(rect.min + Vec2::new(0.0, i as f32 * each), Vec2::new(rect.width(), each));
        if on == Some(i) {
            b.fill(r, ROUND_SMALL, pal.hover);
        }
        fitted(b, Pos2::new(r.left() + 4.0, r.center().y), name, 13.0, pal.text, names - 10.0);
        let room = (r.width() - names - 64.0).max(20.0);
        let full = Rect::from_min_size(Pos2::new(r.left() + names, r.center().y - thick / 2.0), Vec2::new(room, thick));
        b.fill(full, ROUND_SMALL, pal.tile);
        b.fill(Rect::from_min_size(full.min, Vec2::new((room * (*v / max) as f32).max(3.0), thick)), ROUND_SMALL, if coloured { colour(i, pal) } else { pal.accent });
        b.text(Pos2::new(full.right() + 8.0, r.center().y), At::LeftMid, &value(*v, space), 13.0, pal.weak);
    }
    Box::new(hit)
}

/// Squares in columns and rows from `o`: which one is at a point.
fn square(o: Pos2, cell: Vec2, columns: usize, rows: usize, q: Pos2) -> Option<(usize, usize)> {
    let v = q - o;
    (v.x >= 0.0 && v.y >= 0.0 && v.x < columns as f32 * cell.x && v.y < rows as f32 * cell.y).then(|| ((v.x / cell.x) as usize, (v.y / cell.y) as usize))
}

/// Weekdays down, hours across.
fn hours_map(b: &mut Brush, rect: Rect, at: Option<Pos2>, pal: &Palette, cells: &[[f64; 24]; 7]) -> Hit {
    // Fills the card: squares where there's room, else taller or wider ones.
    let cell = Vec2::new(((rect.width() - 32.0) / 24.0).max(4.0), ((rect.height() - 18.0) / 7.0).clamp(8.0, 56.0));
    let max = cells.iter().flatten().copied().fold(0.0, f64::max);
    let o = rect.min + Vec2::new(32.0, ((rect.height() - 18.0 - cell.y * 7.0) / 2.0).max(0.0));
    let hit = move |q: Pos2| square(o, cell, 24, 7, q).map(|(h, d)| d * 24 + h);
    let on = at.and_then(hit);
    for (d, row) in cells.iter().enumerate() {
        b.text(Pos2::new(rect.left(), o.y + (d as f32 + 0.5) * cell.y), At::LeftMid, WEEKDAYS[d], TINY, pal.weak);
        for (h, v) in row.iter().enumerate() {
            let r = Rect::from_min_size(o + Vec2::new(h as f32 * cell.x, d as f32 * cell.y), cell).shrink(1.0);
            b.fill(r, ROUND_BAR, heat(*v, max, pal));
            if on == Some(d * 24 + h) {
                b.edge(r.expand(1.5), ROUND_BAR + 1.5, 1.5, pal.text);
            }
        }
    }
    for h in (0..24).step_by(3) {
        b.text(Pos2::new(o.x + (h as f32 + 0.5) * cell.x, o.y + cell.y * 7.0 + 4.0), At::MidTop, &format!("{h:02}"), TINY, pal.weak);
    }
    Box::new(hit)
}

/// The last year, a square a day.
fn year_map(b: &mut Brush, rect: Rect, at: Option<Pos2>, pal: &Palette, amounts: &[f64], first: i64) -> Hit {
    let wide = ((rect.width() - 32.0) / 53.0).max(3.0);
    let cell = Vec2::new(wide, ((rect.height() - 22.0) / 7.0).clamp(4.0, (wide * 2.2).max(14.0)));
    let o = rect.min + Vec2::new(32.0, 18.0 + ((rect.height() - 22.0 - cell.y * 7.0) / 2.0).max(0.0));
    let max = amounts.iter().copied().fold(0.0, f64::max);
    let count = amounts.len();
    let hit = move |q: Pos2| square(o, cell, 53, 7, q).map(|(w, d)| w * 7 + d).filter(|i| *i < count);
    let on = at.and_then(hit);
    for d in [0, 2, 4, 6] {
        b.text(Pos2::new(rect.left(), o.y + (d as f32 + 0.5) * cell.y), At::LeftMid, WEEKDAYS[d], 10.0, pal.weak);
    }
    let mut last = 0;
    for (i, v) in amounts.iter().enumerate() {
        let (col, row) = (i / 7, i % 7);
        let day = first + i as i64;
        let (_, m, _) = date(day);
        if row == 0 && m != last {
            // Not over the edge, and not onto the month before it.
            if col < 51 && (last != 0 || date(day + 14).1 == m) {
                b.text(Pos2::new(o.x + col as f32 * cell.x, o.y - 18.0), At::LeftTop, MONTHS[(m - 1) as usize], 10.0, pal.weak);
            }
            last = m;
        }
        let r = Rect::from_min_size(o + Vec2::new(col as f32 * cell.x, row as f32 * cell.y), cell).shrink(if cell.x < 7.0 { 0.5 } else { 1.0 });
        b.fill(r, ROUND_MARK, heat(*v, max, pal));
        if on == Some(i) {
            b.edge(r.expand(1.5), ROUND_MARK + 1.5, 1.5, pal.text);
        }
    }
    Box::new(hit)
}

fn heat(v: f64, max: f64, pal: &Palette) -> Color32 {
    if v <= 0.0 { pal.tile } else { pal.tile.towards(pal.accent, 0.22 + 0.78 * (v / max.max(1e-9)).sqrt() as f32) }
}

const CARD_H: f32 = 52.0;

// ---------------------------------------------------------------- the page

/// The diagrams in the order they're shown, and how many columns each takes when there are that
/// many: the wide ones fill two.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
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

const PIN: &str = "\u{E718}";
const HIDE: &str = "\u{ED1A}";

/// A small icon button.
fn tool(id: &'static str, i: &str, on: bool, pal: &Palette, tip: &'static str, act: impl Fn(&mut Window, &mut Cx) + 'static) -> Stateful<Div> {
    let over = pal.sep;
    let shown = if on { icon(i, 13.0, pal.accent) } else { icon_over("tool", i, 13.0, pal.weak, pal.text) };
    crate::icons::reach(div().id(id).relative()).group("tool").flex().flex_none().w(px(24.0)).h(px(20.0)).items_center().justify_center().rounded(px(ROUND_SMALL)).cursor_default().hover(move |s| s.bg(over)).child(shown).on_click(move |_, w, cx| act(w, cx)).tip(tip)
}

/// Changes the settings (through `App::edit`).
type Put = Rc<dyn Fn(Box<dyn FnOnce(&mut Settings)>, &mut Window, &mut Cx)>;

fn puts(put: &Put, f: impl Fn(&mut Settings) + Clone + 'static) -> impl Fn(&mut Window, &mut Cx) + 'static {
    let put = put.clone();
    move |w, cx| {
        let f = f.clone();
        put(Box::new(move |s| f(s)), w, cx)
    }
}

/// Which diagrams are shown, which come first, and in how many columns.
fn diagrams_menu(choice: &Choice, put: &Put, window: &Window) -> Div {
    let p = pal();
    let columns = [(0, "As fits"), (1, "1"), (2, "2"), (3, "3"), (4, "4")].map(|(n, t)| pick(t, choice.columns == n, t, puts(put, move |s| s.stats_columns = n)));
    let lines = shown(&choice.pinned, &[]).into_iter().map(|c| {
        let id = c.id();
        let at = choice.pinned.iter().position(|p| *p == id);
        let hide = puts(put, {
            let id = id.clone();
            move |s| flip(&mut s.stats_hidden, id.clone())
        });
        let up = at.map(|i| {
            let place = div().flex_none().w(px(24.0));
            if i > 0 { place.child(tool("up", "\u{E70E}", false, &p, "Further up", puts(put, move |s| if i < s.stats_pinned.len() { s.stats_pinned.swap(i, i - 1) }))) } else { place }
        });
        let on = !choice.hidden.contains(&id);
        row()
            .id(c.name())
            .w(px(250.0))
            .child(div().flex_1().min_w_0().child(check("show", on, c.name(), move |_, w, cx| hide(w, cx))))
            .children(up)
            .child(tool("pin", PIN, at.is_some(), &p, if at.is_some() { "Unpin" } else { "Pin to the top" }, puts(put, move |s| flip(&mut s.stats_pinned, id.clone()))))
    });
    let high = (f32::from(window.viewport_size().height) - 300.0).clamp(120.0, 400.0);
    col()
        .max_w(px(280.0))
        .child(strong("Columns").whitespace_nowrap())
        .child(row().gap(px(3.0)).children(columns))
        .child(strong("Show, and pin to the top").whitespace_nowrap().mt(px(6.0)))
        .child(scroll("stats-diagrams", col().gap(px(3.0)).children(lines)).most(high))
        .child(row().gap(px(4.0)).mt(px(6.0)).child(pick("show-all", false, "Show all", puts(put, |s| s.stats_hidden.clear()))).child(pick("unpin-all", false, "Unpin all", puts(put, |s| s.stats_pinned.clear()))))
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

/// How the person wants the diagrams.
#[derive(Clone)]
struct Choice {
    columns: u32,
    pinned: Vec<String>,
    hidden: Vec<String>,
}

/// Where the pointer is on the diagrams.
#[derive(Default)]
struct Pointer {
    /// It moved here, over this diagram and part, with the page scrolled this far.
    at: Cell<Option<(Chart, Option<usize>, Pos2, f32)>>,
    pressed: Cell<Option<usize>>,
    /// The diagram whose card it's on.
    card: Cell<Option<Chart>>,
    /// What a part says is shown once the pointer has rested, then goes along with it.
    tip: Cell<bool>,
    resting: RefCell<Option<Task<()>>>,
    /// Where the parts of the diagrams are, as drawn last.
    hits: RefCell<HashMap<Chart, Hit>>,
}

impl Pointer {
    fn part(&self, c: Chart, q: Pos2) -> Option<usize> {
        self.hits.borrow().get(&c).and_then(|h| h(q))
    }

    /// It moved: draw again when it came to another part, or takes a tip along.
    fn moved(self: &Rc<Self>, c: Chart, q: Pos2, scrolled: f32, window: &mut Window, cx: &mut Cx) {
        let now = Some((c, self.part(c, q), q, scrolled));
        let before = self.at.replace(now);
        if self.tip.get() || before.map(|b| (b.0, b.1)) != now.map(|b| (b.0, b.1)) {
            window.refresh();
        }
        if !self.tip.get() {
            let this = self.clone();
            *self.resting.borrow_mut() = Some(window.spawn(cx, async move |cx| {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let _ = cx.update(|window, _| {
                    this.tip.set(true);
                    window.refresh();
                });
            }));
        }
    }
}

/// What the numbers are worked out from: worked out again only when one of these changes.
#[derive(Clone, PartialEq)]
struct Key {
    items: Option<u64>,
    filter: Filter,
    by_space: bool,
    span: Span,
    today: i64,
    /// How many names fit in a ring's card and in one with bars.
    names: (usize, usize),
}

/// What a click on a part of a diagram does.
#[derive(Clone)]
enum Act {
    Pick(Pick),
    Show(PathBuf),
    Nothing,
}

/// A diagram, worked out: what's beside its name, and what each part says and does.
struct Drawing {
    title: String,
    side: String,
    plot: Plot,
    parts: Vec<(String, Act)>,
}

/// Everything on the page, worked out.
struct Numbers {
    cards: [(String, &'static str); 8],
    charts: Vec<Rc<Drawing>>,
    notes: Vec<String>,
}

impl StatsPage {
    /// What is known of each capture, made again after every change of the history. (Not only when their number
    /// or size changes: a capture that was moved has another place.) `often`: files are moved one after the
    /// other now, and once in a while is enough.
    fn follow(&mut self, items: &Items, often: bool) {
        const WHILE: std::time::Duration = std::time::Duration::from_secs(3);
        let waits = often && self.recs.len() == items.len() && self.followed.is_some_and(|t| t.elapsed() < WHILE);
        if self.version != Some(items.version()) && !waits {
            self.followed = Some(std::time::Instant::now());
            self.recs = Rc::new(records(items));
            self.version = Some(items.version());
        }
    }

    /// The page: the filters and the diagrams.
    pub fn show(&mut self, s: &Settings, items: &Items, moving: bool, window: &mut Window, cx: &mut Context<App>) -> AnyElement {
        self.follow(items, moving);
        if self.recs.is_empty() {
            return weak("No captures yet. The diagrams fill up as you take screenshots and recordings.").pt(px(20.0)).into_any_element();
        }
        let n = crate::naming::now();
        let today = days(n.year as i64, n.month as i64, n.day as i64);
        let set: Change = Rc::new(App::with(cx, |app, f: Box<dyn FnOnce(&mut Filter)>, _, _| app.refilter(f)));
        let put: Put = Rc::new(App::with(cx, |app, f: Box<dyn FnOnce(&mut Settings)>, _, cx| app.edit(cx, f)));
        let choice = Choice { columns: s.stats_columns, pinned: s.stats_pinned.clone(), hidden: s.stats_hidden.clone() };
        // Preview of the filter menus' contents, for checking how they look.
        if std::env::var("SHARECRAB_PREVIEW_WINDOW").as_deref() == Ok("stats-menus") {
            let p = pal();
            let [dates, times] = self.filter.preview(&set, today);
            let menus = [dates, times, diagrams_menu(&choice, &put, window)];
            return col().items_start().gap(px(10.0)).children(menus.map(|m| div().p(px(6.0)).rounded(px(ROUND)).bg(p.window).border_1().border_color(p.button_hover).child(m))).into_any_element();
        }
        // What every diagram counts, how far back the time ones look, and the filters. Always in reach.
        let mut bar = wrap().flex_none().gap(px(4.0));
        for (v, t) in [(false, "Captures"), (true, "Space")] {
            bar = bar.child(pick(t, self.by_space == v, t, App::on(cx, move |app, _, _| app.stats_page.by_space = v)));
        }
        bar = bar.child(div().w(px(6.0)));
        // With dates picked, the time diagrams show exactly those.
        if self.filter.range.is_none() {
            for (v, t) in [(Span::Days, "30 days"), (Span::Weeks, "26 weeks"), (Span::Months, "12 months"), (Span::Years, "Years")] {
                bar = bar.child(pick(t, self.span == v, t, App::on(cx, move |app, _, _| app.stats_page.span = v)));
            }
            bar = bar.child(div().w(px(6.0)));
        }
        let (mine, change) = (choice.clone(), put.clone());
        bar = bar.child(weak("Filter")).children(self.filter.bar(&set, &self.recs, today)).child(div().w(px(6.0))).child(menu("Diagrams", 0, move |w, _| diagrams_menu(&mine, &change, w).into_any_element()));
        let view = View {
            recs: self.recs.clone(),
            key: Key { items: self.version, filter: self.filter.clone(), by_space: self.by_space, span: self.span, today, names: (0, 0) },
            worked: self.worked.clone(),
            pointer: self.pointer.clone(),
            scroll: self.scroll.clone(),
            choice,
            set: set.clone(),
            put,
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(bar)
            .children(self.filter.any().then(|| wrap().flex_none().gap(px(4.0)).pt(px(4.0)).children(self.filter.chips(&set))))
            // How many columns and rows fit is known once its place is.
            .child(div().flex_1().min_h_0().mt(px(4.0)).child(
                canvas(
                    move |b, window, cx| {
                        let mut page = view.page(b.into(), window);
                        page.prepaint_as_root(b.origin, b.size.into(), window, cx);
                        page
                    },
                    |_, mut page, window, cx| page.paint(window, cx),
                )
                .size_full(),
            ))
            .into_any_element()
    }
}

/// The part of the page under the filters.
struct View {
    recs: Rc<Vec<Rec>>,
    key: Key,
    worked: Rc<RefCell<Option<(Key, Rc<Numbers>)>>>,
    pointer: Rc<Pointer>,
    scroll: ScrollHandle,
    choice: Choice,
    set: Change,
    put: Put,
}

impl View {
    fn page(mut self, place: Rect, window: &Window) -> AnyElement {
        if !self.recs.iter().any(|r| self.key.filter.keeps(r)) {
            return weak("Nothing matches all of these filters.").pt(px(20.0)).into_any_element();
        }
        let p = pal();
        let width = place.width() - 12.0;
        let per = [8usize, 4, 2].into_iter().find(|n| (width + GAP) / *n as f32 - GAP >= 118.0).unwrap_or(2);
        let strip = (8 / per) as f32 * (CARD_H + GAP) - GAP;
        let fit = (((width + GAP) / (COLUMN + GAP)) as usize).clamp(1, 4);
        // A chosen number of columns holds while they stay readable.
        let most = (((width + GAP) / (200.0 + GAP)) as usize).clamp(1, 4);
        let columns = if self.choice.columns > 0 { (self.choice.columns as usize).min(most) } else { fit };
        let all = rows(columns, &shown(&self.choice.pinned, &self.choice.hidden));
        let h = row_height(place.height() - strip - GAP - 4.0, all.len());
        // How many names fit in what's left of a card.
        let fits = |each: f32| (((h - 68.0) / each) as usize).clamp(3, 14);
        self.key.names = (fits(20.0).min(8), fits(22.0));
        let numbers = self.numbers();
        let one = (width - GAP * (columns - 1) as f32) / columns as f32;
        let card = |(big, below): &(String, &'static str)| {
            col()
                .flex_1()
                .min_w_0()
                .h(px(CARD_H))
                .gap(px(0.0))
                .px(px(12.0))
                .pt(px(8.0))
                .rounded(px(CARD_ROUND))
                .bg(p.tile)
                .border_1()
                .border_color(p.sep)
                .child(div().truncate().text_size(px(18.0)).line_height(px(22.0)).child(big.clone()))
                .child(div().truncate().text_size(px(11.5)).line_height(px(17.0)).text_color(p.weak).child(*below))
        };
        let cards = numbers.cards.chunks(per).map(|line| div().flex().gap(px(GAP)).children(line.iter().map(card)));
        let hidden = all.is_empty().then(|| weak("All diagrams are hidden; the Diagrams button at the top shows them again."));
        let lines = all.into_iter().map(|line| div().flex().gap(px(GAP)).children(line.into_iter().map(|(c, n)| self.card(c, &numbers.charts[c as usize], one * n as f32 + GAP * (n - 1) as f32, h))));
        let notes = numbers.notes.iter().map(|t| small(t.clone()));
        let body = col()
            .w(px(width))
            .gap(px(GAP))
            .children(cards)
            .children(hidden)
            .children(lines)
            .child(col().gap(px(4.0)).pb(px(14.0)).children(notes));
        div().size_full().child(scroll("stats", body).handle(&self.scroll)).children(self.tip(&numbers, window)).into_any_element()
    }

    /// The numbers, worked out again when what they come from has changed.
    fn numbers(&self) -> Rc<Numbers> {
        let mut kept = self.worked.borrow_mut();
        if let Some((_, n)) = kept.as_ref().filter(|k| k.0 == self.key) {
            return n.clone();
        }
        let k = &self.key;
        let mut recs: Vec<&Rec> = self.recs.iter().filter(|r| k.filter.keeps(r)).collect();
        let second = second_entries(&recs);
        second.iter().for_each(|(n, r)| recs[*n] = r);
        let look = Look { recs, by_space: k.by_space, span: k.span, range: k.filter.range, today: k.today };
        let copies: Vec<u64> = look.recs.iter().filter(|r| r.copy).map(|r| r.space()).collect();
        let mut notes = vec!["Click a part of a diagram to filter by it; the buttons at the top take filters away again.".to_string(), "Sizes are those noted in the history; files moved or deleted since are still counted. A program is known when its name is in the file name.".to_string()];
        if !copies.is_empty() {
            let size = human_size(copies.iter().sum());
            notes.insert(0, match copies.len() {
                1 => format!("1 capture is on this PC twice, in different folders; the second copy takes {size}. It counts as one capture."),
                n => format!("{n} captures are on this PC twice, in different folders; the second copies take {size}. They count as one capture each."),
            });
        }
        let n = Rc::new(Numbers { cards: look.numbers(), charts: CHARTS.iter().map(|c| Rc::new(look.chart(*c, k.names))).collect(), notes });
        *kept = Some((k.clone(), n.clone()));
        n
    }

    fn card(&self, c: Chart, d: &Rc<Drawing>, w: f32, h: f32) -> AnyElement {
        let p = pal();
        let inside = Palette { bg: p.tile, tile: p.tile.towards(p.text, 0.08), hover: p.tile.towards(p.text, 0.05), sep: p.tile.towards(p.text, 0.12), ..p };
        // Pointing at a diagram shows its pin and hide buttons; a pinned one always its pin.
        let pinned = self.choice.pinned.contains(&c.id());
        let over = self.pointer.card.get() == Some(c);
        let tools = if over { 50.0 } else if pinned { 26.0 } else { 0.0 };
        let hide = over.then(|| tool("hide", HIDE, false, &inside, "Hide this diagram (the Diagrams button shows it again)", puts(&self.put, move |s| s.stats_hidden.push(c.id()))));
        let pin = (tools > 0.0).then(|| tool("pin", PIN, pinned, &inside, if pinned { "Unpin" } else { "Pin to the top" }, puts(&self.put, move |s| flip(&mut s.stats_pinned, c.id()))));
        let title = div()
            .flex_none()
            .flex()
            .items_center()
            .h(px(24.0))
            .pb(px(6.0))
            .gap(px(8.0))
            .child(div().flex_1().min_w_0().truncate().child(d.title.clone()))
            .child(div().flex_none().mr(px(tools)).text_size(px(TINY)).text_color(p.weak).child(d.side.clone()));
        let legend = matches!(d.plot, Plot::Year { .. }).then(|| {
            let word = |t: &'static str| div().text_size(px(TINY)).text_color(p.weak).child(t);
            row().flex_none().h(px(20.0)).gap(px(4.0)).child(word("Less")).children([0.0, 0.1, 0.35, 0.65, 1.0].map(|k| div().size(px(11.0)).rounded(px(ROUND_MARK)).bg(heat(k, 1.0, &inside)))).child(word("More"))
        });
        let pointer = self.pointer.clone();
        div()
            .id(SharedString::from(c.id()))
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(CARD_ROUND))
            .bg(p.tile)
            .border_1()
            .border_color(p.sep)
            .on_hover(move |on, window, _| {
                if *on || pointer.card.get() == Some(c) {
                    pointer.card.set(on.then_some(c));
                    window.refresh();
                }
            })
            .child(title)
            .child(if d.plot.empty() { weak("Nothing yet") } else { div().flex_1().min_h_0().child(self.drawn(c, d, inside)) })
            .children(legend)
            .child(div().absolute().top(px(9.0)).right(px(8.0)).flex().children(hide).children(pin))
            .into_any_element()
    }

    /// A diagram, with what pointing at it and clicking it do.
    fn drawn(&self, c: Chart, d: &Rc<Drawing>, pal: Palette) -> impl IntoElement {
        let (seen, plot) = (self.pointer.clone(), d.clone());
        let (pointer, d, set, scroll) = (self.pointer.clone(), d.clone(), self.set.clone(), self.scroll.clone());
        let on = self.pointer.at.get().is_some_and(|a| a.0 == c && a.1.is_some());
        pad(
            "plot",
            move |b, r, over| {
                // Not what's scrolled out of sight.
                if Rect::from(b.window.content_mask().bounds).intersects(r) {
                    let at = over.then(|| b.window.mouse_position().into());
                    let hit = plot.plot.draw(b, r, at, &pal);
                    seen.hits.borrow_mut().insert(c, hit);
                }
            },
            move |t, window, cx| match t.press {
                Press::Over => pointer.moved(c, t.at, scroll.offset().y.into(), window, cx),
                Press::Down if t.button == MouseButton::Left => pointer.pressed.set(pointer.part(c, t.at)),
                Press::Up if t.button == MouseButton::Left => {
                    let part = pointer.part(c, t.at).filter(|i| pointer.pressed.take() == Some(*i));
                    match part.and_then(|i| d.parts.get(i)).map(|x| x.1.clone()) {
                        Some(Act::Pick(p)) => does(&set, move |f| f.pick(p.clone()))(window, cx),
                        Some(Act::Show(path)) => crate::tasks::show_in_folder(&path),
                        _ => {}
                    }
                }
                _ => {}
            },
        )
        .cursor(if on { CursorStyle::PointingHand } else { CursorStyle::Arrow })
    }

    /// What the part under the pointer says, beside the pointer.
    fn tip(&self, numbers: &Numbers, window: &Window) -> Option<AnyElement> {
        let here = |a: &(Chart, Option<usize>, Pos2, f32)| a.2 == window.mouse_position().into() && a.3 == f32::from(self.scroll.offset().y);
        let part = self.pointer.at.get().filter(here).and_then(|(c, _, q, _)| Some((c, self.pointer.part(c, q)?, q)));
        let Some((c, i, q)) = part else {
            self.pointer.tip.set(false);
            return None;
        };
        let says = numbers.charts[c as usize].parts.get(i).filter(|_| self.pointer.tip.get())?.0.clone();
        let p = pal();
        let said = div().max_w(px(380.0)).px(px(9.0)).py(px(6.0)).rounded(px(ROUND_TIP)).bg(p.window).border_1().border_color(p.button_hover).font_family(text_font()).text_size(px(SMALL)).line_height(relative(1.3)).child(says);
        // Beside the pointer, not under it.
        Some(deferred(anchored().position(q.into()).offset(point(px(8.0), px(14.0))).snap_to_window_with_margin(px(8.0)).child(said)).with_priority(1).into_any_element())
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
    /// The numbers at the top.
    fn numbers(&self) -> [(String, &'static str); 8] {
        let today = self.today;
        let bytes: u64 = self.recs.iter().map(|x| x.space()).sum();
        let r: Vec<&Rec> = self.recs.iter().copied().filter(|x| !x.copy).collect();
        let since = |d: i64| r.iter().filter(|x| x.day.is_some_and(|y| y > today - d && y <= today)).count();
        let sized: Vec<u64> = r.iter().filter(|x| x.kind == 0 && x.space() > 0).map(|x| x.bytes).collect();
        let average = if sized.is_empty() { "\u{2014}".to_string() } else { human_size(sized.iter().sum::<u64>() / sized.len() as u64) };
        let (streak, longest) = streaks(r.iter().filter_map(|x| x.day), today);
        let d = |n: i64| if n == 1 { "1 day".to_string() } else { format!("{n} days") };
        [
            (r.len().to_string(), "captures in all"),
            (since(7).to_string(), "in the last 7 days"),
            (since(1).to_string(), "today"),
            (human_size(bytes), "space used"),
            (average, "average screenshot"),
            // (The link can be with the second copy of a file.)
            (self.recs.iter().filter(|x| !x.host.is_empty()).map(|x| x.capture).collect::<std::collections::HashSet<_>>().len().to_string(), "uploaded"),
            (d(streak), "in a row right now"),
            (d(longest), "longest in a row"),
        ]
    }

    /// Work out one diagram; `ring_names` and `bar_names` fit in a card.
    fn chart(&self, c: Chart, (ring_names, bar_names): (usize, usize)) -> Drawing {
        // Up to today, or the dates picked.
        let today = self.range.map(|(_, b)| b.min(self.today)).unwrap_or(self.today);
        let first = self.range.map(|(a, _)| {
            // Not from long before the first capture.
            let seen = self.recs.iter().filter_map(|r| r.day).min().unwrap_or(a);
            if today - a > 400 { a.max(seen) } else { a }.min(today)
        });
        let steps = first.map(|f| step(f, today)).unwrap_or(self.span);
        let space = self.by_space;
        let amount = |r: &Rec| if space { r.space() as f64 } else { f64::from(u8::from(!r.copy)) };
        let dated = || -> Vec<(i64, f64)> { self.recs.iter().filter_map(|r| r.day.map(|d| (d, amount(r)))).collect() };
        let what = if space { "space" } else { "captures" };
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
        let drawing = |side: String, plot: Plot, parts: Vec<(String, Act)>| Drawing { title: c.name().into(), side, plot, parts };
        // Upright bars: each says its full name and value.
        let upright = |side: &str, b: Vec<Bucket>, space: bool, act: &dyn Fn(usize) -> Pick| {
            let parts = b.iter().enumerate().map(|(i, x)| (format!("{}\n{}", x.1, plural(x.2, space)), Act::Pick(act(i)))).collect();
            let (names, vals) = b.into_iter().map(|x| (x.0, x.2)).unzip();
            drawing(side.into(), Plot::Time { names, vals, look: Shape1::Bars, space }, parts)
        };
        // A name stands for itself, but not "All others".
        let acts = |l: &[(String, f64)], act: &dyn Fn(String) -> Option<Pick>| -> Vec<Act> { l.iter().map(|x| Some(x.0.clone()).filter(|n| n != OTHERS).and_then(act).map_or(Act::Nothing, Act::Pick)).collect() };
        let ring = |l: Vec<(String, f64)>, act: &dyn Fn(String) -> Option<Pick>| {
            let parts = l.iter().map(|x| x.0.clone()).zip(acts(&l, act)).collect();
            drawing(what.into(), Plot::Ring { parts: l, space, middle: if space { "in all" } else { "captures" } }, parts)
        };
        let lying = |l: Vec<(String, f64)>, act: &dyn Fn(String) -> Option<Pick>| {
            let total: f64 = l.iter().map(|p| p.1).sum();
            let parts = l.iter().map(|(name, v)| format!("{name}\n{} ({:.1} %)", plural(*v, space), v * 100.0 / total)).zip(acts(&l, act)).collect();
            drawing(what.into(), Plot::Bars { parts: l, space, coloured: true }, parts)
        };
        match c {
            Chart::Time => {
                let b = buckets(&dated(), steps, today, first);
                let best = b.iter().max_by(|a, b| a.2.total_cmp(&b.2)).filter(|x| x.2 > 0.0).map(|x| format!("most: {}, {}", x.0, value(x.2, space))).unwrap_or_default();
                let ranges: Vec<_> = b.iter().map(|x| x.3).collect();
                Drawing { title: format!("Over time ({span})"), ..upright(&best, b, space, &|i| Pick::Days(ranges[i].0, ranges[i].1)) }
            }
            Chart::Total => {
                let list = dated();
                let b = buckets(&list, steps, today, first);
                // The running total starts with everything from before.
                let mut sum = list.iter().filter(|x| x.0 <= today).map(|x| x.1).sum::<f64>() - b.iter().map(|x| x.2).sum::<f64>();
                let vals: Vec<f64> = b
                    .iter()
                    .map(|x| {
                        sum += x.2;
                        sum
                    })
                    .collect();
                let parts = b.iter().zip(&vals).map(|(x, v)| (format!("{}\n{} up to here", x.1, plural(*v, space)), Act::Pick(Pick::Days(x.3.0, x.3.1)))).collect();
                drawing(what.into(), Plot::Time { names: b.into_iter().map(|x| x.0).collect(), vals, look: Shape1::Total, space }, parts)
            }
            Chart::ProgramRing => ring(names(&|r| r.program.as_str(), ring_names), &|n| Some(Pick::Program(n))),
            Chart::ProgramBars => lying(names(&|r| r.program.as_str(), bar_names), &|n| Some(Pick::Program(n))),
            Chart::Week => {
                let cells = cells();
                let parts = (0..7 * 24).map(|i| (i / 24, i % 24)).map(|(d, h)| (format!("{} {h:02}:00\u{2013}{:02}:00\n{}", WEEKDAYS[d], h + 1, plural(cells[d][h], space)), Act::Pick(Pick::Moment(d, h)))).collect();
                drawing(what.into(), Plot::Hours(cells), parts)
            }
            Chart::Hours => {
                let c = cells();
                upright(what, (0..24).map(|h| (format!("{h:02}"), format!("{h:02}:00\u{2013}{:02}:00", h + 1), c.iter().map(|d| d[h]).sum(), (0, 0))).collect(), space, &Pick::Hour)
            }
            Chart::Days => {
                let c = cells();
                let full = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
                upright(what, (0..7).map(|d| (WEEKDAYS[d].into(), full[d].into(), c[d].iter().sum(), (0, 0))).collect(), space, &Pick::Weekday)
            }
            Chart::Calendar => {
                let mut per: HashMap<i64, f64> = HashMap::new();
                for (d, v) in dated() {
                    *per.entry(d).or_default() += v;
                }
                let first = today - weekday(today) as i64 - 52 * 7;
                let best = per.iter().filter(|(d, _)| (first..=today).contains(*d)).max_by(|a, b| a.1.total_cmp(b.1).then(a.0.cmp(b.0))).map(|(d, v)| format!("busiest: {}, {}", day_text(*d), value(*v, space))).unwrap_or_default();
                let amounts: Vec<f64> = (first..=today).map(|d| per.get(&d).copied().unwrap_or(0.0)).collect();
                let parts = (first..).zip(&amounts).map(|(d, v)| (format!("{}\n{}", day_text(d), plural(*v, space)), Act::Pick(Pick::Days(d, d)))).collect();
                drawing(best, Plot::Year { days: amounts, first }, parts)
            }
            Chart::Kinds => ring(names(&|r| KINDS[r.kind], 4), &|n| KINDS.iter().position(|k| *k == n).map(Pick::Kind)),
            Chart::Formats => ring(names(&|r| r.format.as_str(), ring_names), &|n| Some(Pick::Format(n))),
            Chart::How => lying(names(&|r| r.source.as_str(), bar_names), &|n| Some(Pick::Source(n))),
            Chart::Where => lying(names(&|r| host_name(&r.host), bar_names), &|n| Some(Pick::Host(if n == host_name("") { String::new() } else { n }))),
            Chart::Sizes => {
                let mut counts = [0f64; 8];
                for size in self.recs.iter().filter(|r| !r.copy).filter_map(|r| r.size()) {
                    counts[size] += 1.0;
                }
                upright("captures up to this size", (0..8).map(|i| (SIZES[i].1.to_string(), SIZES[i].2.to_string(), counts[i], (0, 0))).collect(), false, &Pick::Size)
            }
            Chart::Biggest => {
                let mut big: Vec<&Rec> = self.recs.iter().copied().filter(|r| r.space() > 0 && !r.copy).collect();
                big.sort_by(|a, b| b.bytes.cmp(&a.bytes));
                big.truncate(bar_names);
                let name = |r: &Rec| std::path::Path::new(&r.path).file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                let parts = big.iter().map(|r| (format!("{}\n{}\nClick to show it in its folder", name(r), human_size(r.bytes)), Act::Show(PathBuf::from(&r.path)))).collect();
                drawing("click to show in folder".into(), Plot::Bars { parts: big.iter().map(|r| (name(r), r.bytes as f64)).collect(), space: true, coloured: false }, parts)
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
    fn the_busiest_day_is_in_the_diagram() {
        let today = days(2026, 12, 26);
        let line = |id: u32, unix: i64| format!("{{\"id\":{id},\"kind\":\"Image\",\"path\":\"/{id}.png\",\"unix\":{unix},\"bytes\":9}}\n");
        // Two of 1 June 2024, and one of 20 December 2026.
        let all = records(&crate::history::parse(&(line(1, 1_717_243_200) + &line(2, 1_717_243_300) + &line(3, 1_797_768_000))));
        let look = Look { recs: all.iter().collect(), by_space: false, span: Span::Months, range: None, today };
        let side = look.chart(Chart::Calendar, (6, 8)).side;
        assert!(side.contains("20 Dec"), "{side}");
    }

    #[test]
    fn a_copy_that_a_filter_leaves_alone_counts() {
        let line = |id: u32, dir: &str| format!("{{\"id\":{id},\"kind\":\"Image\",\"path\":\"/{dir}/a.png\",\"unix\":1700000000,\"bytes\":9}}\n");
        let all = records(&crate::history::parse(&(line(1, "one") + &line(2, "two"))));
        assert!(all[0].capture == all[1].capture && all[0].file != all[1].file);
        let copies = |of: &[&Rec]| second_entries(of).values().filter(|r| r.copy).count();
        assert_eq!((copies(&[&all[0], &all[1]]), copies(&[&all[1]])), (1, 0));
    }

    #[test]
    fn a_file_uploaded_twice_takes_its_space_once() {
        let line = |id: u32| format!("{{\"id\":{id},\"kind\":\"File\",\"path\":\"/a.pdf\",\"unix\":{},\"bytes\":9}}\n", 1_700_000_000 + id);
        let all = records(&crate::history::parse(&(line(1) + &line(2))));
        let second = second_entries(&all.iter().collect::<Vec<_>>());
        assert_eq!((all.len(), second.len(), second[&1].space()), (2, 1, 0));
        // One that a filter leaves alone has its space.
        assert!(all[1].bytes == 9 && second_entries(&[&all[1]]).is_empty());
        // Both are in the diagram of the sizes, as they are in the number of captures.
        let look = Look { recs: vec![&all[0], &second[&1]], by_space: false, span: Span::Months, range: None, today: days(2026, 12, 26) };
        let Plot::Time { vals, .. } = look.chart(Chart::Sizes, (6, 8)).plot else { panic!() };
        assert_eq!(vals.iter().sum::<f64>(), 2.0);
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
        let it = |path: &str, bytes| Item { id: 1, kind: Kind::Image, path: path.into(), time: "2026-11-24 10:00:00".into(), unix: 5, url: String::new(), uploads: Vec::new(), source: String::new(), width: 0, height: 0, bytes, window: String::new(), more: Default::default() };
        let r = records(&[it("C:/a/x.png", 10), it("C:/b/X.png", 10), it("C:/b/x.png", 11), it("C:/c/y.png", 0), it("C:/d/y.png", 0)]);
        let second = second_entries(&r.iter().collect::<Vec<_>>());
        assert_eq!((0..5).map(|n| second.get(&n).is_some_and(|x| x.copy)).collect::<Vec<_>>(), [false, true, false, false, false]);
        // One that a filter leaves alone is a capture.
        assert!(second_entries(&[&r[1]]).is_empty());
    }

    /// "Biggest" once opened the folder where a capture was before it was moved.
    #[test]
    fn a_moved_capture_has_its_new_place() {
        let mut items = Items::new(crate::history::parse(r#"{"id":1,"kind":"Image","path":"/a/x.png","unix":1,"bytes":10}"#));
        let mut page = StatsPage::default();
        page.follow(&items, false);
        let before = page.recs.clone();
        page.follow(&items, false);
        assert!(Rc::ptr_eq(&before, &page.recs), "nothing changed");
        items[0].moved_to(std::path::Path::new("/b/x.png"));
        page.follow(&items, true);
        assert_eq!(page.recs[0].path, "/a/x.png", "more of them are moved right now");
        page.follow(&items, false);
        assert_eq!(page.recs[0].path, "/b/x.png");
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

    /// Times with many captures (see `history_speed_with_many`).
    #[test]
    #[ignore]
    fn stats_speed_with_many() {
        use crate::history::many;
        for n in many::COUNTS {
            let items = crate::history::parse(&many::history(n, std::path::Path::new("/home/x/Pictures/Sharecrab")));
            let said = |what: &str, job: &mut dyn FnMut()| many::said("stats", n, what, job);
            let (all, mut page) = (Items::new(items.clone()), StatsPage::default());
            page.follow(&all, false);
            said("is it still the same, asked at each draw", &mut || page.follow(std::hint::black_box(&all), false));
            said("what each capture is", &mut || assert_eq!(records(&items).len(), n));
            let recs = records(&items);
            said("any left after the filter, at each draw", &mut || assert!(recs.iter().any(|r| Filter::default().keeps(r))));
            let look = Look { recs: recs.iter().collect(), by_space: false, span: Span::Months, range: None, today: days(2026, 12, 26) };
            said("all diagrams", &mut || { std::hint::black_box((look.numbers(), CHARTS.map(|c| look.chart(c, (6, 8)).parts.len()))); });
        }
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

/// The outline of a part of the ring: along its outside, and back along its inside. Its corners come
/// from its start and end turn only, so two parts that meet share exactly the same points.
fn ring_part(c: Pos2, r: f32, from: f64, to: f64, thick: f32) -> Vec<Pos2> {
    let (outer, inner) = (r + thick / 2.0, r - thick / 2.0);
    let steps = ring_steps(from, to, outer);
    let turn = |k: usize| if k == steps { to } else { from + (to - from) * k as f64 / steps as f64 };
    (0..=steps).map(|k| ring_point(c, turn(k), outer)).chain((0..=steps).rev().map(|k| ring_point(c, turn(k), inner))).collect()
}

/// How many steps a part of the ring takes: about one every 2 points along its outside.
fn ring_steps(a: f64, b: f64, outer: f32) -> usize {
    (((b - a) * std::f64::consts::TAU * outer as f64 / 2.0).ceil() as usize).max(1)
}

#[cfg(test)]
mod ring_tests {
    use super::*;

    /// Each part starts at exactly the turn the one before ends; together a full turn; the
    /// outlines' meeting points are the very same points.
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
        let parts: Vec<Vec<Pos2>> = spans.iter().map(|&(_, a, b)| ring_part(c, 60.0, a, b, 20.0)).collect();
        for (k, part) in parts.iter().enumerate() {
            let next = &parts[(k + 1) % parts.len()];
            let n = part.len() / 2;
            assert_eq!((part[n - 1], part[n]), (next[0], next[next.len() - 1]), "part {k} meets the next exactly");
        }
        // Drawn: every point in the middle of the band is in exactly one part.
        let inside = |part: &[Pos2], p: Pos2| {
            let crossed = |i: usize| {
                let (a, b) = (part[i], part[(i + 1) % part.len()]);
                (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x
            };
            (0..part.len()).filter(|i| crossed(*i)).count() % 2 == 1
        };
        for k in 0..720 {
            let p = ring_point(c, (k as f64 + 0.37) / 720.0, 60.0);
            assert_eq!(parts.iter().filter(|x| inside(x, p)).count(), 1, "a gap or an overlap at {k}/720 of a turn");
        }
    }

    #[test]
    fn a_link_of_the_second_copy_counts() {
        let line = |id: u32, dir: &str, url: &str| format!("{{\"id\":{id},\"kind\":\"Image\",\"path\":\"/{dir}/a.png\",\"unix\":1700000000,\"bytes\":9,\"url\":\"{url}\"}}\n");
        let all = records(&crate::history::parse(&(line(1, "one", "") + &line(2, "two", "https://x.test/a"))));
        let mut recs: Vec<&Rec> = all.iter().collect();
        let second = second_entries(&recs);
        second.iter().for_each(|(n, r)| recs[*n] = r);
        let look = Look { recs, by_space: false, span: Span::Months, range: None, today: days(2026, 12, 28) };
        assert_eq!(look.numbers()[5].0, "1");
    }
}
