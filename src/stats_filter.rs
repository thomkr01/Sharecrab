//! Filters of the Stats page: which captures the diagrams look at. Each is set from its own menu,
//! or by clicking a part of a diagram; every one in use shows as a small button that removes it.

use crate::stats::{date, day_text, days, pick, weekday, Rec, KINDS, MONTHS, SIZES, WEEKDAYS};
use crate::ui::Palette;
use eframe::egui::{self, Align2, CornerRadius, FontId, Pos2, Sense, Ui, Vec2};
use std::collections::{BTreeSet, HashMap};

/// One thing to filter by (clicked in a diagram or picked from a menu).
#[derive(Clone, PartialEq, Debug)]
pub enum Pick {
    Program(String),
    Kind(usize),
    Format(String),
    Source(String),
    /// "" = only on this PC.
    Host(String),
    Days(i64, i64),
    Hour(usize),
    Weekday(usize),
    /// A weekday and an hour together (the week's heat map).
    Moment(usize, usize),
    Size(usize),
}

#[derive(Clone, Default, PartialEq)]
pub struct Filter {
    programs: BTreeSet<String>,
    kinds: u32,
    formats: BTreeSet<String>,
    sources: BTreeSet<String>,
    hosts: BTreeSet<String>,
    /// First and last day.
    pub range: Option<(i64, i64)>,
    /// Bit sets; none set = all.
    hours: u32,
    weekdays: u32,
    sizes: u32,
    /// The month the date menu shows (year × 12 + month - 1), and whether its next click ends the range.
    month: Option<i64>,
    ending: bool,
    search: String,
}

/// Which of the sizes in `SIZES` a file belongs to.
pub fn size_of(bytes: u64) -> usize {
    SIZES.iter().position(|e| bytes < e.0 * 1024).unwrap_or(SIZES.len() - 1)
}

fn toggle(set: &mut BTreeSet<String>, v: String) {
    if !set.remove(&v) {
        set.insert(v);
    }
}

fn has(bits: u32, i: usize) -> bool {
    bits == 0 || bits & (1 << i) != 0
}

impl Filter {
    pub fn any(&self) -> bool {
        !(self.programs.is_empty() && self.formats.is_empty() && self.sources.is_empty() && self.hosts.is_empty())
            || self.kinds | self.hours | self.weekdays | self.sizes != 0
            || self.range.is_some()
    }

    /// The same captures, whatever the menus are showing.
    pub fn same(&self, o: &Filter) -> bool {
        let plain = |f: &Filter| Filter { month: None, ending: false, search: String::new(), ..f.clone() };
        plain(self) == plain(o)
    }

    /// Between the first and the last click on the calendar.
    pub fn half_done(&self) -> bool {
        self.ending
    }

    pub fn keeps(&self, r: &Rec) -> bool {
        let one = |set: &BTreeSet<String>, v: &str| set.is_empty() || set.contains(v);
        let dated = match r.day {
            Some(d) => self.range.is_none_or(|(a, b)| d >= a && d <= b) && has(self.weekdays, weekday(d)) && has(self.hours, r.hour),
            // Without a known time it can't be in any time asked for.
            None => self.range.is_none() && self.weekdays == 0 && self.hours == 0,
        };
        dated
            && one(&self.programs, &r.program)
            && one(&self.formats, &r.format)
            && one(&self.sources, &r.source)
            && one(&self.hosts, &r.host)
            && has(self.kinds, r.kind)
            && has(self.sizes, size_of(r.bytes))
    }

    /// Add the thing to the filter, or take it out again.
    pub fn pick(&mut self, p: Pick) {
        match p {
            Pick::Program(v) => toggle(&mut self.programs, v),
            Pick::Format(v) => toggle(&mut self.formats, v),
            Pick::Source(v) => toggle(&mut self.sources, v),
            Pick::Host(v) => toggle(&mut self.hosts, v),
            Pick::Kind(i) => self.kinds ^= 1 << i,
            Pick::Hour(i) => self.hours ^= 1 << i,
            Pick::Weekday(i) => self.weekdays ^= 1 << i,
            Pick::Size(i) => self.sizes ^= 1 << i,
            Pick::Moment(d, h) => {
                if (self.weekdays, self.hours) == (1 << d, 1 << h) {
                    (self.weekdays, self.hours) = (0, 0);
                } else {
                    (self.weekdays, self.hours) = (1 << d, 1 << h);
                }
            }
            Pick::Days(a, b) => self.range = if self.range == Some((a, b)) { None } else { Some((a, b)) },
        }
    }

    pub fn clear(&mut self) {
        *self = Filter::default();
    }

    /// The filters in use, in words, and what takes each away.
    fn in_use(&self) -> Vec<(String, Vec<Pick>)> {
        let mut v = Vec::new();
        if let Some((a, b)) = self.range {
            let text = if a == b { day_text(a) } else { format!("{} \u{2013} {}", short(a), short(b)) };
            v.push((text, vec![Pick::Days(a, b)]));
        }
        let bits = |n: usize, set: u32| (0..n).filter(|i| set & (1 << i) != 0).collect::<Vec<_>>();
        let on = bits(7, self.weekdays);
        if !on.is_empty() {
            v.push((on.iter().map(|i| WEEKDAYS[*i]).collect::<Vec<_>>().join(", "), on.into_iter().map(Pick::Weekday).collect()));
        }
        let on = bits(24, self.hours);
        if !on.is_empty() {
            v.push((hours_text(self.hours), on.into_iter().map(Pick::Hour).collect()));
        }
        v.extend(self.programs.iter().map(|p| (p.clone(), vec![Pick::Program(p.clone())])));
        v.extend(bits(4, self.kinds).into_iter().map(|i| (KINDS[i].to_string(), vec![Pick::Kind(i)])));
        v.extend(self.formats.iter().map(|p| (p.clone(), vec![Pick::Format(p.clone())])));
        v.extend(self.sources.iter().map(|p| (p.clone(), vec![Pick::Source(p.clone())])));
        v.extend(self.hosts.iter().map(|p| (host_name(p).to_string(), vec![Pick::Host(p.clone())])));
        v.extend(bits(SIZES.len(), self.sizes).into_iter().map(|i| (SIZES[i].2.to_string(), vec![Pick::Size(i)])));
        v
    }

    /// The filter menus, and a button for each filter in use.
    pub fn bar(&mut self, ui: &mut Ui, pal: &Palette, all: &[Rec], today: i64) {
        let dates = menu(ui, pal, "Dates", self.range.is_some() as usize, |ui| self.dates(ui, pal, today));
        if dates {
            self.ending = false;
        }
        menu(ui, pal, "Times", (self.hours != 0) as usize + (self.weekdays != 0) as usize, |ui| self.times(ui, pal));
        let count = |f: &dyn Fn(&Rec) -> String| -> Vec<(String, usize)> {
            let mut m: HashMap<String, usize> = HashMap::new();
            for r in all.iter().filter(|r| !r.copy) {
                *m.entry(f(r)).or_default() += 1;
            }
            let mut v: Vec<_> = m.into_iter().collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            v
        };
        let mut picks = Vec::new();
        let mut search = std::mem::take(&mut self.search);
        menu(ui, pal, "Programs", self.programs.len(), |ui| {
            list(ui, &count(&|r| r.program.clone()), &mut search, |v| self.programs.contains(v), |v| picks.push(Pick::Program(v.into())), |v| v);
        });
        menu(ui, pal, "Types", self.kinds.count_ones() as usize + self.formats.len(), |ui| {
            ui.strong("Kinds");
            for (i, name) in KINDS.iter().enumerate() {
                let n = all.iter().filter(|r| !r.copy && r.kind == i).count();
                let mut on = self.kinds & (1 << i) != 0;
                if (n > 0 || on) && ui.checkbox(&mut on, format!("{name}  ({n})")).changed() {
                    picks.push(Pick::Kind(i));
                }
            }
            ui.separator();
            ui.strong("File formats");
            list(ui, &count(&|r| r.format.clone()), &mut String::new(), |v| self.formats.contains(v), |v| picks.push(Pick::Format(v.into())), |v| v);
        });
        menu(ui, pal, "How captured", self.sources.len(), |ui| {
            list(ui, &count(&|r| r.source.clone()), &mut String::new(), |v| self.sources.contains(v), |v| picks.push(Pick::Source(v.into())), |v| v);
        });
        menu(ui, pal, "Online or here", self.hosts.len(), |ui| {
            list(ui, &count(&|r| r.host.clone()), &mut String::new(), |v| self.hosts.contains(v), |v| picks.push(Pick::Host(v.into())), host_name);
        });
        menu(ui, pal, "Size", self.sizes.count_ones() as usize, |ui| {
            for (i, s) in SIZES.iter().enumerate() {
                let n = all.iter().filter(|r| !r.copy && size_of(r.bytes) == i).count();
                let mut on = self.sizes & (1 << i) != 0;
                if ui.checkbox(&mut on, format!("{}  ({n})", s.2)).changed() {
                    picks.push(Pick::Size(i));
                }
            }
        });
        self.search = search;
        for p in picks {
            self.pick(p);
        }
    }

    /// The bigger menus drawn in place.
    pub fn preview(&mut self, ui: &mut Ui, pal: &Palette, _all: &[Rec], today: i64) {
        self.range = Some((today - 12, today - 6));
        egui::Frame::menu(ui.style()).show(ui, |ui| self.dates(ui, pal, today));
        ui.add_space(10.0);
        self.weekdays = 0x60;
        self.hours = 0xFC_0000;
        egui::Frame::menu(ui.style()).show(ui, |ui| self.times(ui, pal));
    }

    /// The filters in use; clicking one takes it away.
    pub fn chips(&mut self, ui: &mut Ui, pal: &Palette) {
        let mut away = Vec::new();
        for (text, picks) in self.in_use() {
            if pick(ui, pal, true, &format!("{text}   \u{00D7}")).on_hover_text("Take this filter away").clicked() {
                away = picks;
            }
        }
        for p in away {
            self.pick(p);
        }
        if pick(ui, pal, false, "Clear all filters").clicked() {
            self.clear();
        }
    }

    fn dates(&mut self, ui: &mut Ui, pal: &Palette, today: i64) {
        let (y, m, _) = date(today);
        let first = days(y, m, 1);
        let before = date(first - 1);
        let quick = [
            ("Today", (today, today)),
            ("Yesterday", (today - 1, today - 1)),
            ("Last 7 days", (today - 6, today)),
            ("Last 30 days", (today - 29, today)),
            ("This month", (first, today)),
            ("Last month", (days(before.0, before.1, 1), first - 1)),
            ("This year", (days(y, 1, 1), today)),
            ("Last year", (days(y - 1, 1, 1), days(y, 1, 1) - 1)),
        ];
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.set_width(96.0);
                for (t, r) in quick {
                    if ui.selectable_label(self.range == Some(r), t).clicked() {
                        self.range = Some(r);
                        self.ending = false;
                        let (y, m, _) = date(r.1);
                        self.month = Some(y * 12 + m - 1);
                    }
                }
                if ui.selectable_label(self.range.is_none(), "All time").clicked() {
                    self.range = None;
                    self.ending = false;
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                let mut month = self.month.unwrap_or(y * 12 + m - 1);
                ui.horizontal(|ui| {
                    if ui.button("\u{2039}").clicked() {
                        month -= 1;
                    }
                    ui.add_sized([130.0, 22.0], egui::Label::new(egui::RichText::new(format!("{} {}", MONTHS[month.rem_euclid(12) as usize], month.div_euclid(12))).strong()));
                    if ui.add_enabled(month < y * 12 + m - 1, egui::Button::new("\u{203A}")).clicked() {
                        month += 1;
                    }
                });
                self.month = Some(month);
                self.calendar(ui, pal, month, today);
                ui.label(egui::RichText::new(if self.ending { "Now click the last day." } else { "Click the first day, then the last." }).small().color(pal.weak));
            });
        });
    }

    /// A month to click days in.
    fn calendar(&mut self, ui: &mut Ui, pal: &Palette, month: i64, today: i64) {
        let cell = 26.0;
        let first = days(month.div_euclid(12), month.rem_euclid(12) + 1, 1);
        let start = first - weekday(first) as i64;
        let (r, resp) = ui.allocate_exact_size(Vec2::new(cell * 7.0, cell * 7.0), Sense::click());
        let p = ui.painter();
        for (i, d) in WEEKDAYS.iter().enumerate() {
            p.text(Pos2::new(r.left() + (i as f32 + 0.5) * cell, r.top() + cell / 2.0), Align2::CENTER_CENTER, &d[..2], FontId::proportional(11.0), pal.weak);
        }
        let at = |q: Pos2| {
            let (x, y) = (((q.x - r.left()) / cell) as i64, ((q.y - r.top()) / cell) as i64 - 1);
            ((0..7).contains(&x) && (0..6).contains(&y)).then(|| start + y * 7 + x).filter(|d| *d <= today)
        };
        let hover = resp.hover_pos().and_then(at);
        for i in 0..42 {
            let d = start + i;
            let (_, m, n) = date(d);
            let c = Pos2::new(r.left() + ((i % 7) as f32 + 0.5) * cell, r.top() + ((i / 7) as f32 + 1.5) * cell);
            let inside = self.range.is_some_and(|(a, b)| d >= a && d <= b);
            let square = egui::Rect::from_center_size(c, Vec2::splat(cell - 2.0));
            if inside {
                p.rect_filled(square, CornerRadius::same(4), pal.accent.gamma_multiply(0.55));
            } else if hover == Some(d) {
                p.rect_filled(square, CornerRadius::same(4), pal.hover);
            }
            if d == today {
                p.rect_stroke(square, CornerRadius::same(4), egui::Stroke::new(1.0, pal.accent), egui::StrokeKind::Inside);
            }
            let this = m == month.rem_euclid(12) + 1;
            let col = if d > today || !this { pal.weak.gamma_multiply(0.6) } else { pal.text };
            p.text(c, Align2::CENTER_CENTER, n.to_string(), FontId::proportional(12.0), col);
        }
        if resp.clicked() {
            if let Some(d) = resp.interact_pointer_pos().and_then(at) {
                self.click_day(d);
            }
        }
    }

    fn click_day(&mut self, d: i64) {
        match self.range {
            Some((a, _)) if self.ending => {
                self.range = Some((a.min(d), a.max(d)));
                self.ending = false;
            }
            _ => {
                self.range = Some((d, d));
                self.ending = true;
            }
        }
    }

    fn times(&mut self, ui: &mut Ui, pal: &Palette) {
        ui.strong("Days of the week");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for (i, d) in WEEKDAYS.iter().enumerate() {
                if pick(ui, pal, self.weekdays & (1 << i) != 0, d).clicked() {
                    self.weekdays ^= 1 << i;
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for (t, b) in [("Weekdays", 0x1F), ("Weekend", 0x60), ("All days", 0)] {
                if pick(ui, pal, self.weekdays == b, t).clicked() {
                    self.weekdays = b;
                }
            }
        });
        ui.add_space(8.0);
        ui.strong("Hours");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for (t, b) in [("Night 0\u{2013}6", 0x3Fu32), ("Morning 6\u{2013}12", 0xFC0), ("Afternoon 12\u{2013}18", 0x3_F000), ("Evening 18\u{2013}24", 0xFC_0000), ("All", 0)] {
                if pick(ui, pal, self.hours == b, t).clicked() {
                    self.hours = b;
                }
            }
        });
        ui.add_space(4.0);
        for row in 0..2 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for h in row * 12..row * 12 + 12 {
                    if pick(ui, pal, self.hours & (1 << h) != 0, &format!("{h:02}")).clicked() {
                        self.hours ^= 1 << h;
                    }
                }
            });
            ui.add_space(3.0);
        }
    }
}

fn host_name(h: &str) -> &str {
    if h.is_empty() { "Only on this PC" } else { h }
}

fn short(d: i64) -> String {
    let (y, m, dd) = date(d);
    format!("{dd} {} {y}", MONTHS[(m - 1) as usize])
}

/// "18–24, 02–03": runs of hours.
fn hours_text(bits: u32) -> String {
    let mut v = Vec::new();
    let mut h = 0;
    while h < 24 {
        if bits & (1 << h) != 0 {
            let from = h;
            while h < 24 && bits & (1 << h) != 0 {
                h += 1;
            }
            v.push(format!("{from:02}:00\u{2013}{h:02}:00"));
        } else {
            h += 1;
        }
    }
    v.join(", ")
}

/// A button that opens a menu which stays open while things are picked. True on opening it.
pub fn menu(ui: &mut Ui, pal: &Palette, name: &str, on: usize, add: impl FnOnce(&mut Ui)) -> bool {
    let text = if on > 0 { format!("{name} ({on})  \u{2304}") } else { format!("{name}  \u{2304}") };
    let resp = pick(ui, pal, on > 0, &text);
    egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_min_width(180.0);
        add(ui);
    });
    resp.clicked()
}

fn list(ui: &mut Ui, all: &[(String, usize)], search: &mut String, on: impl Fn(&str) -> bool, mut picked: impl FnMut(&str), name: impl Fn(&str) -> &str) {
    if all.len() > 10 {
        ui.add(egui::TextEdit::singleline(search).hint_text("Search").desired_width(200.0));
    } else {
        search.clear();
    }
    let find = search.to_lowercase();
    egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
        for (v, n) in all.iter().filter(|x| find.is_empty() || x.0.to_lowercase().contains(&find)) {
            let mut b = on(v);
            if ui.checkbox(&mut b, format!("{}  ({n})", name(v))).changed() {
                picked(v);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(program: &str, day: Option<i64>, hour: usize, bytes: u64) -> Rec {
        Rec { day, hour, bytes, kind: 0, format: "PNG".into(), program: program.into(), source: "Region".into(), host: String::new(), path: String::new(), copy: false }
    }

    #[test]
    fn filters_keep_what_they_say() {
        let mon = days(2026, 11, 23);
        let a = rec("firefox", Some(mon), 19, 100_000);
        let b = rec("claude", Some(mon + 1), 2, 3_000_000);
        let c = rec("firefox", None, 0, 10);
        let mut f = Filter::default();
        assert!(!f.any() && [&a, &b, &c].iter().all(|r| f.keeps(r)));
        f.pick(Pick::Program("firefox".into()));
        assert!(f.any() && f.keeps(&a) && !f.keeps(&b) && f.keeps(&c));
        f.pick(Pick::Program("claude".into()));
        assert!(f.keeps(&b), "two programs: either");
        f.pick(Pick::Days(mon, mon));
        assert!(f.keeps(&a) && !f.keeps(&b) && !f.keeps(&c), "both filters must hold");
        f.pick(Pick::Days(mon, mon));
        f.pick(Pick::Moment(0, 19));
        assert!(f.keeps(&a) && !f.keeps(&b));
        f.pick(Pick::Moment(0, 19));
        f.pick(Pick::Size(size_of(3_000_000)));
        assert!(!f.keeps(&a) && f.keeps(&b));
        assert_eq!(f.in_use().len(), 3);
        // Each button takes its filter away again.
        for (_, picks) in f.in_use() {
            for p in picks {
                f.pick(p);
            }
        }
        assert!(!f.any());
    }

    #[test]
    fn dates_are_clicked_either_way_round() {
        let mut f = Filter::default();
        f.click_day(20);
        assert_eq!(f.range, Some((20, 20)));
        f.click_day(10);
        assert_eq!(f.range, Some((10, 20)));
        f.click_day(15);
        assert_eq!(f.range, Some((15, 15)));
        assert_eq!(hours_text(0x3F | 1 << 23), "00:00\u{2013}06:00, 23:00\u{2013}24:00");
    }
}
