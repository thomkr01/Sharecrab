//! What Sharecrab asks of the system it runs on: one folder for each system. The rest
//! of the program names no system; it uses the modules by their own names (`crate::native`,
//! `crate::capture`; see main.rs).

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use self::linux::*;

/// The low parts, which use no other module of Sharecrab.
pub use crate::os::{card, clipboard, files, fonts, once, pc, photos, words};

pub mod awake;
pub mod cardpicture;
mod depends;
pub use depends::{shows, Depends};
pub mod under;

/// GPUI, for every process that shows its windows.
pub fn run(start: impl FnOnce(&mut gpui::App) + 'static) {
    gpui::Application::new_inaccessible(window::platform()).run(|cx| {
        // Text in shades of its own colour, without coloured edges.
        cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
        // The pointer stays in sight while typing.
        cx.set_cursor_hide_mode(gpui::CursorHideMode::Never);
        follow_motion(cx);
        fonts::add(cx);
        window::start(cx);
        start(cx)
    });
}

/// The mouse wheel and switches glide only where the system lets animations show. No window waits for the answer.
pub fn follow_motion(cx: &mut gpui::App) {
    let asked = crate::faults::background(cx.background_executor(), crate::faults::Code::Background, pc::moves_now);
    cx.spawn(async move |cx| {
        if let Some(moves) = asked.await {
            crate::icons::SWITCHES_GLIDE.store(moves, std::sync::atomic::Ordering::Relaxed);
            cx.update(|cx| cx.set_wheel_glide(moves));
        }
    })
    .detach();
}

/// A window in the list of the window inspector.
pub struct Listed {
    pub id: String,
    pub program: String,
    pub size: (i32, i32),
    pub title: String,
}

/// Why there are no hotkeys, and the commands to bind keys to instead, each with what it does.
pub type KeyCommands = (&'static str, Vec<(&'static str, &'static str)>);

/// Whether an action works here: one that can't isn't offered anywhere.
pub fn offers(action: crate::action::Action) -> bool {
    can_do(action.info().needs)
}

/// Where the system gives no hotkeys. None where Sharecrab has them.
pub fn key_commands() -> Option<KeyCommands> {
    let why = no_hotkeys()?;
    let works = crate::action::commands().into_iter().filter(|c| offers(c.1));
    Some((why, works.map(|c| (c.0, c.1.label())).collect()))
}

#[cfg(test)]
pub(crate) mod parity;
