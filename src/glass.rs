//! The glass effect: the main window lets the screen behind it through, soft, bent at the edges and
//! toned so that text on it can be read. Only Sharecrab's window has it; no setting of Windows
//! changes.
//!
//! - `looks`: what a glass is like (the ready-made ones and one's own), and the colours on it.
//! - `layered`: the values of the glass with two layers of blur.
//! - `lens`: the small lens under the open page's row.
//! - `film`: what lies behind the window, from Windows.
//! - `canvas`: the steps from that to the glass, which every system's own `draw` does.
//! - `draw`: the glass drawn from that.
//! - `live`: keeps a window's glass up to date.

pub mod canvas;
#[cfg(windows)]
mod draw;
#[cfg(windows)]
mod film;
#[cfg(windows)]
mod live;
mod layered;
pub mod lens;
mod looks;
#[cfg(test)]
mod tests;

#[cfg(target_os = "linux")]
pub use crate::sys::glass::{missing, only_tone, panes, sample, Live, Sample};
#[cfg(windows)]
pub use draw::Sample;
#[cfg(windows)]
pub use live::Live;
pub use layered::MARKS;
pub use looks::{dark, dress, in_use, Dress, Glass, Kind, OWN, READY, ROUNDEST, WIDEST};

/// How the glass of a window is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Not there yet, or not now: the window is drawn solid.
    Waiting,
    Shown,
    Failed(String),
}

/// Whether the desktop blurs, and only the tone is Sharecrab's. Here the whole glass is.
#[cfg(windows)]
pub fn only_tone() -> bool {
    false
}

/// Small pictures of glass over this one.
#[cfg(windows)]
pub fn sample(_: &gpui::Window, behind: &image::RgbaImage) -> windows::core::Result<Sample> {
    Sample::new(behind)
}

/// What the window itself draws of the glass: nothing, it is on a layer of its own.
#[cfg(windows)]
pub fn panes(_: &Look, _: f32) -> Option<gpui::AnyElement> {
    None
}

/// What to draw: how often the blur doubles, and the panes, from the lowest up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub blur: f32,
    /// The same for the clearer picture, which has the details.
    pub clearer: f32,
    pub panes: Vec<Pane>,
}

/// The least blur of the soft picture: it is always halved once.
const LEAST: f32 = 0.01;

/// The blur of a clearer picture that is halved once, with its reads as far apart as for the soft one.
pub fn halved_once(blur: f32) -> f32 {
    let blur = blur.max(LEAST);
    blur - blur.ceil() + 1.0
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
    /// Whether that light goes towards white (0) or is added to the colours (1).
    pub adds: f32,
    /// A fixed way from dark to bright instead of the brightness: over black, over white, its curve,
    /// and how much of this there is.
    pub range: [f32; 4],
    /// Details that go with the glass and against it, which way that is, and how the saturation
    /// changes from dark to bright.
    pub detail: [f32; 4],
    /// The dark line outside: at the sides, at the lit faces, its width; and the colour from beside the glass on the rim.
    pub outline: [f32; 4],
    /// How square the corners are, how far only the faces towards the light are lit, and its angle.
    pub square: f32,
    pub faces: f32,
    pub angle: f32,
    /// The most light behind white text (0: any).
    pub limit: f32,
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

    /// One colour that does the same as brightness, tint and cover when it lies over what is behind:
    /// red, green, blue and how much it covers.
    #[cfg(any(target_os = "linux", test))]
    pub fn flat(&self) -> [f32; 4] {
        let covers = 1.0 - self.brightness * (1.0 - self.cover);
        let [r, g, b] = self.tint.map(|v| if covers > 0.0 { v * self.cover / covers } else { 0.0 });
        [r, g, b, covers]
    }

    /// What it makes of a colour behind it, without the grain (glass.hlsl does the same).
    pub fn over(&self, c: [f32; 3]) -> [f32; 3] {
        let light = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let grey = light(c);
        let [black, white, curve, ranged] = self.range;
        let level = black + (white - black) * grey * (1.0 + (curve - 1.0) * grey);
        let toned = c.map(|v| (level + (v - grey) * (self.saturation + self.detail[3] * grey)).clamp(0.0, 1.0));
        let c = c.map(|v| (grey + (v - grey) * self.saturation).clamp(0.0, 1.0));
        let (is, wanted) = (light(c), light(self.tint));
        let far = c.map(|v| v - is);
        // As much of the colour as this brightness has room for.
        let part = far.iter().map(|f| if *f < 0.0 { wanted / -f } else { (1.0 - wanted) / f.max(1e-4) }).fold(1.0, f32::min);
        let c: [f32; 3] = std::array::from_fn(|i| {
            let (plain, even) = (c[i] * self.brightness, (wanted + far[i] * part).min(self.brightness));
            let c = plain + (even - plain) * self.even;
            let c = c + (toned[i] - c) * ranged;
            c + (self.tint[i] - c) * self.cover
        });
        if self.limit <= 0.0 {
            return c;
        }
        let part = (self.limit / light(c.map(|v| v * v)).max(1e-4)).min(1.0).sqrt();
        c.map(|v| v * part)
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

/// Let what lies behind a window's own picture through, or not. (On Linux, the glass is part of that picture.)
pub fn open(window: &gpui::Window, on: bool) {
    use gpui::WindowBackgroundAppearance::{Blurred, Opaque, Transparent};
    window.set_background_appearance(if !on { Opaque } else if only_tone() { Blurred } else if cfg!(windows) { Transparent } else { Opaque });
}
