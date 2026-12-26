//! What the person is told of a fault: what failed, what to do, and its code.

use super::*;
use crate::faults::Fault;
use std::collections::VecDeque;

const SIZE: (f32, f32) = (460.0, 290.0);
/// The same fault again so soon after it was closed is only a line in the window.
const TOLD: Duration = Duration::from_secs(60);
/// A thread that a task started breaks off just before the task itself, which knows more.
const SAME_FAULT: Duration = Duration::from_secs(2);
/// So many wait at most. (The log has all of them.)
const MOST: usize = 5;
/// The longest reason that is shown.
const LONGEST: usize = 220;

pub(super) fn title() -> String {
    format!("{} error", crate::APP_NAME)
}

struct Shown {
    fault: Fault,
    times: usize,
    at: Instant,
}

/// The faults that the person hasn't seen yet, the one shown first.
#[derive(Default)]
pub(in crate::ui) struct Faults {
    waiting: VecDeque<Shown>,
    seen: Vec<(Code, Instant)>,
    /// The first of them is on the screen.
    open: bool,
    /// Its own window, when Sharecrab's isn't there.
    window: Option<AnyWindowHandle>,
    /// Whether the code was copied; none: not asked.
    copied: Option<bool>,
    /// Looking every few seconds if it can come up now.
    looking: bool,
}

impl Faults {
    /// Whether there's something new to show; else it was told a moment ago.
    fn add(&mut self, fault: Fault, now: Instant) -> bool {
        self.seen.retain(|(_, at)| now.duration_since(*at) < TOLD);
        let vague = |s: &Shown| s.fault.code == Code::Background && now.duration_since(s.at) < SAME_FAULT;
        if let Some(same) = self.waiting.iter_mut().find(|s| s.fault.code == fault.code) {
            (same.times, same.at, same.fault) = (same.times + 1, now, fault);
        } else if let Some((_, at)) = self.seen.iter_mut().find(|(code, _)| *code == fault.code) {
            // (For as long as it goes on.)
            *at = now;
            return false;
        } else if let Some(vague) = self.waiting.iter_mut().find(|s| vague(s)) {
            vague.fault = fault;
        } else if self.waiting.len() < MOST {
            self.waiting.push_back(Shown { fault, times: 1, at: now });
        }
        true
    }

    fn close(&mut self, now: Instant) {
        self.seen.extend(self.waiting.pop_front().map(|s| (s.fault.code, now)));
        (self.open, self.copied) = (!self.waiting.is_empty(), None);
    }

    fn remember(&self) {
        crate::rescue::unseen(self.waiting.iter().map(|s| s.fault.code).collect());
    }

    /// It's inside Sharecrab's window.
    pub(super) fn over_page(&self) -> bool {
        self.open && self.window.is_none()
    }
}

/// Why, and what to do. A reason that ends without a mark gets one.
fn says(fault: &Fault) -> String {
    let mut why: String = fault.why.trim().chars().take(LONGEST).collect();
    if why.len() < fault.why.trim().len() {
        why.push('\u{2026}');
    } else if !why.is_empty() && !why.ends_with(['.', '!', '?', '\u{2026}']) {
        why.push('.');
    }
    if let Some(first) = why.chars().next() {
        why.replace_range(..first.len_utf8(), &first.to_uppercase().to_string());
    }
    format!("{why} {}", fault.code.help()).trim_start().to_string()
}

struct FaultWindow {
    app: Entity<App>,
    /// So that Esc and Tab work at once.
    focus: gpui::FocusHandle,
    _seen: gpui::Subscription,
}

impl Render for FaultWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.app.update(cx, |app, cx| app.fault_body(cx));
        if body.is_none() {
            window.defer(cx, |window, _| window.remove_window());
        }
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let keys = sheet()
            .track_focus(&self.focus)
            .capture_key_down(|e, window, cx| {
                if walk(e, window, cx) {
                    cx.stop_propagation();
                }
            })
            .on_key_down(cx.listener(|w, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && !e.is_held {
                    w.app.update(cx, |app, cx| app.fault_seen(cx));
                }
            }));
        window::framed(&title(), crate::ui::titlebar::Bar::Other, keys.p(px(18.0)).children(body.map(|b| b.h_full().justify_between())), window)
    }
}

impl App {
    pub(in crate::ui) fn fault(&mut self, fault: Fault, cx: &mut Context<Self>) {
        self.after_fault(fault.code, cx);
        // On the way out nobody can read it: the next start says it.
        if self.quitting {
            return crate::rescue::keep(fault.code);
        }
        let line = format!("{} ({}).", fault.code.what(), fault.code.text());
        let shows = self.faults.add(fault, Instant::now());
        self.faults.remember();
        if shows {
            // (It would be in the picture. A line is said at once, as a sound can be missing.)
            if self.recording || crate::native::recording() {
                self.fail(line);
            }
            self.show_fault(cx);
        } else {
            self.fail(line);
        }
        cx.notify();
    }

    /// What waited for the task doesn't wait any more.
    fn after_fault(&mut self, code: Code, cx: &mut Context<Self>) {
        match code {
            Code::Import => self.import.iter_mut().for_each(|i| i.running = false),
            // (Its record stays: the next start goes on with it.)
            // "Choose the folder again": what is still in the old ones is asked about then.
            Code::MoveFiles => self.move_from.extend(self.moving.take().into_iter().flat_map(|m| m.from)),
            Code::Download | Code::Update => {
                self.update_checking = false;
                self.update_ended(cx);
            }
            _ => {}
        }
    }

    /// Bring it up. Never over a fullscreen game, a capture or a recording: it waits until that's gone.
    pub(in crate::ui) fn show_fault(&mut self, cx: &mut Context<Self>) {
        if self.faults.open || self.faults.waiting.is_empty() {
            return;
        }
        if self.shot.is_none() && (self.recording || crate::native::recording() || crate::native::busy() || crate::gamecap::fullscreen_foreground().is_some()) {
            if !std::mem::replace(&mut self.faults.looking, true) {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                    let _ = this.update(cx, |app, cx| {
                        app.faults.looking = false;
                        app.show_fault(cx);
                    });
                })
                .detach();
            }
            return;
        }
        self.faults.open = true;
        if self.shot.is_some() || visible(self.hwnd) && !window::minimised(self.hwnd) {
            self.bring_to_front(cx);
        } else {
            self.open_fault_window(cx);
        }
        cx.notify();
    }

    pub(super) fn fault_seen(&mut self, cx: &mut Context<Self>) {
        self.faults.close(Instant::now());
        self.faults.remember();
        cx.notify();
    }

    /// Sharecrab ends: what nobody has seen yet is said at the next start.
    pub(in crate::ui) fn leave_faults(&self) {
        self.faults.waiting.iter().skip(usize::from(self.faults.open)).for_each(|s| crate::rescue::keep(s.fault.code));
    }

    /// Sharecrab's window was closed: the fault in it was seen, and others come up in a window of their own.
    pub(in crate::ui) fn fault_left(&mut self, cx: &mut Context<Self>) {
        if self.faults.over_page() {
            self.fault_seen(cx);
            self.faults.open = false;
            self.show_fault(cx);
        }
    }

    /// Sharecrab's window comes up, over a fault in a window of its own: it's shown inside instead.
    pub(in crate::ui) fn fault_into_page(&mut self, cx: &mut Context<Self>) {
        if let Some(own) = self.faults.window.take() {
            cx.spawn(async move |_, cx| own.update(cx, |_, window, _| window.remove_window())).detach();
            cx.notify();
        }
    }

    pub(super) fn fault_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let body = self.fault_body(cx).filter(|_| self.faults.over_page())?;
        Some(over("fault", 440.0, |_, _| {}, body).into_any_element())
    }

    fn fault_body(&self, cx: &Context<Self>) -> Option<Div> {
        let shown = self.faults.waiting.front().filter(|_| self.faults.open)?;
        let code = shown.fault.code;
        let logs = !self.shared.settings().disable_logging;
        let copy = match self.faults.copied {
            None => "Copy the code",
            Some(true) => "Copied",
            Some(false) => "Couldn't copy",
        };
        let answer = App::with(cx, move |app, k: usize, _, cx| match k {
            0 => app.faults.copied = Some(tasks::copy_text(code.text())),
            1 if logs => tasks::open_path(&crate::applog::path()),
            _ => app.fault_seen(cx),
        });
        let mut more = Vec::new();
        if shown.times > 1 {
            more.push(format!("It happened {} times.", shown.times));
        }
        match self.faults.waiting.len() - 1 {
            0 => {}
            1 => more.push("One more error comes after this.".into()),
            n => more.push(format!("{n} more errors come after this.")),
        }
        let said = row()
            .justify_center()
            .mt(px(SPACE_M))
            .child(weak("Error code"))
            .child(div().px(px(SPACE_S)).py(px(SPACE_XS)).rounded(px(ROUND_SMALL)).bg(pal().field).child(strong(code.text()).text_size(px(16.0))));
        let buttons: &[(&'static str, bool)] = if logs { &[(copy, false), ("Open the log", false), ("OK", true)] } else { &[(copy, false), ("OK", true)] };
        let head = col().child(ask_head("\u{E7BA}", code.what(), says(&shown.fault))).child(said).children((!more.is_empty()).then(|| small(more.join(" ")).text_center().w_full().mt(px(SPACE_S))));
        Some(col().child(head).child(ask_buttons(buttons, answer)))
    }

    /// In a window of its own, when Sharecrab is in the tray.
    fn open_fault_window(&mut self, cx: &mut Context<Self>) {
        let app = cx.entity();
        // It couldn't be opened: the desktop says it, and the next fault tries again.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(20)).await;
            let _ = this.update(cx, |app, cx| {
                if app.faults.over_page() && !visible(app.hwnd) {
                    let code = app.faults.waiting.front().map(|s| s.fault.code);
                    app.fault_seen(cx);
                    app.faults.open = false;
                    code.into_iter().for_each(|code| crate::native::failure(&format!("{} ({}).", code.what(), code.text())));
                }
            });
        })
        .detach();
        cx.defer(move |cx| {
            own_window(cx, &title(), SIZE, None, Comes::InFront, move |window, cx| {
                let me = window.window_handle();
                app.update(cx, |app, _| app.faults.window = Some(me));
                let closing = app.clone();
                window::on_closing(window, cx, move |_, cx| {
                    closing.update(cx, |app, cx| app.fault_seen(cx));
                    // (The next one is shown in the same window.)
                    !closing.read(cx).faults.open
                });
                cx.new(|cx| {
                    cx.on_release(move |w: &mut FaultWindow, cx| {
                        w.app.update(cx, |app, cx| {
                            if app.faults.window == Some(me) {
                                app.faults.window = None;
                                // One that came while this window was going.
                                app.faults.open = false;
                                app.show_fault(cx);
                                cx.notify();
                            }
                        })
                    })
                    .detach();
                    FaultWindow { focus: cx.focus_handle(), _seen: cx.observe(&app, |_, _, cx| cx.notify()), app }
                })
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fault(code: Code) -> Fault {
        Fault { code, why: String::new() }
    }

    #[test]
    fn the_same_fault_many_times_is_one() {
        let (mut f, now) = (Faults::default(), Instant::now());
        for _ in 0..50 {
            assert!(f.add(fault(Code::Upload), now));
        }
        assert_eq!((f.waiting.len(), f.waiting[0].times), (1, 50));
        f.close(now);
        assert!(!f.open && !f.add(fault(Code::Upload), now + TOLD / 2), "it was told a moment ago");
        assert!(!f.add(fault(Code::Upload), now + TOLD), "it still goes on");
        assert!(f.waiting.is_empty() && f.add(fault(Code::Upload), now + TOLD * 2));
    }

    #[test]
    fn others_come_one_after_the_other() {
        let (mut f, now) = (Faults::default(), Instant::now());
        for code in Code::ALL {
            f.add(fault(code), now + SAME_FAULT);
        }
        assert_eq!(f.waiting.len(), MOST);
        let first = f.waiting[0].fault.code;
        f.close(now);
        assert!(f.open && f.waiting[0].fault.code != first);
    }

    #[test]
    fn a_task_says_more_than_its_threads() {
        let (mut f, now) = (Faults::default(), Instant::now());
        f.add(fault(Code::Background), now);
        f.add(fault(Code::Tool), now);
        assert_eq!((f.waiting.len(), f.waiting[0].fault.code), (1, Code::Tool));
        f.add(fault(Code::Background), now);
        f.add(fault(Code::Upload), now + SAME_FAULT);
        assert_eq!(f.waiting.len(), 3);
    }

    #[test]
    fn it_says_why_and_what_to_do() {
        let of = |why: &str| says(&Fault { code: Code::Upload, why: why.into() });
        assert_eq!(of(""), Code::Upload.help());
        assert_eq!(of("no answer"), format!("No answer. {}", Code::Upload.help()));
        assert!(of(&"\u{e9}".repeat(900)).chars().count() < LONGEST + 170);
    }
}
