//! The page that compares Sharecrab with ShareX.

use super::*;

/// Lines of cells, every other one marked; `wide` is each column's share of the width.
pub(super) fn table(wide: &[f32], rows: impl Iterator<Item = Vec<AnyElement>>) -> Div {
    div().flex().flex_col().children(rows.enumerate().map(|(i, cells)| {
        let cells = cells.into_iter().zip(wide).map(|(c, w)| div().w(gpui::relative(*w)).min_w_0().child(c));
        row().gap(px(14.0)).px(px(SPACE_XS)).py(px(3.0)).bg(if i % 2 == 1 { pal().tile } else { Color32::TRANSPARENT }).children(cells)
    }))
}

/// Pieces of one text, each with its colour and whether it's bold, going on over the lines.
pub(super) fn flowing(parts: &[(&str, Color32, bool)]) -> Div {
    let mut all = String::new();
    let mut looks = Vec::new();
    for (s, c, bold) in parts {
        let from = all.len();
        all.push_str(s);
        looks.push((from..all.len(), gpui::HighlightStyle { color: Some((*c).into()), font_weight: bold.then_some(gpui::FontWeight::BOLD), ..Default::default() }));
        all.push_str("  ");
    }
    div().min_w_0().child(gpui::StyledText::new(all).with_highlights(looks))
}

/// A title that shows or hides what's under it.
pub(super) fn fold(id: &'static str, title: String, open: bool, window: &mut Window, cx: &mut Cx, inside: impl FnOnce() -> Div) -> Div {
    let st = window.use_keyed_state(id, cx, |_, _| open);
    let open = *st.read(cx);
    let head = row().id(id).cursor_pointer().child(icon(if open { "\u{E70D}" } else { "\u{E76C}" }, 10.0, pal().weak)).child(text(title));
    let head = reach(head.relative()).on_click(move |_, _, cx| {
        st.update(cx, |s, cx| {
            *s = !*s;
            cx.notify();
        })
    });
    col().child(head).children(open.then(|| inside().pl(px(18.0))))
}

/// One chart: its title, then a bar for ShareX and one for Sharecrab, scaled to the larger.
pub(super) fn compare_chart(c: &crate::compare::Chart, green: Color32) -> Div {
    use crate::compare::Better;
    let (p, better) = (pal(), c.better());
    let hint = if c.lower_better { "smaller is better" } else { "bigger is better" };
    let max = c.sharex.max(c.sharecrab).max(1e-9);
    let bars = [("ShareX", c.sharex, Better::ShareX), ("Sharecrab", c.sharecrab, Better::Sharecrab)].map(|(name, v, side)| {
        let best = better == side;
        let bar = div().h_full().rounded(px(ROUND_BAR)).w(gpui::relative((v / max) as f32)).min_w(px(if v > 0.0 { 3.0 } else { 0.0 })).bg(if best { green } else { p.weak.gamma_multiply(0.7) });
        let value = if best { strong(c.value(v)).text_color(green) } else { text(c.value(v)) };
        row()
            .child(weak(name).flex_none().w(px(72.0)))
            .child(div().flex_1().min_w(px(40.0)).h(px(16.0)).rounded(px(ROUND_BAR)).bg(p.weak.gamma_multiply(0.12)).child(bar))
            .child(value.flex_none().w(px(90.0)).whitespace_nowrap())
    });
    col().max_w(px(720.0)).my(px(SPACE_XS)).child(wrap().child(strong(c.title.clone())).child(small(format!("{} · {hint}", c.area)))).children(bars)
}

impl App {
    /// Measure ShareX and Sharecrab side by side on this PC and show who does better where
    /// (the test build only).
    pub(in crate::ui) fn compare_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use crate::compare::{Better, Has, AREAS};
        let p = pal();
        let (running, progress, report) = self.compare.as_ref().and_then(|s| s.lock().ok().map(|s| (s.running, s.progress.clone(), s.report.clone()))).unwrap_or_default();
        let sharex_running = !crate::compare::sharex_running().is_empty();
        let option = |id: &'static str, ok: bool, on: bool, says: &'static str, at: fn(&mut App) -> &mut bool| {
            let c = check(id, on, says, App::with(cx, move |app, v, _, _| if ok { *at(app) = v }));
            if ok { c } else { c.opacity(0.4).cursor_default() }
        };
        let run = App::on(cx, move |app, _, _| {
            let st = Arc::new(crate::locks::Mutex::new(CompareRun { running: true, ..Default::default() }));
            app.compare = Some(st.clone());
            let start = app.compare_start_sharex && !sharex_running;
            let on_screen = app.compare_on_screen;
            let wake = app.shared.wake.clone();
            std::thread::spawn(move || {
                let say = |t: &str| {
                    if let Ok(mut s) = st.lock() {
                        s.progress = t.to_string();
                    }
                    wake.wake();
                };
                let report = crate::compare::run(start, on_screen, &say);
                if let Ok(mut s) = st.lock() {
                    s.report = Some(report);
                    s.running = false;
                }
                wake.wake();
            });
        });
        let show = report.clone().map(|r| {
            btn("Show the report…").large().tip("The report sits in one folder with the chart picture, screenshot, recordings and GIFs").click(App::on(cx, move |app, _, _| {
                // Kept with the pictures and videos it shows (they're replaced by the next run).
                let dir = r.folder.clone().unwrap_or_else(|| settings::data_dir().join("ShareX comparison"));
                let _ = std::fs::create_dir_all(&dir);
                let p = dir.join("report.md");
                match std::fs::write(&p, r.markdown()) {
                    Ok(()) => tasks::show_in_folder(&p),
                    Err(e) => app.toast(format!("Couldn't save the report: {e}"), true),
                }
            }))
        });
        let options = col()
            .child(
                option("start-sharex", !sharex_running && !running, self.compare_start_sharex, "Also start ShareX once to time its start (it's closed again afterwards)", |app| &mut app.compare_start_sharex)
                    .tip(if sharex_running || running { "ShareX is running already: its memory and processor use are read from it as it is." } else { "" }),
            )
            .child(option("on-screen", !running, self.compare_on_screen, "Also screenshot the test picture on screen with both programs (fills the screen for a few seconds; any key or click stops it)", |app| {
                &mut app.compare_on_screen
            }));
        let intro = panel(
            "\u{E9D9}",
            "Measure both on this PC",
            "Storage, speed, memory and processor use, picture quality and features. About half a minute, in the background; a few seconds of \
             your screen are recorded quietly. Everything it makes is kept in one folder and replaced by the next run.",
            options,
        );
        let go = wrap()
            .mb(px(CARD_ROUND))
            .child(btn("Run the comparison").main().large().enabled(!running).click(run))
            .children(show)
            // No spinner: its animation would count as Sharecrab's processor use.
            .children(running.then(|| weak(progress)));
        let page = col().gap(px(0.0)).child(intro);
        let Some(report) = report else { return page.child(go).into_any_element() };
        let (c, x, e, u) = report.tally();
        let copied = report.clone();
        let copy = App::on(cx, move |app, _, _| {
            let mut files: Vec<PathBuf> = copied.folder.iter().map(|d| d.join("report.md")).collect();
            files.extend(copied.media.iter().map(|(_, p)| p.clone()));
            match tasks::copy_text_and_files(&copied.markdown(), &files) {
                Ok(()) => app.toast("Comparison copied, pictures and videos included.", false),
                Err(e) => app.toast(format!("Couldn't copy: {e}"), true),
            }
        });
        let green = pal().green;
        // Everything (tables, charts as text bars, what isn't verified) as text to paste anywhere.
        let go = go
            .child(small(format!("Measured {}", report.when)))
            .child(btn("📋 Copy all").large().tip("Copies the whole comparison: as text where you paste text, and with the chart picture, screenshot, recordings and GIFs where you paste files (a folder, a chat, an e-mail)").click(copy));
        let tally = format!("Sharecrab better: {c}   ·   ShareX better: {x}   ·   even: {e}   ·   one side only: {u}");
        let charts = col().children(report.charts.iter().map(|c| compare_chart(c, green)));
        let sub = if report.charts.is_empty() { "" } else { "Each pair measured on this PC. The better bar is green." };
        let mut page = page.child(go).child(panel("\u{E9D2}", &tally, sub, charts));
        if !report.formats.is_empty() {
            let titles = ["Format", "File", "Compression", "Save time", "Exact pixels", "Closeness", "Colour error (ΔE)"];
            let rows = report.formats.iter().map(|f| {
                vec![
                    text(f.name.clone()).into_any_element(),
                    text(human_size(f.bytes)).into_any_element(),
                    text(format!("{:.1} : 1", f.ratio)).into_any_element(),
                    text(format!("{:.0} ms", f.ms)).into_any_element(),
                    text(format!("{:.2} %", f.exact * 100.0)).text_color(if f.exact >= 1.0 { green } else { pal().red }).into_any_element(),
                    text(crate::compare::psnr_text(f.psnr)).into_any_element(),
                    text(format!("{:.2}", f.de)).into_any_element(),
                ]
            });
            page = page.child(panel(
                "\u{E91B}",
                "The test picture in each format",
                "Saved by Sharecrab's own code; JPEG 90 is what ShareX switches to for big screenshots. Compression: how many times smaller than the raw picture.",
                table(&[0.16, 0.12, 0.14, 0.12, 0.14, 0.13, 0.19], std::iter::once(titles.map(|t| strong(t).into_any_element()).into()).chain(rows)),
            ));
        }
        if !report.media.is_empty() {
            let mut media = col();
            for (i, (what, path)) in report.media.iter().enumerate() {
                let size = std::fs::metadata(path).map(|m| human_size(m.len())).unwrap_or_else(|_| "gone".into());
                let path = path.clone();
                media = media.child(wrap().child(text(what.clone())).child(weak(size)).child(btn("Open").id(("media", i)).small().click(move |_, _| tasks::open_path(&path))));
            }
            if let Some(d) = report.folder.clone() {
                media = media.child(row().child(btn("Open the folder").small().click(move |_, _| tasks::open_path(&d))));
            }
            page = page.child(panel("\u{E714}", "Pictures and videos from the test", "", media));
        }
        for area in AREAS {
            let rows: Vec<_> = report.rows.iter().filter(|r| r.area == area).collect();
            if rows.is_empty() {
                continue;
            }
            let rows = rows.into_iter().enumerate().map(|(i, r)| {
                let col = match r.better {
                    Better::Sharecrab => green,
                    Better::ShareX => pal().red,
                    _ => p.weak,
                };
                vec![
                    text(r.aspect.clone()).id(SharedString::from(format!("{area}-{i}"))).tip(r.how.clone()).into_any_element(),
                    text(r.sharex.clone()).into_any_element(),
                    text(r.sharecrab.clone()).into_any_element(),
                    strong(r.better.label()).whitespace_nowrap().text_color(col).into_any_element(),
                ]
            });
            let titles = ["What", "ShareX", "Sharecrab", "Better"].map(|t| strong(t).into_any_element()).into();
            page = page.child(panel("\u{E8FD}", area, "", table(&[0.3, 0.26, 0.26, 0.18], std::iter::once(titles).chain(rows))));
        }
        let n = |h: Has| report.features.iter().filter(|f| f.1 == h).count();
        let title = format!("All {} ShareX actions: {} in Sharecrab, {} partly, {} missing", report.features.len(), n(Has::Hotkey) + n(Has::InApp), n(Has::Partly), n(Has::Missing));
        let features = fold("cmp-features", title, false, window, cx, || {
            let rows = report.features.iter().map(|(name, has, note)| {
                let col = match has {
                    Has::Hotkey | Has::InApp => green,
                    Has::Partly => p.weak,
                    Has::Missing => pal().red,
                };
                vec![text(*name).into_any_element(), text(has.label()).text_color(col).into_any_element(), weak(*note).into_any_element()]
            });
            table(&[0.36, 0.2, 0.44], rows)
        });
        let unverified = fold("cmp-unverified", format!("Not verified yet ({})", crate::compare::UNVERIFIED.len()), true, window, cx, || {
            col().children(crate::compare::UNVERIFIED.iter().map(|(what, why)| flowing(&[(what, p.text, true), (why, p.weak, false)])))
        });
        let all = col().child(features).child(unverified.mt(px(SPACE_S))).children(report.notes.iter().map(|n| small(n.clone())));
        let standing = col().children(crate::compare::STANDING.iter().map(|(what, v, why)| {
            let col = match *v {
                "better" => green,
                "worse" => pal().red,
                _ => p.weak,
            };
            flowing(&[(v, col, true), (what, p.text, true), (why, p.weak, false)])
        }));
        page.child(panel("\u{E73E}", "Features", "", all))
            .child(panel(
                "\u{E946}",
                "Where Sharecrab stands on everything else",
                "Points the tables above can't settle by measuring both programs: better, on par, worse, or honestly unknown.",
                standing,
            ))
            .into_any_element()
    }
}
