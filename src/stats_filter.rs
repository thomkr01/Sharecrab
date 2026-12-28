//! Filters of the Stats page: which captures the diagrams look at. Each is set from its own menu,
//! or by clicking a part of a diagram; every one in use shows as a small button that removes it.

use crate::dates::{date, day_text, days, weekday, MONTHS, WEEKDAYS};
use crate::style::*;
use crate::icons::{btn, check, col, field, pal, popup, row, rule, scroll, small, strong, Tipped};
use gpui::{div, prelude::*, px, AnyElement, App, Div, ElementId, SharedString, Stateful, Window};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

/// What the page needs of one history item.
#[derive(Clone)]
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
    /// The number of its capture: files with one name, time and size in several folders have the same.
    pub capture: usize,
    /// Its capture is counted already, in another folder: its file takes space too, but it's one capture.
    pub copy: bool,
    /// The number of its file: entries of the same one have the same.
    pub file: usize,
    /// A later entry of a file that is counted already: it takes no space of its own.
    pub again: bool,
}

impl Rec {
    /// The space it takes.
    pub fn space(&self) -> u64 {
        if self.again { 0 } else { self.bytes }
    }

    /// Its place in `SIZES`. None: its size isn't known.
    pub fn size(&self) -> Option<usize> {
        (self.bytes > 0).then(|| size_of(self.bytes))
    }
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

/// Changes the filter (through `App::refilter`).
pub type Change = Rc<dyn Fn(Box<dyn FnOnce(&mut Filter)>, &mut Window, &mut App)>;

/// What a click does to the filter.
pub fn does(set: &Change, f: impl Fn(&mut Filter) + Clone + 'static) -> impl Fn(&mut Window, &mut App) + 'static {
    let set = set.clone();
    move |w, cx| {
        let f = f.clone();
        set(Box::new(move |x| f(x)), w, cx)
    }
}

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

/// A button of a row of choices, without what it does.
fn face(id: impl Into<ElementId>, on: bool, text: impl Into<SharedString>) -> Stateful<Div> {
    let p = pal();
    let d = div().id(id).flex().flex_none().items_center().h(px(CHOICE_H)).px(px(12.0)).rounded(px(ROUND)).text_size(px(13.0)).whitespace_nowrap().cursor_pointer().child(text.into());
    if on { d.bg(p.select) } else { d.bg(p.tile).hover(move |s| s.bg(p.tile_hover)) }
}

/// A button of a row of choices.
pub fn pick(id: impl Into<ElementId>, on: bool, text: impl Into<SharedString>, act: impl Fn(&mut Window, &mut App) + 'static) -> Stateful<Div> {
    crate::icons::reach(face(id, on, text).relative()).on_click(move |_, w, cx| act(w, cx))
}

/// Which of the sizes in `SIZES` a file belongs to.
fn size_of(bytes: u64) -> usize {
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
            && (self.sizes == 0 || r.size().is_some_and(|size| has(self.sizes, size)))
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

    /// The filter menus.
    pub fn bar(&self, set: &Change, all: &Rc<Vec<Rec>>, today: i64) -> Vec<AnyElement> {
        // What each menu needs when it's open.
        let mine = || (self.clone(), set.clone(), all.clone());
        // What was searched for goes when a menu closes.
        let forget = || does(set, |f| f.search.clear());
        let texts = |name: &'static str, on: usize, of: fn(&Rec) -> &str, has: fn(&Filter) -> &BTreeSet<String>, pick: fn(String) -> Pick| {
            let (f, set, all) = mine();
            menu(name, on, move |_, _| list(&f, &set, count(&all, of), has, pick).into_any_element()).closed(forget()).into_any_element()
        };
        vec![
            {
                let (f, set, _) = mine();
                let done = does(&set, |f| f.ending = false);
                menu("Dates", self.range.is_some() as usize, move |_, _| f.dates(&set, today).into_any_element()).closed(done).into_any_element()
            },
            {
                let (f, set, _) = mine();
                menu("Times", (self.hours != 0) as usize + (self.weekdays != 0) as usize, move |_, _| f.times(&set).into_any_element()).into_any_element()
            },
            texts("Programs", self.programs.len(), |r| &r.program, |f| &f.programs, Pick::Program),
            {
                let (f, set, all) = mine();
                menu("Types", self.kinds.count_ones() as usize + self.formats.len(), move |_, _| {
                    let kinds = KINDS.iter().enumerate().filter_map(|(i, name)| {
                        let n = captures(&all, |r| r.kind == i);
                        let on = f.kinds & (1 << i) != 0;
                        (n > 0 || on).then(|| line(&set, on, format!("{name}  ({n})"), Pick::Kind(i)))
                    });
                    let formats = list(&f, &set, count(&all, |r| &r.format), |f| &f.formats, Pick::Format);
                    col().gap(px(3.0)).child(strong("Kinds").whitespace_nowrap()).children(kinds).child(rule().my(px(3.0))).child(strong("File formats").whitespace_nowrap()).child(formats).into_any_element()
                })
                .closed(forget())
                .into_any_element()
            },
            texts("How captured", self.sources.len(), |r| &r.source, |f| &f.sources, Pick::Source),
            texts("Online or here", self.hosts.len(), |r| &r.host, |f| &f.hosts, Pick::Host),
            {
                let (f, set, all) = mine();
                menu("Size", self.sizes.count_ones() as usize, move |_, _| {
                    let sizes = SIZES.iter().enumerate().map(|(i, s)| {
                        let n = captures(&all, |r| r.size() == Some(i));
                        line(&set, f.sizes & (1 << i) != 0, format!("{}  ({n})", s.2), Pick::Size(i))
                    });
                    col().gap(px(3.0)).children(sizes).into_any_element()
                })
                .into_any_element()
            },
        ]
    }

    /// The bigger menus drawn in place.
    pub fn preview(&mut self, set: &Change, today: i64) -> [Div; 2] {
        self.range = Some((today - 12, today - 6));
        self.weekdays = 0x60;
        self.hours = 0xFC_0000;
        [self.dates(set, today), self.times(set)]
    }

    /// The filters in use; clicking one takes it away.
    pub fn chips(&self, set: &Change) -> Vec<AnyElement> {
        let mut v: Vec<AnyElement> = self
            .in_use()
            .into_iter()
            .enumerate()
            .map(|(i, (text, picks))| {
                let away = does(set, move |f| picks.iter().for_each(|p| f.pick(p.clone())));
                pick(("chip", i), true, format!("{text}   \u{00D7}"), away).tip("Take this filter away").into_any_element()
            })
            .collect();
        v.push(pick("clear-filters", false, "Clear all filters", does(set, Filter::clear)).into_any_element());
        v
    }

    fn dates(&self, set: &Change, today: i64) -> Div {
        let p = pal();
        let (y, m, _) = date(today);
        let first = days(y, m, 1);
        let before = date(first - 1);
        let quick = [
            ("Today", Some((today, today))),
            ("Yesterday", Some((today - 1, today - 1))),
            ("Last 7 days", Some((today - 6, today))),
            ("Last 30 days", Some((today - 29, today))),
            ("This month", Some((first, today))),
            ("Last month", Some((days(before.0, before.1, 1), first - 1))),
            ("This year", Some((days(y, 1, 1), today))),
            ("Last year", Some((days(y - 1, 1, 1), days(y, 1, 1) - 1))),
            ("All time", None),
        ];
        let quick = quick.map(|(t, r)| {
            let act = does(set, move |f| {
                f.range = r;
                f.ending = false;
                if let Some((_, b)) = r {
                    let (y, m, _) = date(b);
                    f.month = Some(y * 12 + m - 1);
                }
            });
            let d = div().id(t).px(px(4.0)).py(px(1.0)).rounded(px(ROUND_SMALL)).cursor_pointer().child(t);
            let d = if self.range == r { d.bg(p.select) } else { d.hover(move |s| s.bg(p.button)) };
            d.on_click(move |_, w, cx| act(w, cx))
        });
        let now = y * 12 + m - 1;
        let month = self.month.unwrap_or(now);
        let turn = |by: i64| does(set, move |f| f.month = Some(month + by));
        div()
            .flex()
            .gap(px(8.0))
            .child(col().flex_none().w(px(96.0)).gap(px(2.0)).children(quick))
            .child(div().flex_none().w(px(1.0)).bg(p.sep))
            .child(
                col()
                    .flex_none()
                    .child(
                        row()
                            .child(btn("\u{2039}").click(turn(-1)))
                            .child(strong(format!("{} {}", MONTHS[month.rem_euclid(12) as usize], month.div_euclid(12))).w(px(130.0)).text_center())
                            .child(btn("\u{203A}").enabled(month < now).click(turn(1))),
                    )
                    .child(self.calendar(set, month, today))
                    .child(small(if self.ending { "Now click the last day." } else { "Click the first day, then the last." })),
            )
    }

    /// A month to click days in.
    fn calendar(&self, set: &Change, month: i64, today: i64) -> Div {
        let p = pal();
        let cell = || div().flex().flex_none().size(px(26.0)).items_center().justify_center();
        let first = days(month.div_euclid(12), month.rem_euclid(12) + 1, 1);
        let start = first - weekday(first) as i64;
        let day = |d: i64| {
            let (_, m, n) = date(d);
            let inside = self.range.is_some_and(|(a, b)| d >= a && d <= b);
            let this = m == month.rem_euclid(12) + 1;
            let mut square = div().id(d as usize).flex().size(px(24.0)).items_center().justify_center().rounded(px(ROUND_SMALL)).text_color(if d > today || !this { p.weak.gamma_multiply(0.6) } else { p.text }).child(n.to_string());
            if inside {
                square = square.bg(p.select);
            } else if d <= today {
                square = square.hover(move |s| s.bg(p.hover));
            }
            if d == today {
                square = square.border_1().border_color(p.accent);
            }
            if d <= today {
                let act = does(set, move |f| f.click_day(d));
                square = square.on_click(move |_, w, cx| act(w, cx));
            }
            cell().child(square)
        };
        div()
            .text_size(px(12.0))
            .child(div().flex().text_size(px(11.0)).text_color(p.weak).children(WEEKDAYS.map(|d| cell().child(&d[..2]))))
            .children((0..6).map(|w| div().flex().children((0..7).map(|i| day(start + w * 7 + i)))))
    }

    fn times(&self, set: &Change) -> Div {
        let line = || row().gap(px(3.0));
        let day = |(i, d): (usize, &'static str)| pick(("day", i), self.weekdays & (1 << i) != 0, d, does(set, move |f| f.weekdays ^= 1 << i));
        let some_days = |(t, b): (&'static str, u32)| pick(t, self.weekdays == b, t, does(set, move |f| f.weekdays = b));
        let part = |(t, b): (&'static str, u32)| pick(t, self.hours == b, t, does(set, move |f| f.hours = b));
        let hour = |h: usize| pick(("hour", h), self.hours & (1 << h) != 0, format!("{h:02}"), does(set, move |f| f.hours ^= 1 << h));
        col()
            .child(strong("Days of the week").whitespace_nowrap())
            .child(line().children(WEEKDAYS.into_iter().enumerate().map(day)))
            .child(line().children([("Weekdays", 0x1F), ("Weekend", 0x60), ("All days", 0)].map(some_days)))
            .child(strong("Hours").whitespace_nowrap().mt(px(6.0)))
            .child(line().children([("Night 0\u{2013}6", 0x3F), ("Morning 6\u{2013}12", 0xFC0), ("Afternoon 12\u{2013}18", 0x3_F000), ("Evening 18\u{2013}24", 0xFC_0000), ("All", 0)].map(part)))
            .children((0..2).map(|r| line().children((r * 12..r * 12 + 12).map(hour))))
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
}

pub fn host_name(h: &str) -> &str {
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

/// A button that opens a menu which stays open while things are picked.
pub fn menu(name: &'static str, on: usize, inside: impl FnOnce(&mut Window, &mut App) -> AnyElement + 'static) -> crate::icons::Popup {
    let text = if on > 0 { format!("{name} ({on})  \u{2304}") } else { format!("{name}  \u{2304}") };
    popup(name, face("face", on > 0, text), move |w, cx| div().min_w(px(180.0)).child(inside(w, cx)).into_any_element())
}

/// How many captures these are.
fn captures(all: &[Rec], these: impl Fn(&Rec) -> bool) -> usize {
    all.iter().filter(|r| these(r)).map(|r| r.capture).collect::<HashSet<_>>().len()
}

/// How often each name is there, most first.
fn count(all: &[Rec], of: fn(&Rec) -> &str) -> Vec<(String, usize)> {
    let mut m: HashMap<&str, HashSet<usize>> = HashMap::new();
    for r in all {
        m.entry(of(r)).or_default().insert(r.capture);
    }
    let mut v: Vec<_> = m.into_iter().map(|(k, all)| (k.to_string(), all.len())).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

/// A thing to tick in a menu.
fn line(set: &Change, on: bool, text: String, p: Pick) -> AnyElement {
    let act = does(set, move |f| f.pick(p.clone()));
    check(SharedString::from(text.clone()), on, text, move |_, w, cx| act(w, cx)).into_any_element()
}

/// Names to tick; many of them can be searched.
fn list(f: &Filter, set: &Change, all: Vec<(String, usize)>, has: fn(&Filter) -> &BTreeSet<String>, pick: fn(String) -> Pick) -> Div {
    let many = all.len() > 10;
    let find = if many { f.search.to_lowercase() } else { String::new() };
    let lines: Vec<AnyElement> = all
        .into_iter()
        .filter(|x| find.is_empty() || x.0.to_lowercase().contains(&find))
        .map(|(v, n)| line(set, has(f).contains(&v), format!("{}  ({n})", host_name(&v)), pick(v)))
        .collect();
    let search = many.then(|| {
        let set = set.clone();
        field("stats-search", f.search.clone(), move |t, w, cx| set(Box::new(move |f| f.search = t), w, cx)).hint("Search").width(200.0)
    });
    col().children(search).child(scroll("stats-names", col().gap(px(3.0)).children(lines)).most(300.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(program: &str, day: Option<i64>, hour: usize, bytes: u64) -> Rec {
        Rec { day, hour, bytes, kind: 0, format: "PNG".into(), program: program.into(), source: "Region".into(), host: String::new(), path: String::new(), capture: 0, copy: false, file: 0, again: false }
    }

    #[test]
    fn filters_keep_what_they_say() {
        let mon = days(2026, 11, 23);
        let a = rec("firefox", Some(mon), 19, 100_000);
        let b = rec("paint", Some(mon + 1), 2, 3_000_000);
        let c = rec("firefox", None, 0, 10);
        let mut f = Filter::default();
        assert!(!f.any() && [&a, &b, &c].iter().all(|r| f.keeps(r)));
        f.pick(Pick::Program("firefox".into()));
        assert!(f.any() && f.keeps(&a) && !f.keeps(&b) && f.keeps(&c));
        f.pick(Pick::Program("paint".into()));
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

    #[test]
    fn no_size_is_not_a_small_one() {
        let mut f = Filter::default();
        f.pick(Pick::Size(0));
        assert!(f.keeps(&rec("paint", None, 0, 10)) && !f.keeps(&rec("paint", None, 0, 0)));
    }
}
