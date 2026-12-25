//! The list of Settings, its search, and the page that shows a part of it.

use super::*;

/// What a part of Settings shows: a group of the general settings, of the capture settings,
/// or a page of its own.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Part {
    General(usize),
    Task(usize),
    Page(Page),
}

/// A part of Settings in its list: icon, name, words the search finds it
/// by, and what it shows.
pub(super) struct SettingsPart {
    pub(super) icon: &'static str,
    pub(super) name: &'static str,
    pub(super) words: &'static str,
    pub(super) show: Part,
    /// Another part shown under it, with its own heading.
    pub(super) also: Option<(Part, &'static str)>,
    /// A line above it in the list.
    pub(super) gap: bool,
}

pub(super) const SETTINGS: [SettingsPart; 14] = [
    // The former "... settings" pages first.
    SettingsPart { icon: "\u{E713}", name: "General", words: "tray close start windows notification corner picture toast", show: Part::General(0), also: None, gap: false },
    SettingsPart { icon: "\u{E765}", name: "Hotkeys", words: "keys shortcuts keyboard print screen", show: Part::Page(Page::Hotkeys), also: None, gap: false },
    SettingsPart { icon: "\u{E909}", name: "Destinations", words: "upload imgur catbox litterbox share link", show: Part::Page(Page::Destinations), also: None, gap: false },
    SettingsPart { icon: "\u{E753}", name: "Custom uploader", words: "sxcu custom upload server", show: Part::Page(Page::CustomUploader), also: None, gap: false },
    // Then the rest.
    SettingsPart { icon: "\u{E790}", name: "Appearance", words: "theme dark light look colour custom file opacity transparent blur tint glass gallery", show: Part::General(1), also: None, gap: true },
    SettingsPart { icon: "\u{E722}", name: "Capture", words: "pointer cursor mouse delay fullscreen game window see-through shadow fixed region scrolling auto", show: Part::Task(0), also: None, gap: false },
    SettingsPart { icon: "\u{E70F}", name: "After capture", words: "beautify effect actions programs steps", show: Part::Task(1), also: None, gap: false },
    SettingsPart { icon: "\u{E91B}", name: "Image", words: "png jpeg jpg webp quality format smaller", show: Part::Task(2), also: None, gap: false },
    SettingsPart { icon: "\u{E8B7}", name: "Files and folders", words: "screenshots folder subfolder save where file names name pattern random date structure", show: Part::General(2), also: Some((Part::Task(3), "File names")), gap: false },
    SettingsPart { icon: "\u{E714}", name: "Screen recording", words: "video gif mp4 webm bitrate fps frame webcam sound volume microphone audio ffmpeg converter hdr exact copy replay", show: Part::Task(6), also: None, gap: false },
    SettingsPart { icon: "\u{E8D2}", name: "Text reading", words: "ocr text language read copy search pictures ai analysis openai ollama openrouter analyse key model", show: Part::Task(5), also: Some((Part::Task(4), "AI analysis")), gap: false },
    SettingsPart { icon: "\u{E90F}", name: crate::sys::Depends::ActionsToolbar.name(), words: "toolbar buttons bar", show: Part::General(4), also: None, gap: false },
    SettingsPart { icon: "\u{E81C}", name: "Log and backups", words: "log backup export import restore sharex bring transfer", show: Part::General(5), also: Some((Part::General(6), "ShareX")), gap: false },
    SettingsPart { icon: "\u{E946}", name: "About", words: "version updates update github test versions download install notify notification licence star report releases what's new", show: Part::Page(Page::About), also: None, gap: false },
];

/// This page is shown inside Settings.
pub(super) fn in_settings(p: Page) -> bool {
    matches!(p, Page::AppSettings | Page::TaskSettings) || SETTINGS.iter().any(|c| c.show == Part::Page(p))
}

/// What the search finds each part by: name and words. (One that isn't shown here has none.)
fn searched() -> [(&'static str, &'static str); SETTINGS.len()] {
    SETTINGS.map(|c| if crate::sys::shows(c.name) { (c.name, c.words) } else { ("", "") })
}

impl App {
    /// The settings matching what's typed, from every page; one opens its page at it.
    pub(super) fn settings_results(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.settings_found.is_empty() {
            self.settings_found = setsearch::collect(SETTINGS.len(), |i| {
                let part = &SETTINGS[i];
                if !crate::sys::shows(part.name) {
                    return;
                }
                self.settings_part(part.show, s, window, cx);
                if let Some((more, heading)) = part.also {
                    setsearch::heading(heading);
                    self.settings_part(more, s, window, cx);
                }
            });
        }
        let hits = setsearch::find(&self.settings_search, &searched(), &self.settings_found);
        let mut body = col();
        if hits.is_empty() {
            body = body.child(weak("Nothing found."));
        }
        for (n, hit) in hits.into_iter().enumerate() {
            let (page, found, place) = match hit {
                Hit::Setting(k) => {
                    let e = &self.settings_found[k];
                    let name = SETTINGS[e.page].name;
                    let place = if e.section.is_empty() { name.to_string() } else { format!("{name} \u{203A} {}", e.section) };
                    (e.page, Some(e.clone()), place)
                }
                Hit::Page(i) => (i, None, "Page".to_string()),
            };
            let (title, sub) = found.as_ref().map_or_else(|| (SETTINGS[page].name.to_string(), String::new()), |e| (e.title.clone(), e.sub.clone()));
            let open = App::on(cx, move |app, _, cx| app.open_found(page, found.clone(), cx));
            let boxed = setsearch::result_row(card_box(), &title, &sub, &place);
            let accent = pal().accent;
            body = body.child(reach(boxed.id(("found", n))).cursor_pointer().hover(move |d| d.border_color(accent.gamma_multiply(0.6))).on_click(move |_, w, cx| open(w, cx)));
        }
        body
    }

    /// Opens a result's page, at its setting and with it marked for a moment.
    pub(super) fn open_found(&mut self, page: usize, setting: Option<setsearch::Entry>, cx: &mut Context<Self>) {
        self.settings_search.clear();
        self.open_settings(page);
        let Some(setting) = setting else { return };
        let mark = setsearch::mark(&setting, self.seen.down[page].clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1600)).await;
            let _ = this.update(cx, |_, cx| {
                setsearch::unmark(mark);
                cx.notify();
            });
        })
        .detach();
    }

    /// Settings: "Settings", a search box and the list of parts on the
    /// left, the chosen part beside it; while the box has text, what it finds.
    pub(super) fn settings_view(&mut self, s: &Settings, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = pal();
        let cur = self.settings_index();
        let searching = !self.settings_search.trim().is_empty();
        let mut list = col().gap(px(SPACE_XXS));
        for (i, c) in SETTINGS.iter().enumerate().filter(|(_, c)| crate::sys::shows(c.name)) {
            if c.gap {
                list = list.child(separator());
            }
            let go = App::on(cx, move |app, _, _| {
                app.settings_search.clear();
                app.open_settings(i);
            });
            list = list.child(page_row(c.name, i as f32 / (SETTINGS.len() - 1) as f32, c.icon, c.name, i == cur && !searching, None).on_click(move |_, w, cx| go(w, cx)));
        }
        let (top_icon, top_name) = if searching { ("\u{E721}", "Search results") } else { (SETTINGS[cur].icon, SETTINGS[cur].name) };
        self.tidy_nav();
        let top = page_bar(top_icon, top_name.to_string(), vec![self.back_button(cx)]);
        let body = if searching {
            self.settings_results(s, window, cx)
        } else {
            self.settings_found.clear();
            let part = &SETTINGS[cur];
            setsearch::top();
            let mut body = col().child(self.settings_part(part.show, s, window, cx));
            if let Some((more, heading)) = part.also {
                body = body.child(strong(heading).text_size(px(HEADING_SIZE)).mt(px(SPACE_XL)).mb(px(SPACE_S))).child(self.settings_part(more, s, window, cx));
            }
            body
        };
        let body = body.gap(px(0.0)).max_w(px(760.0)).pt(px(SPACE_XS)).pb(px(SPACE_XXL));
        // Results start at the top; each part keeps its own place.
        let right = if searching { scroll("settings-results", body) } else { scroll(format!("settings-{cur}"), body).handle(&self.seen.down[cur]) };
        let search = search_field("settings-search", &self.settings_search, "Search settings", None, App::with(cx, |app, t, _, _| app.settings_search = t));
        div()
            .flex()
            .size_full()
            .min_h_0()
            .child(
                col()
                    .flex_none()
                    .w(px(196.0))
                    .h_full()
                    .px(px(SPACE_S))
                    .py(px(SPACE_M))
                    .gap(px(SPACE_M))
                    .border_r_1()
                    .border_color(p.sep)
                    .child(text("Settings").text_size(px(LARGE_TEXT)).line_height(px(28.0)))
                    .child(search)
                    .child(scroll("settings-list", list)),
            )
            .child(div().flex_1().min_w_0().h_full().pl(px(SPACE_XXL)).child(under_bar(top).child(div().relative().flex_1().min_h_0().w_full().child(right).child(scrollbar("settings-sideways", &self.seen.sideways).sideways()))))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (Without a desktop, as in most test runs, the toolbar is one that isn't shown.)
    #[test]
    fn the_search_finds_only_the_parts_that_are_shown() {
        for (i, part) in SETTINGS.iter().enumerate() {
            let found = setsearch::find(part.name, &searched(), &[]).contains(&Hit::Page(i));
            assert_eq!(found, crate::sys::shows(part.name), "{}", part.name);
        }
    }
}
