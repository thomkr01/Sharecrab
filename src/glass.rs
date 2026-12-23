//! The glass effect: the main window lets the screen behind it through, soft, bent at the edges and
//! toned so that text on it can be read. Only Sharecrab's window has it; no setting of Windows
//! changes.
//!
//! - `looks`: what a glass is like (the ready-made ones and one's own), and the colours on it.
//! - `film`: what lies behind the window, from Windows.
//! - `draw`: the glass drawn from that.
//! - `live`: keeps a window's glass up to date.

mod draw;
mod film;
mod live;
mod looks;

pub use draw::Sample;
pub use live::{Live, State};
pub use looks::{dark, dress, in_use, Glass, MENU_GAP, OWN, READY, ROUNDEST};

/// What to draw: how often the blur doubles, and the panes, from the lowest up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub blur: f32,
    pub panes: Vec<Pane>,
}

/// One pane of glass (glass.hlsl). Lengths are in pixels.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pane {
    /// Left, top, right and bottom. Right or bottom at 0 or less: from the window's far edge.
    pub area: [f32; 4],
    pub corners: f32,
    /// The width of the bent edge, how far it bends, and how bright its rim is.
    pub edge: f32,
    pub bend: f32,
    pub rim: f32,
    pub tint: [f32; 3],
    /// How much of the tint covers what is behind (0 to 1).
    pub cover: f32,
    pub brightness: f32,
    pub saturation: f32,
    /// How much of the clearer picture is in its middle.
    pub sharp: f32,
    /// The shadow it throws on the panes under it.
    pub shadow: f32,
}

impl Pane {
    fn within(mut self, w: f32, h: f32) -> Pane {
        for (at, whole) in self.area[2..].iter_mut().zip([w, h]) {
            if *at <= 0.0 {
                *at += whole;
            }
        }
        self
    }
}

/// Why there can be no glass now, when that is so.
pub fn missing() -> Option<&'static str> {
    use windows_sys::Win32::UI::{Accessibility::HIGHCONTRASTW, WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST}};
    // Windows leaves a window out of the pictures of its screen from version 24H2.
    if crate::applog::windows_build() < 26100 {
        return Some("It needs Windows 11, version 24H2 or later.");
    }
    let mut c: HIGHCONTRASTW = unsafe { std::mem::zeroed() };
    c.cbSize = size_of::<HIGHCONTRASTW>() as u32;
    // HCF_HIGHCONTRASTON = 1
    if unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, c.cbSize, &mut c as *mut _ as _, 0) } != 0 && c.dwFlags & 1 != 0 {
        return Some("It is off while Windows uses a contrast theme.");
    }
    None
}

/// Let what lies behind a window's own picture through, or not.
pub fn open(window: &gpui::Window, on: bool) {
    use gpui::WindowBackgroundAppearance::{Opaque, Transparent};
    window.set_background_appearance(if on { Transparent } else { Opaque });
}
