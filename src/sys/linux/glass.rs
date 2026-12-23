//! No desktop here gives a program the picture behind its window. Some blur it themselves: the window
//! lets that through, and Sharecrab lays only the tone of the glass over it.

use crate::glass::{Look, Pane, State};
use gpui::{div, prelude::*, px, AnyElement, Div, Rgba};
use sharecrab_linux::{blur, Can};

/// Why there can be no glass now, when that is so.
pub fn missing() -> Option<&'static str> {
    (blur::can() != Can::Yes).then_some("This desktop doesn't blur what is behind a window.")
}

/// Whether the desktop blurs, and only the tone is Sharecrab's.
pub fn only_tone() -> bool {
    missing().is_none()
}

/// A window's glass. The desktop keeps it up to date.
pub struct Live;

impl Live {
    pub fn new(_: isize, _: Look, _: impl Fn() + Send + 'static) -> Option<Live> {
        Some(Live)
    }

    pub fn state(&self) -> State {
        State::Shown
    }

    pub fn look(&mut self, _: Look) {}
}

/// The panes of a glass whose blur is the desktop's, to lie under all else in the window.
pub fn panes(look: &Look, scale: f32, round: f32) -> Option<AnyElement> {
    let [page, menu] = &look.panes[..] else { return None };
    let [left, top, right, bottom] = menu.area.map(|v| px(v / scale));
    let rim = gpui::white().opacity((menu.rim * 0.12).min(1.0));
    let menu = div().absolute().left(left).top(top).bottom(-bottom).w(right - left).rounded(px(menu.corners / scale)).border_1().border_color(rim);
    Some(toned(page).rounded(px(round)).child(menu).into_any_element())
}

fn toned(pane: &Pane) -> Div {
    let [r, g, b, a] = pane.flat();
    div().absolute().inset_0().bg(Rgba { r, g, b, a })
}

/// A picture as the desktop would blur it.
pub struct Sample(image::RgbaImage);

impl Sample {
    pub fn new(behind: &image::RgbaImage) -> Result<Sample, String> {
        Ok(Sample(behind.clone()))
    }

    pub fn picture(&mut self, look: &Look, (w, h): (u32, u32)) -> Result<image::RgbaImage, String> {
        let small = image::imageops::thumbnail(&self.0, w, h);
        Ok(image::imageops::fast_blur(&small, look.blur.exp2()))
    }
}
