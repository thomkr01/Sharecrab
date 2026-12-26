//! What hardware is here while a page shows settings that need it, and the line that says what is used
//! in the place of what isn't.

use super::*;
use crate::hardware::{Hardware, Here};

/// How often it's looked at while such a page is open.
const EVERY: Duration = Duration::from_secs(2);

/// What is here now. The camera is asked for only with the webcam on.
fn look(s: &Settings) -> Here {
    Here {
        microphones: Some(crate::audio::microphones()),
        cameras: s.webcam.then(crate::webcam::cameras),
        speakers: Some(crate::audio::speakers()),
        h265: s.wants().h265.then(|| crate::rec_native::mf::H265.ask(|| ())).flatten().map(|by| by.is_some()),
        hdr_screen: crate::capture::shows_hdr(),
        region_screen: s.custom_region.map(|r| crate::actions::on_the_screens(r, crate::capture::virtual_screen()).is_some()),
        card: crate::bgremove::card(),
    }
}

impl App {
    fn shows_hardware(&self) -> bool {
        let part = SETTINGS.get(self.settings_index()).map(|c| c.show);
        in_settings(self.page) && [Some(Part::Task(0)), Some(Part::Task(6))].contains(&part) && (self.shot.is_some() || visible(self.hwnd) && !window::minimised(self.hwnd))
    }

    /// Looks again and again while such a page is seen, so that the page follows what is plugged in.
    pub(super) fn watch_hardware(&mut self, cx: &mut Context<Self>) {
        if self.watching || !self.shows_hardware() {
            return;
        }
        self.watching = true;
        cx.spawn(async move |this, cx| loop {
            let Ok(Some(job)) = this.update(cx, |app, cx| {
                app.watch_on().then(|| {
                    let s = app.shared.settings();
                    faults::background(cx.background_executor(), Code::Background, move || look(&s))
                })
            }) else {
                break;
            };
            if let Some(here) = job.await {
                let _ = this.update(cx, |app, cx| {
                    if app.here != here {
                        app.here = here;
                        cx.notify();
                    }
                });
            }
            cx.background_executor().timer(EVERY).await;
        })
        .detach();
    }

    /// Whether the page is still there. Else the next one begins anew.
    fn watch_on(&mut self) -> bool {
        self.watching = self.shows_hardware();
        self.watching
    }
}

/// The line under a setting whose hardware isn't here.
pub(super) fn instead(what: Hardware, s: &Settings, here: &Here) -> Option<Div> {
    what.note(&s.wants(), here).map(|says| row().mt(px(SPACE_M)).pl(px(CARD_INDENT)).gap(px(SPACE_S)).child(icon("\u{E946}", BODY, pal().accent)).child(small(says).flex_1().text_color(pal().text)))
}
