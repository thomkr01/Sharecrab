//! The tools that work on the page itself, each in a card of its own.

use super::picker::picker;
use super::{act, mono, put, Outcome, ToolPage};
use crate::colorpick::to_hsva;
use crate::faults::{self, Code};
use crate::icons::{geo::*, *};
use crate::style::*;
use crate::ui::App;
use gpui::{canvas, div, prelude::*, px, Context, Div};

/// What these tools keep while the page is there.
pub(super) struct Kept {
    /// Network monitor: the places, one per line, and the running monitor.
    hosts: String,
    net: crate::netmon::Monitor,
    /// Colour picker and link shortener.
    colour: Color32,
    link: String,
    /// Borderless windows: the windows (handle, title, program), when listed, and a problem.
    wins: Vec<(isize, String, String)>,
    wins_at: Option<std::time::Instant>,
    wins_note: Option<String>,
}

impl Default for Kept {
    fn default() -> Self {
        Kept { hosts: String::new(), net: Default::default(), colour: pal().accent, link: String::new(), wins: Vec::new(), wins_at: None, wins_note: None }
    }
}

fn card() -> Div {
    col().w_full().items_start()
}

/// How the places answer that are to be watched.
pub(super) fn network(page: &mut ToolPage, wake: &Wake, cx: &mut Context<App>) -> Div {
    if page.here.hosts.is_empty() {
        let router = crate::ping::router().map(|r| format!("Your router = {r}\n")).unwrap_or_default();
        page.here.hosts = format!("{router}Cloudflare = 1.1.1.1\nGoogle = 8.8.8.8");
    }
    let w = wake.clone();
    let button = if page.here.net.running() { btn("Stop").click(act(cx, |t| t.here.net.stop())) } else { btn("Start").click(act(cx, move |t| t.here.net.start(&t.here.hosts, w.clone()))) };
    let list = page.here.net.watches.lock().map(|w| w.clone()).unwrap_or_default();
    card().child(text("Places to watch, one per line (name = address):"))
        .child(field("hosts", page.here.hosts.clone(), put(cx, |t, v| t.here.hosts = v)).rows(3, usize::MAX).width(380.0))
        .child(button)
        .children(list.into_iter().map(watched))
}

/// A colour, and the ways to write it.
pub(super) fn colour(page: &mut ToolPage, _: &Wake, cx: &mut Context<App>) -> Div {
    let [r, g, b, _] = page.here.colour.to_srgba_unmultiplied();
    let [h, sat, v, _] = to_hsva(page.here.colour);
    let hex = format!("#{r:02X}{g:02X}{b:02X}");
    let ways = [hex.clone(), format!("rgb({r}, {g}, {b})"), format!("hsv({:.0}, {:.0}%, {:.0}%)", h * 360.0, sat * 100.0, v * 100.0)];
    let typed = put(cx, |t, hex: String| {
        let hex = hex.trim().trim_start_matches('#');
        if let Some(v) = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6) {
            t.here.colour = Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        }
    });
    let ways = ways.into_iter().enumerate().map(|(i, way)| row().child(mono().child(way.clone())).child(btn("Copy").id(("copy", i)).small().click(move |_, _| { crate::tasks::copy_text(&way); })));
    let pick = crate::sys::offers(crate::settings::Action::ColorPicker).then(|| btn("Pick a colour from the screen").click(|_, _| {
        crate::native::run(crate::settings::Action::ColorPicker, true);
    }));
    let beside = col().items_start().children(ways).child(row().child(text("Type a colour")).child(field("hex", hex, typed).width(90.0))).children(pick);
    card().child(wrap().items_start().child(picker("colour", page.here.colour, put(cx, |t, c| t.here.colour = c))).child(beside))
}

/// The windows, each with its border and its place above the others.
pub(super) fn borderless(page: &mut ToolPage, _: &Wake, cx: &mut Context<App>) -> Div {
    // The list follows the windows that open and close.
    if page.here.wins_at.is_none_or(|t| t.elapsed().as_secs_f32() > 2.0) {
        page.here.wins = crate::native::other_windows();
        page.here.wins_at = Some(std::time::Instant::now());
        cx.spawn(async move |app, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(2100)).await;
            let _ = app.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }
    let rows: Vec<_> = page
        .here
        .wins
        .iter()
        .enumerate()
        .map(|(i, (hw, title, process))| {
            let (hw, id) = (*hw, *hw as usize);
            let shown: String = if title.chars().count() > 60 { title.chars().take(58).collect::<String>() + "\u{2026}" } else { title.clone() };
            let on = crate::native::is_borderless(hw);
            let border = act(cx, move |t| {
                if let Err(e) = crate::native::set_borderless(hw, !on) {
                    t.here.wins_note = Some(e);
                }
            });
            let top = put(cx, move |t, top| {
                if let Err(e) = crate::native::set_on_top(hw, top) {
                    t.here.wins_note = Some(e);
                }
            });
            row()
                .gap(px(SPACE_XL))
                .px(px(SPACE_XS))
                .py(px(3.0))
                .bg(if i % 2 == 1 { pal().tile } else { Color32::TRANSPARENT })
                .child(row().id(("window", id)).flex_1().min_w_0().child(div().min_w_0().truncate().child(shown)).children((!process.is_empty()).then(|| small(process.clone()).flex_none())).tip(title.clone()))
                .child(row().flex_none().w(px(150.0)).child(btn(if on { "Put the border back" } else { "Make borderless" }).id(("border", id)).click(border)))
                .children(crate::sys::offers(crate::settings::Action::TopMost).then(|| check(("top", id), crate::native::is_on_top(hw), "Keep on top", top)))
        })
        .collect();
    card().child(text("Borderless fills the window's monitor without its title bar and edges (good for games and videos in a window); Put the border back returns it exactly as it was."))
        .child(scroll("borderless-list", div().flex().flex_col().children(rows)).most(420.0))
        .children(page.here.wins_note.clone().map(|e| text(e).text_color(pal().red)))
        .child(small("The hotkey \"Make the active window borderless\" does the same for the window in front."))
}

/// A link, and the button that makes it short.
pub(super) fn shorten(page: &mut ToolPage, wake: &Wake, cx: &mut Context<App>) -> Div {
    let w = wake.clone();
    let shorten = act(cx, move |t| {
        let link = t.here.link.trim().to_string();
        // (Another tool's work would lose its progress and its Cancel button.)
        let Some(done) = t.busy(&w) else { return };
        faults::spawn(Code::Shorten, move || {
            let mut out = Outcome::default();
            match crate::extras::shorten(&link) {
                Ok(s) => {
                    let copied = crate::tasks::copy_text(&s);
                    out.text = if copied { format!("{s}\n(copied)") } else { s };
                }
                Err(e) => {
                    faults::report(Code::Shorten, &e);
                    out.error = Some(e);
                }
            }
            done.with(out);
        });
    });
    let link = field("link", page.here.link.clone(), put(cx, |t, v| t.here.link = v)).hint("https://\u{2026}").width(380.0);
    card().child(wrap().child(link).child(btn("Shorten").enabled(page.here.link.trim().starts_with("http") && !page.works()).click(shorten)))
}

/// One place of the network monitor: how it answers, and the last two minutes.
fn watched(w: crate::netmon::Watch) -> Div {
    let (avg, lost) = w.summary();
    let now = match w.last() {
        Some(Some(ms)) => format!("{ms:.0} ms"),
        Some(None) => "no answer".into(),
        None => "\u{2026}".into(),
    };
    let says = format!("{}  ({})   now {now} \u{00B7} average {} \u{00B7} lost {:.0} %", w.name, w.host, avg.map(|a| format!("{a:.0} ms")).unwrap_or("\u{2014}".into()), lost * 100.0);
    let chart = canvas(
        |_, _, _| {},
        move |r, _, window, cx| {
            let (mut b, r) = (Brush { window, cx }, Rect::from(r));
            b.fill(r, ROUND_SMALL, pal().field);
            // A bar a second, red where nothing came back.
            let shown = &w.answers[w.answers.len().saturating_sub(120)..];
            let top = shown.iter().flatten().fold(20.0f32, |a, b| a.max(*b)) * 1.1;
            let bw = r.width() / 120.0;
            for (i, a) in shown.iter().enumerate() {
                let x = r.left() + i as f32 * bw;
                let (hgt, c) = match a {
                    Some(ms) => (r.height() * (ms / top).clamp(0.04, 1.0), pal().accent),
                    None => (r.height(), NO_ANSWER),
                };
                b.fill(Rect::from_min_max(pos2(x, r.bottom() - hgt), pos2(x + bw - 1.0, r.bottom())), 0.0, c);
            }
        },
    );
    col().w_full().mt(px(SPACE_S)).child(strong(says)).child(chart.w_full().max_w(px(600.0)).h(px(46.0)))
}
