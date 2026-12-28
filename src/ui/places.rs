//! The pages of the main window and the way between them.

use super::*;

/// Where to go once the editor's unsaved edits are answered for.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Leave {
    Close,
    /// The first of `next_editors`.
    Next,
    /// Out of Sharecrab.
    Quit,
    /// To the new version.
    Install,
}

/// Which place the main area shows. Home is the picture grid; every menu item with its own
/// page replaces it (the menu's first row leads back home), instead of opening a window on top.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Page {
    #[default]
    Home,
    AppSettings,
    TaskSettings,
    Hotkeys,
    Destinations,
    CustomUploader,
    History,
    Stats,
    About,
    Editor,
    #[cfg(windows)]
    Compare,
    Tools,
}

impl Page {
    /// The pages that need nothing else open. (Not the editor's: it needs its picture.)
    const KEPT: [Page; 9] = [Page::AppSettings, Page::TaskSettings, Page::Hotkeys, Page::Destinations, Page::CustomUploader, Page::History, Page::Stats, Page::About, Page::Tools];

    pub(super) fn title(self) -> &'static str {
        match self {
            Page::Home => "Gallery",
            Page::AppSettings => "Settings",
            Page::TaskSettings => "Task settings",
            Page::Hotkeys => "Hotkey settings",
            Page::Destinations => "Destination settings",
            Page::CustomUploader => "Custom uploader settings",
            Page::History => "History",
            Page::Stats => "Stats",
            Page::About => "About",
            Page::Editor => "Image editor",
            #[cfg(windows)]
            Page::Compare => "Compare with ShareX",
            Page::Tools => "Image and file tools",
        }
    }

    pub(super) fn icon(self) -> &'static str {
        match self {
            Page::Home => "\u{EB9F}",
            Page::AppSettings => "\u{E713}",
            Page::TaskSettings => "\u{E8FD}",
            Page::Hotkeys => "\u{E765}",
            Page::Destinations => "\u{E909}",
            Page::CustomUploader => "\u{E753}",
            Page::History => "\u{E81C}",
            Page::Stats => "\u{E9D2}",
            Page::About => "\u{E946}",
            Page::Editor => "\u{E70F}",
            #[cfg(windows)]
            Page::Compare => "\u{E9D9}",
            Page::Tools => "\u{EC7A}",
        }
    }
}

/// What Back and Forward return to.
#[derive(Clone)]
pub(super) struct Place {
    page: Page,
    /// Which part of Settings is shown.
    part: usize,
    pub(super) filter: crate::stats_filter::Filter,
}

impl Place {
    fn title(&self) -> &'static str {
        match SETTINGS.get(self.part) {
            Some(part) if self.page == Page::AppSettings => part.name,
            _ => self.page.title(),
        }
    }
}

impl App {
    pub(super) fn go(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        self.go_now(page);
    }

    /// The page with this name (its `Debug` name, kept over an update).
    pub(super) fn open_named(&mut self, name: &str) {
        if let Some(page) = Page::KEPT.into_iter().find(|p| format!("{p:?}") == name) {
            self.page = page;
        }
    }

    pub(super) fn ask_leave(&mut self, l: Leave) {
        self.leaving = Some(l);
    }

    pub(super) fn go_now(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        self.tool_page.picking = None;
        if !matches!(page, Page::Destinations | Page::CustomUploader) {
            self.upload_test = None;
        }
        // Another page is asked for: not what was being searched for.
        self.settings_search.clear();
        let now = self.place();
        self.nav.leave(now);
        self.page = page;
    }

    /// What's seen right now.
    pub(super) fn place(&self) -> Place {
        Place { page: self.page, part: self.settings_part, filter: self.stats_page.filter.clone() }
    }

    pub(super) fn show_place(&mut self, Place { page, part, filter }: Place) {
        self.settings_search.clear();
        (self.page, self.settings_part) = (page, part);
        self.stats_page.filter = filter;
    }

    /// Drop places that can't be returned to: an editor that's closed.
    pub(super) fn tidy_nav(&mut self) {
        let open = self.editor.is_some();
        self.nav.keep(|p| p.page != Page::Editor || open);
    }

    /// Back to what was seen before the last click; without any, home.
    pub(super) fn go_back(&mut self) {
        self.tidy_nav();
        let now = self.place();
        match self.nav.back(now) {
            Some(p) => self.show_place(p),
            None => self.page = Page::Home,
        }
    }

    pub(super) fn go_forward(&mut self) {
        self.tidy_nav();
        let now = self.place();
        if let Some(p) = self.nav.forward(now) {
            self.show_place(p);
        }
    }

    /// The mouse's back and forward buttons, Alt+Left and Alt+Right and the keyboard's back key.
    pub(super) fn turn(&mut self, forward: bool, cx: &mut Context<Self>) {
        // Back, with the picker up, closes it.
        if !forward && self.picking_files() {
            self.tool_page.picking = None;
            cx.notify();
            return;
        }
        // An open menu is only closed; a question or result open over the page stays.
        if close_popup(cx) || self.dialog_open() {
            return;
        }
        if forward {
            self.go_forward();
        } else if self.page != Page::Home || self.nav.previous().is_some() {
            self.go_back();
        }
        cx.notify();
    }

    pub(super) fn key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.key == "escape" && close_popup(cx) {
            return cx.stop_propagation();
        }
        if self.dialog_key(e, window, cx) {
            cx.notify();
            return cx.stop_propagation();
        }
        if self.theme_key(e, window, cx) {
            cx.notify();
            return cx.stop_propagation();
        }
        if self.picks_key(e, window, cx) {
            cx.notify();
            return cx.stop_propagation();
        }
        match k.key.as_str() {
            "left" | "right" if k.modifiers.alt => self.turn(k.key == "right", cx),
            "browserback" | "back" => self.turn(false, cx),
            "escape" if !e.is_held && self.picking_files() => {
                self.tool_page.picking = None;
                cx.notify();
            }
            // (Held after it has closed a box, it doesn't leave the page too.)
            "escape" if !e.is_held && self.page != Page::Home && !self.dialog_open() => {
                self.go_back();
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The part of Settings shown now.
    pub(super) fn settings_index(&self) -> usize {
        match self.page {
            Page::AppSettings => self.settings_part.min(SETTINGS.len() - 1),
            // Asked for the capture settings: the part last open among them, else Capture.
            Page::TaskSettings => match SETTINGS.get(self.settings_part).map(|c| c.show) {
                Some(Part::Task(_)) => self.settings_part,
                _ => SETTINGS.iter().position(|c| c.show == Part::Task(0)).unwrap_or(0),
            },
            p => SETTINGS.iter().position(|c| c.show == Part::Page(p)).unwrap_or(0),
        }
    }

    pub(super) fn open_settings(&mut self, i: usize) {
        match SETTINGS[i].show {
            Part::Page(p) => self.go(p),
            _ => {
                // (Before the part changes: Back returns to the one that was open.)
                if self.page != Page::AppSettings {
                    self.go(Page::AppSettings);
                } else if self.settings_part != i {
                    self.nav.leave(self.place());
                }
                self.settings_part = i;
            }
        }
    }

    /// The button on a page's top row that goes back one step.
    pub(super) fn back_button(&self, cx: &Context<Self>) -> AnyElement {
        let to = self.nav.previous().map_or("Gallery", Place::title);
        let same = to == self.place().title();
        let label = if same { "Back".to_string() } else { format!("Back to {to}") };
        let tip = if same { "Back to how this page was (mouse back button, Esc or Alt+Left)" } else { "Mouse back button, Esc or Alt+Left" };
        let back = App::on(cx, |app, _, _| app.go_back());
        bar_button("back", "\u{E72B}", label).on_click(move |_, w, cx| back(w, cx)).tip(tip).into_any_element()
    }

    /// A page: a header with its icon and title, then its contents.
    pub(super) fn page_view(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let page = self.page;
        if in_settings(page) {
            return self.settings_view(s, window, cx);
        }
        self.tidy_nav();
        let bar = page_bar(page.icon(), page.title().to_string(), vec![self.back_button(cx)]);
        // Pages with their own scrolling list use the whole area; the rest scroll as one.
        let whole = matches!(page, Page::History | Page::Editor | Page::Stats);
        let body = self.page_body(page, s, window, cx);
        let body = if whole {
            div().flex_1().min_h_0().w_full().child(body).into_any_element()
        } else {
            scroll(format!("page-{}", page.title()), div().max_w(px(760.0)).pt(px(SPACE_XS)).pb(px(SPACE_XXL)).child(body)).into_any_element()
        };
        under_bar(bar).child(body).into_any_element()
    }

    /// The contents of one page, drawn in the main area in place of the picture grid.
    pub(super) fn page_body(&mut self, page: Page, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match page {
            Page::History => self.history_page(s, window, cx),
            Page::Stats => {
                let (items, mut stats) = (std::mem::take(&mut self.items), std::mem::take(&mut self.stats_page));
                let out = stats.show(s, &items, self.moving.is_some(), window, cx);
                (self.items, self.stats_page) = (items, stats);
                out
            }
            // The comparison is in the test build only.
            #[cfg(windows)]
            Page::Compare if cfg!(debug_assertions) => self.compare_page(window, cx),
            Page::Tools => {
                let mut tools = std::mem::take(&mut self.tool_page);
                let out = tools.show(s, &self.shared.wake, &mut self.thumbs, window, cx);
                self.tool_page = tools;
                out
            }
            Page::Editor => self.editor_page(window, cx),
            _ => div().into_any_element(),
        }
    }

    /// Everything right of the menu.
    pub(super) fn central(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let stop = self.recording.then(|| {
            let stop = App::on(cx, |app, _, _| app.run(Action::StopRecording));
            strip("recording", "Recording the screen — click here to stop".into(), stop)
        });
        let waits = self.waiting.as_ref().filter(|w| !w.open).map(|w| w.captures.len()).map(|n| {
            let show = App::on(cx, |app, _, cx| app.reopen_waiting(cx));
            strip("waiting", if n == 1 { "1 capture isn't saved yet \u{2014} click here".into() } else { format!("{n} captures aren't saved yet \u{2014} click here") }, show)
        });
        let p = pal();
        let moves = self.moving.as_ref().map(|m| {
            use std::sync::atomic::Ordering::Relaxed;
            let (c, stops) = (m.control.clone(), m.control.stop.load(Relaxed));
            let says = if stops { "Stopping\u{2026}".into() } else { format!("Moving {} of {}", c.done.load(Relaxed), c.total.load(Relaxed)) };
            let stop = btn("Stop").id("stop-moving").enabled(!stops).click(move |_, _| c.stop.store(true, Relaxed));
            row().flex_none().justify_between().px(px(SPACE_XL)).py(px(SPACE_XS)).mr(px(SPACE_M)).mb(px(SPACE_M)).rounded(px(ROUND)).bg(p.tile).child(text(says)).child(stop)
        });
        let body = if self.page == Page::Home {
            self.gallery(s, window, cx)
        } else if self.picking_files() {
            self.pick_view(s, window, cx)
        } else {
            self.page_view(s, window, cx)
        };
        div().flex().flex_col().size_full().min_h_0().children(stop).children(waits).children(moves).child(div().flex_1().min_h_0().w_full().child(body)).into_any_element()
    }

    /// Earlier builds' viewer registration, brought up to date only when the window is in use.
    pub(super) fn check_viewer(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.viewer_checked || self.shot.is_some() || crate::BENCH.load(std::sync::atomic::Ordering::Relaxed) || !window.is_window_active() {
            return;
        }
        self.viewer_checked = true;
        if !crate::install::is_installed_copy() {
            return;
        }
        // Older versions had a separate registration switch.
        let mut on = self.shared.settings().internal_viewer || crate::associations::registered();
        if on && crate::associations::needs_upgrade() && !crate::associations::toggle(true) {
            on = false;
            self.toast("Viewer registration failed. Turn on the viewer to try again.", true);
        }
        self.edit(cx, |s| s.internal_viewer = on);
    }
}
