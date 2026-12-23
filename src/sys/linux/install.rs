//! The installed program, and leaving again.

pub use sharecrab_linux::install::is_installed_copy;
use crate::icons::{ask_buttons, ask_head, check, col, row, set_colours, set_gradients, set_theme};
use crate::sys::window;
use gpui::{prelude::*, px, size, Bounds, Context, TitlebarOptions, Window, WindowBounds, WindowOptions};
use sharecrab_linux::install as system;
use std::path::Path;

/// Puts the unpacked package in its place (install.sh).
pub fn install(folder: &Path) -> Result<(), String> {
    system::install(folder).map_err(|e| format!("Sharecrab couldn't be installed: {e:#}"))?;
    println!("Sharecrab is installed. Start it from the menu of your programs.");
    Ok(())
}

/// Takes Sharecrab away, after a yes in a window unless it was given already.
pub fn uninstall(yes: bool) -> Result<(), String> {
    if yes {
        return remove(false);
    }
    crate::icons::run(|cx| {
        let s = crate::settings::Settings::load();
        set_theme(s.dark_theme);
        set_colours(&s.colour_theme, &s.custom_theme);
        set_gradients(s.gradients);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(460.0), px(280.0)), cx))),
            titlebar: Some(TitlebarOptions { title: Some(LEAVE.into()), ..Default::default() }),
            is_resizable: false,
            ..Default::default()
        };
        let opened = cx.open_window(window::for_desktop(options), |_, cx| cx.new(|_| Leaving { all: false, stage: Stage::Asks }));
        cx.spawn(async move |cx| {
            if let Err(e) = opened.await {
                eprintln!("Sharecrab: the question couldn't be shown: {e}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}

/// `all`: its settings and history too.
fn remove(all: bool) -> Result<(), String> {
    if !crate::native::end_running() {
        return Err("Sharecrab is still busy, with an upload for example. Close it, then try again.".into());
    }
    system::uninstall().map_err(|e| format!("Couldn't remove Sharecrab: {e:#}"))?;
    if all {
        // (The folder goes too when nothing else is in it.)
        let _ = std::fs::remove_dir(crate::settings::remove_own_files());
    }
    Ok(())
}

const LEAVE: &str = "Uninstall Sharecrab";

/// The question, and then what came of it.
struct Leaving {
    all: bool,
    stage: Stage,
}

enum Stage {
    Asks,
    Works,
    Done(Result<(), String>),
}

impl Render for Leaving {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.stage {
            Stage::Asks => {
                let tick = cx.listener(|view, on: &bool, _, cx| {
                    view.all = *on;
                    cx.notify();
                });
                let answer = cx.listener(|view, yes: &bool, window, cx| {
                    if !yes {
                        return window.remove_window();
                    }
                    view.stage = Stage::Works;
                    cx.notify();
                    // (The running Sharecrab can take a while to end.)
                    let all = view.all;
                    let gone = cx.background_executor().spawn(async move { remove(all) });
                    cx.spawn(async move |view, cx| {
                        let gone = gone.await;
                        let _ = view.update(cx, |view, cx| {
                            view.stage = Stage::Done(gone);
                            cx.notify();
                        });
                    })
                    .detach();
                });
                col()
                    .child(ask_head("\u{E74D}", "Uninstall Sharecrab?", "Your pictures are kept."))
                    .child(row().justify_center().mt(px(10.0)).child(check("all", self.all, "Remove settings, history and logs", move |on, w, cx| tick(&on, w, cx))))
                    .child(ask_buttons(&[("Cancel", false), ("Uninstall", true)], move |k, w, cx| answer(&(k == 1), w, cx)))
            }
            Stage::Works => col().child(ask_head("\u{E74D}", "Removing Sharecrab\u{2026}", "")),
            Stage::Done(done) => {
                let (icon, title, says) = match done {
                    Ok(()) => ("\u{E930}", "Sharecrab is removed", "Your pictures are where they were."),
                    Err(why) => ("\u{E783}", "Sharecrab is still installed", why.as_str()),
                };
                col().child(ask_head(icon, title, says.to_string())).child(ask_buttons(&[("Close", true)], |_, window, _| window.remove_window()))
            }
        };
        let page = crate::ui::sheet().flex().flex_col().justify_center().p(px(20.0)).child(body);
        window::framed(LEAVE, page, window)
    }
}

/// Videos other copies play hold nothing here: a running program's file can be replaced.
pub fn close_videos() -> bool {
    true
}

pub mod associations {
    //! Opening pictures and videos from the file manager: the desktop's own settings do that.

    pub fn registered() -> bool {
        false
    }
    pub fn needs_upgrade() -> bool {
        false
    }
    pub fn toggle(_: bool) -> bool {
        true
    }
    pub fn restore_guide() -> Option<String> {
        None
    }
}
