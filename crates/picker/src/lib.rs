//! The area picker: the frozen screens, dimmed, and the person drags an area
//! or clicks a window. See README.md for its parts.

pub mod desk;
pub mod look;
pub mod picking;
pub mod scene;

mod draw;
mod open;

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::Result;
use gpui::{AppContext as _, AsyncApp, ImageFrame, RenderImage};
use image::RgbaImage;
use sharecrab_linux::{Picture, Place, Screen, windows as system_windows};

use desk::Area;
use draw::Shared;
use open::Panes;
pub use open::{display_of, on_x11};
use picking::{End, Picking};

/// What the person chose.
pub struct Picked {
    pub area: Area,
    pub image: RgbaImage,
    /// Where the pointer was. Wayland tells that only here.
    pub pointer: Option<Pointed>,
    /// The turn of the wheel that ended the drag, if one did: above 0 is up.
    pub turned: Option<i32>,
}

/// A place on a screen.
pub struct Pointed {
    /// The screen's name.
    pub screen: String,
    /// How far across the screen and down it, from 0 to 1.
    pub at: (f32, f32),
}

/// The windows that a click can take, the front one first. Empty where the
/// desktop keeps their places to itself.
pub fn windows(cx: &AsyncApp) -> Vec<Place> {
    if !cx.update(|cx| open::on_x11(cx)) {
        return Vec::new();
    }
    system_windows::places().unwrap_or_else(|error| {
        log::warn!("the picker cannot offer windows: {error:#}");
        Vec::new()
    })
}

/// Shows the pictures of all screens and waits until the person has chosen.
/// `None` if they called it off. With `wheel`, turning the wheel during a drag
/// takes the area. `accent` is the colour of the frame.
pub async fn pick(
    pictures: Vec<Picture>,
    windows: Vec<Place>,
    wheel: bool,
    accent: u32,
    cx: &mut AsyncApp,
) -> Result<Option<Picked>> {
    choose(
        pictures,
        move |screens| Picking::new(screens, windows).with_wheel(wheel),
        accent,
        cx,
    )
    .await
}

/// The same pictures, to take the colour of one pixel from: red, green and blue.
pub async fn pick_colour(
    pictures: Vec<Picture>,
    accent: u32,
    cx: &mut AsyncApp,
) -> Result<Option<[u8; 3]>> {
    let picked = choose(pictures, Picking::one_pixel, accent, cx).await?;
    Ok(picked.and_then(|picked| {
        let pixel = picked.image.pixels().next()?;
        Some([pixel[0], pixel[1], pixel[2]])
    }))
}

/// Ends the picker that is open, as the person's Esc does.
static CALL_OFF: Mutex<Option<async_channel::Sender<End>>> = Mutex::new(None);

/// Calls off the pick that is going on, if there is one. From any thread.
pub fn call_off() {
    let open = CALL_OFF.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(ended) = open.as_ref() {
        let _ = ended.try_send(End::Cancelled);
    }
}

async fn choose(
    mut pictures: Vec<Picture>,
    picking: impl FnOnce(Vec<Screen>) -> Picking,
    accent: u32,
    cx: &mut AsyncApp,
) -> Result<Option<Picked>> {
    anyhow::ensure!(!pictures.is_empty(), "there is no picture to pick from");
    if cx.update(|cx| open::on_x11(cx)) {
        // There one window shows them all, and one would lie over the other.
        let places: Vec<_> = pictures
            .iter()
            .map(|picture| picture.screen.place)
            .collect();
        let apart = desk::apart(&places);
        let mut index = 0..places.len();
        pictures.retain(|_| index.next().is_some_and(|index| apart.contains(&index)));
    }
    let background = cx.background_executor().clone();
    let (screens, frames) = background
        .spawn(async move {
            let frames = pictures.into_iter().map(|picture| {
                let frame = frame(picture.image)?;
                Ok((picture.screen, frame))
            });
            frames.collect::<Result<(Vec<_>, Vec<_>)>>()
        })
        .await?;
    let (ended, end) = async_channel::bounded(1);
    *CALL_OFF.lock().unwrap_or_else(PoisonError::into_inner) = Some(ended.clone());
    let shared = cx.new(|_| Shared {
        picking: picking(screens),
        frames: frames.clone(),
        accent,
    });
    let ends = cx.update(|cx| {
        cx.observe(&shared, move |shared, cx| {
            if let Some(end) = shared.read(cx).picking.end() {
                let _ = ended.try_send(end);
            }
        })
    });
    let panes = Panes::open(&shared, cx).await?;
    let end = end.recv().await?;
    drop(ends);
    cx.update(|cx| {
        for frame in &frames {
            cx.drop_image(frame.clone(), None);
        }
    });
    panes.close(cx);
    let End::Chosen(area) = end else {
        return Ok(None);
    };
    let pointer = shared.read_with(cx, |shared, _| {
        let spot = shared.picking.mouse()?;
        let screen = shared.picking.desk.screens().get(spot.screen)?;
        let (width, height) = screen.pixels;
        let at = (spot.x as f32 / width as f32, spot.y as f32 / height as f32);
        Some(Pointed {
            screen: screen.name.clone(),
            at,
        })
    });
    // The windows are gone, so the person does not wait for this.
    let (screens, turned) = shared.read_with(cx, |shared, _| {
        let picking = &shared.picking;
        (picking.desk.screens().to_vec(), picking.turned())
    });
    let desk = desk::Desk::new(screens);
    let image = background
        .spawn(async move {
            let frames: Vec<_> = frames
                .iter()
                .map(|frame| frame.as_bytes(0).unwrap_or_default())
                .collect();
            desk.cut(area, &frames)
        })
        .await;
    Ok(Some(Picked {
        area,
        image,
        pointer,
        turned,
    }))
}

/// GPUI draws pixels in the order blue, green, red. The picture is turned in
/// its own memory and not copied.
fn frame(image: RgbaImage) -> Result<Arc<RenderImage>> {
    let (width, height) = image.dimensions();
    let mut pixels = image.into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let frame = ImageFrame::from_bgra(width, height, pixels, Duration::ZERO)?;
    Ok(Arc::new(RenderImage::from_frames([frame])))
}
