//! Dragging files out of the window. On a Wayland desktop GPUI's own drag hands the file to the desktop
//! once the pointer leaves the window. GPUI starts no such drag on X11: the system module does.

use crate::icons::{pal, render_image, text};
use crate::style::*;
use gpui::{div, img, point, prelude::*, px, size, BgraImage, Context, Div, ExternalDragPayload, FileDragPaths, FileDragPicture, Pixels, Point, RenderImage, SharedString, Stateful, Window};
use image::RgbaImage;
use sharecrab_linux::{drag, Can};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The longest side of the picture under the pointer, and how far it is from the pointer.
pub const SIDE: f32 = 96.0;
const AWAY: f32 = 12.0;

thread_local! {
    /// The small picture of what is dragged now, in the window's pixels.
    static PICTURE: RefCell<Option<(RgbaImage, f32)>> = const { RefCell::new(None) };
}

/// What happened to a drag.
pub enum Outcome {
    Copied,
    Linked,
    OnItself,
    Cancelled,
}

/// Dropped back on Sharecrab itself, a file of ours arrives as ours, not as one to upload.
pub fn take_own_drop() -> bool {
    false
}

/// The drag on X11, until the button is let go. (On Wayland it starts from what `source` set up.)
pub async fn files(_: isize, paths: &[PathBuf]) -> Result<Outcome, String> {
    if drag::can() != Can::Yes {
        return Ok(Outcome::Cancelled);
    }
    let (tell, told) = async_channel::bounded(1);
    let paths = paths.to_vec();
    let picture = PICTURE.take().map(|(picture, scale)| (picture, (AWAY * scale) as i16));
    let _ = std::thread::Builder::new().name("drag".into()).spawn(move || tell.send_blocking(drag::offer(&paths, picture)));
    match told.recv().await {
        Ok(Ok(true)) => Ok(Outcome::Copied),
        Ok(Ok(false)) | Err(_) => Ok(Outcome::Cancelled),
        Ok(Err(e)) => Err(format!("{e:#}")),
    }
}

/// `face` can be dragged out of the window: the file at `path` is copied where it's dropped. `picture`
/// shows what is in it, at least as large as `SIDE`.
pub fn source(face: Stateful<Div>, path: &Path, picture: Option<Arc<RenderImage>>) -> Stateful<Div> {
    face.on_drag(path.to_path_buf(), move |path: &PathBuf, grabbed, window, cx| {
        let scale = window.scale_factor();
        let picture = picture.as_ref().and_then(|picture| small(picture, scale));
        let shown = picture.clone().map(|p| (p.width() as f32 / scale, render_image(p)));
        PICTURE.set(picture.map(|p| (p, scale)));
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        cx.new(|_| Dragged { name: name.into(), picture: shown, grabbed })
    })
    .external_drag_payload(|path: &PathBuf, _, _| {
        let files = FileDragPaths::new([(path.clone(), false)]);
        Some(ExternalDragPayload::Files(match PICTURE.take().and_then(|(p, scale)| beside(&p, scale)) {
            Some(picture) => files.with_picture(picture),
            None => files,
        }))
    })
}

/// The picture in the size it has beside the pointer.
fn small(picture: &RenderImage, scale: f32) -> Option<RgbaImage> {
    let (wide, high) = (picture.size(0).width.0 as u32, picture.size(0).height.0 as u32);
    let mut picture = RgbaImage::from_raw(wide, high, picture.as_bytes(0)?.to_vec())?;
    picture.pixels_mut().for_each(|p| p.0.swap(0, 2));
    let k = SIDE * scale / picture.width().max(picture.height()) as f32;
    let side = |v: u32| ((v as f32 * k.min(1.0)).round() as u32).max(1);
    Some(image::imageops::thumbnail(&picture, side(picture.width()), side(picture.height())))
}

/// As the desktop gets it. It puts the corner at the pointer, so there is clear space before the picture.
fn beside(picture: &RgbaImage, scale: f32) -> Option<FileDragPicture> {
    let away = (AWAY * scale) as u32;
    let mut whole = RgbaImage::new(picture.width() + away, picture.height() + away);
    image::imageops::replace(&mut whole, picture, away.into(), away.into());
    whole.pixels_mut().for_each(|p| p.0.swap(0, 2));
    let (w, h) = whole.dimensions();
    let shown = size(px(w as f32 / scale), px(h as f32 / scale));
    Some(FileDragPicture { image: Arc::new(BgraImage::from_bgra(w, h, whole.into_raw()).ok()?), size: shown })
}

/// What is beside the pointer while the file is still over Sharecrab: its picture, else its name.
struct Dragged {
    name: SharedString,
    picture: Option<(f32, Arc<RenderImage>)>,
    /// Where the pointer took it, from its corner. GPUI keeps that distance.
    grabbed: Point<Pixels>,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = pal();
        let at = self.grabbed + point(px(AWAY), px(AWAY));
        let name = || div().px(px(SPACE_M)).py(px(SPACE_S)).rounded(px(ROUND_SMALL)).bg(p.tile).text_color(p.text).child(text(self.name.clone()));
        div().pl(at.x).pt(at.y).map(|d| match &self.picture {
            Some((wide, picture)) => d.child(img(picture.clone()).w(px(*wide))),
            None => d.child(name()),
        })
    }
}
