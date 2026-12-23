//! The glass effect: the main window lets the screen behind it through, soft, bent at the edges and
//! toned so that text on it can be read. Only Sharecrab's window has it; no setting of Windows
//! changes.
//!
//! - `looks`: what a glass is like (the ready-made ones and one's own), and the colours on it.
//! - `film`: what lies behind the window, from Windows.
//! - `draw`: the glass drawn from that.
//! - `live`: keeps a window's glass up to date.

#[cfg(windows)]
mod draw;
#[cfg(windows)]
mod film;
#[cfg(windows)]
mod live;
mod looks;

#[cfg(target_os = "linux")]
pub use crate::sys::glass::{missing, Live, Sample};
#[cfg(windows)]
pub use draw::Sample;
#[cfg(windows)]
pub use live::Live;
pub use looks::{dark, dress, in_use, Glass, MENU_GAP, OWN, READY, ROUNDEST, WIDEST};

/// How the glass of a window is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Not there yet, or not now: the window is drawn solid.
    Waiting,
    Shown,
    Failed(String),
}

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
    /// How far everything behind gets the brightness of the tint (0 to 1), and how strong the grain is.
    pub even: f32,
    pub grain: f32,
    /// How far the light of the rim reaches into the pane.
    pub glow: f32,
    pub _room: f32,
}

impl Pane {
    #[cfg(windows)]
    fn within(mut self, w: f32, h: f32) -> Pane {
        for (at, whole) in self.area[2..].iter_mut().zip([w, h]) {
            if *at <= 0.0 {
                *at += whole;
            }
        }
        self
    }

    /// What it makes of a colour behind it, without the grain (glass.hlsl does the same).
    pub fn over(&self, c: [f32; 3]) -> [f32; 3] {
        let light = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let grey = light(c);
        let c = c.map(|v| (grey + (v - grey) * self.saturation).clamp(0.0, 1.0));
        let (is, wanted) = (light(c), light(self.tint));
        let far = c.map(|v| v - is);
        // As much of the colour as this brightness has room for.
        let part = far.iter().map(|f| if *f < 0.0 { wanted / -f } else { (1.0 - wanted) / f.max(1e-4) }).fold(1.0, f32::min);
        std::array::from_fn(|i| {
            let (plain, even) = (c[i] * self.brightness, (wanted + far[i] * part).min(self.brightness));
            let c = plain + (even - plain) * self.even;
            c + (self.tint[i] - c) * self.cover
        })
    }
}

/// Why there can be no glass now, when that is so.
#[cfg(windows)]
pub fn missing() -> Option<&'static str> {
    use windows_sys::Win32::UI::{Accessibility::HIGHCONTRASTW, WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST}};
    // Windows leaves a window out of the pictures of its screen from version 24H2.
    if crate::sys::pc::windows_build() < 26100 {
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
