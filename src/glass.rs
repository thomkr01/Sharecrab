//! The main window as glass: Windows 11's acrylic lies behind it, and the opacity setting says how
//! much of the page and the menu covers it.

use crate::icons::{contrast, geo::Color32, Palette};

/// The opacity of a new Sharecrab: small text stays readable over any window.
pub const START: u32 = 91;
/// Below this, the menu can't be read over a bright window.
pub const LOWEST: u32 = 50;

/// How solid the page and the menu are at this opacity (0 to 1). The menu lets more through, as its
/// text is stronger: 20 % in the dark look, 35 % in the light one, and less of that from 90 % up.
pub fn covers(opacity: u32, dark: bool) -> (f32, f32) {
    let page = opacity.clamp(LOWEST, 100);
    let more = if dark { 20 } else { 35 } * (100 - page).min(10) / 10;
    (page as f32 / 100.0, (page - more) as f32 / 100.0)
}

/// Whether text stays at a contrast of 4.5 with the brightest and the darkest window behind it.
pub fn readable(p: &Palette, opacity: u32) -> bool {
    let (page, menu) = covers(opacity, p.dark);
    [Color32::WHITE, Color32::BLACK].iter().all(|behind| {
        let on = |c: Color32, cover: f32| behind.lerp_to_gamma(c, cover);
        [p.weak, p.accent, p.red, p.green].iter().all(|c| contrast(*c, on(p.panel, page)) >= 4.5) && contrast(p.text, on(p.bg, menu)) >= 4.5
    })
}

/// Why Windows shows no glass, when it doesn't.
pub fn missing() -> Option<&'static str> {
    // Acrylic behind a whole window came with version 22H2.
    if crate::applog::windows_build() < 22621 {
        return Some("It has no effect here: it needs Windows 11, version 22H2 or later.");
    }
    #[cfg(windows)]
    if crate::autostart::reg::get_dword(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "EnableTransparency") == Some(0) {
        return Some("It has no effect now: \u{201C}Transparency effects\u{201D} is off in Windows Settings \u{203A} Personalization \u{203A} Colors.");
    }
    None
}

/// Put the glass behind the window, or take it away.
pub fn lay(window: &gpui::Window, on: bool) {
    use gpui::WindowBackgroundAppearance::{MicaBackdrop, Opaque};
    window.set_background_appearance(if on { MicaBackdrop } else { Opaque });
    // GPUI has no name for acrylic: it goes in the place of the material GPUI just set.
    // DWMWA_SYSTEMBACKDROP_TYPE = 38, DWMSBT_TRANSIENTWINDOW = 3.
    #[cfg(windows)]
    if on {
        unsafe { windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(crate::ui::hwnd_of(window) as _, 38, &3i32 as *const i32 as _, 4) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_opacity_covers_the_page_and_more_shows_through_the_menu() {
        assert_eq!(covers(100, true), (1.0, 1.0));
        assert_eq!(covers(100, false), (1.0, 1.0));
        assert_eq!(covers(90, true), (0.9, 0.7));
        assert_eq!(covers(90, false), (0.9, 0.55));
        assert_eq!(covers(0, true), covers(LOWEST, true));
        for dark in [true, false] {
            let menu: Vec<f32> = (LOWEST..=100).map(|o| covers(o, dark).1).collect();
            assert!(menu.windows(2).all(|m| m[0] <= m[1]) && menu[0] > 0.0);
        }
    }

    #[test]
    fn text_is_readable_at_the_start() {
        for (i, t) in crate::icons::themes().iter().enumerate() {
            for dark in [true, false] {
                let p = crate::icons::palette(dark, i);
                assert!(readable(&p, START) && !readable(&p, LOWEST), "{} {dark}", t.name);
            }
        }
    }
}
