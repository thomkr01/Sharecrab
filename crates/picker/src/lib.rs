//! The area picker: the frozen screens, dimmed, and the person drags an area
//! or clicks a window. See README.md for its parts.

pub mod desk;
pub mod look;
pub mod picking;
pub mod scene;

mod draw;
mod open;
mod stay;

use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::Result;
use gpui::{AppContext as _, AsyncApp, ImageFrame, RenderImage};
use image::RgbaImage;
use sharecrab_linux::{Can, Picture, Place, Screen, around};

use desk::Area;
use draw::Shared;
use open::Panes;
use stay::Open;
pub use open::{display_of, feel_pointer, on_x11};
pub use stay::{Corner, Staying};
use picking::{End, Picking};

/// What the person chose.
pub struct Picked {
    pub area: Area,
    pub image: RgbaImage,
    /// Where the pointer was. Wayland tells that only here.
    pub pointer: Option<Pointed>,
    /// The turn of the wheel that ended the drag, if one did: above 0 is up.
    pub turned: Option<i32>,
    /// The window that a click took, counted among those that were given.
    pub clicked: Option<usize>,
    /// The person wants to draw on the area.
    pub draws: bool,
    /// The windows for that, still over the screens. `image` is all that they show then, not only the
    /// area. None: the area goes over more screens than one window shows.
    pub stays: Option<Staying>,
}

/// An area of the screens as they go on. There is no picture yet.
pub struct Live {
    pub area: Area,
    pub pointer: Option<Pointed>,
    pub turned: Option<i32>,
    pub clicked: Option<usize>,
}

/// How a picker looks.
#[derive(Clone)]
pub struct Look {
    /// The colour of the frame.
    pub accent: u32,
    /// The font of all its texts.
    pub font: &'static str,
    pub help: Help,
}

/// What the person can do, in parts.
#[derive(Clone, Default)]
pub struct Help {
    pub taking: Vec<&'static str>,
    /// The same while the area will be drawn on.
    pub drawing: Vec<&'static str>,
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
pub fn windows() -> Vec<Place> {
    if around::can() != Can::Yes {
        return Vec::new();
    }
    around::places().unwrap_or_else(|error| {
        log::warn!("the picker cannot offer windows: {error:#}");
        Vec::new()
    })
}

/// Shows the pictures of all screens and waits until the person has chosen.
/// `None` if they called it off. With `wheel`, turning the wheel during a drag
/// takes the area. `draws` offers to draw on the area, and says whether that is on at first.
pub async fn pick(
    pictures: Vec<Picture>,
    windows: Vec<Place>,
    wheel: bool,
    draws: Option<bool>,
    look: Look,
    cx: &mut AsyncApp,
) -> Result<Option<Picked>> {
    choose(
        pictures,
        move |screens| {
            Picking::new(screens, windows)
                .with_wheel(wheel)
                .with_drawing(draws)
        },
        look,
        cx,
    )
    .await
}

/// The same pictures, to take the colour of one pixel from: red, green and blue.
pub async fn pick_colour(
    pictures: Vec<Picture>,
    look: Look,
    cx: &mut AsyncApp,
) -> Result<Option<[u8; 3]>> {
    let picked = choose(pictures, Picking::one_pixel, look, cx).await?;
    Ok(picked.and_then(|picked| {
        let pixel = picked.image.pixels().next()?;
        Some([pixel[0], pixel[1], pixel[2]])
    }))
}

/// An area of the screens as they go on, under a see-through layer. There is no picture yet: take it
/// once this is over.
pub async fn pick_live(
    mut screens: Vec<Screen>,
    windows: Vec<Place>,
    wheel: bool,
    look: Look,
    cx: &mut AsyncApp,
) -> Result<Option<Live>> {
    let kept = keep_apart(&mut screens, |screen| screen.place, cx);
    let picking = Picking::new(screens, windows).with_wheel(wheel);
    let Some((chosen, open)) = ask(picking, Vec::new(), look, cx).await? else {
        return Ok(None);
    };
    open.close(cx);
    Ok(Some(Live {
        area: of_all(chosen.area, &kept),
        ..chosen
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

/// On X11 one window shows all screens, and one that shows the same as another would lie over it.
/// Which ones are left.
fn keep_apart<T>(screens: &mut Vec<T>, place: impl Fn(&T) -> Place, cx: &AsyncApp) -> Vec<usize> {
    if !cx.update(|cx| open::on_x11(cx)) {
        return (0..screens.len()).collect();
    }
    let places: Vec<_> = screens.iter().map(place).collect();
    let apart = desk::apart(&places);
    let mut index = 0..places.len();
    screens.retain(|_| index.next().is_some_and(|index| apart.contains(&index)));
    apart
}

/// The same area, its screen counted among all that the caller gave.
fn of_all(area: Area, kept: &[usize]) -> Area {
    Area {
        screen: kept[area.screen],
        ..area
    }
}

async fn choose(
    mut pictures: Vec<Picture>,
    picking: impl FnOnce(Vec<Screen>) -> Picking,
    look: Look,
    cx: &mut AsyncApp,
) -> Result<Option<Picked>> {
    let kept = keep_apart(&mut pictures, |picture| picture.screen.place, cx);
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
    let desk = desk::Desk::new(screens.clone());
    let chosen = ask(picking(screens), frames.clone(), look, cx).await?;
    let Some((chosen, open)) = chosen else {
        return Ok(None);
    };
    let Live {
        area,
        pointer,
        turned,
        clicked,
    } = chosen;
    let draws = open.draws(cx);
    let (cut, stays) = match open.stay(area, draws, cx) {
        Some((all, staying)) => (all, Some(staying)),
        None => (area, None),
    };
    // Unless they stay, the windows are gone, so the person does not wait for this.
    let image = background
        .spawn(async move {
            let frames: Vec<_> = frames
                .iter()
                .map(|frame| frame.as_bytes(0).unwrap_or_default())
                .collect();
            desk.cut(cut, &frames)
        })
        .await;
    Ok(Some(Picked {
        area: of_all(area, &kept),
        image,
        pointer,
        turned,
        clicked,
        draws,
        stays,
    }))
}

/// Shows the frames, or without any the screens as they go on, and waits for the person.
async fn ask(
    picking: Picking,
    frames: Vec<Arc<RenderImage>>,
    look: Look,
    cx: &mut AsyncApp,
) -> Result<Option<(Live, Open)>> {
    anyhow::ensure!(
        !picking.desk.screens().is_empty(),
        "there is no screen to pick from"
    );
    let (ended, end) = async_channel::bounded(1);
    *CALL_OFF.lock().unwrap_or_else(PoisonError::into_inner) = Some(ended.clone());
    let shared = cx.new(|_| Shared {
        picking,
        frames: frames.clone(),
        accent: look.accent,
        font: look.font,
        help: look.help,
        stays: false,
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
    let open = Open {
        shared: shared.clone(),
        panes,
    };
    let End::Chosen(area) = end else {
        open.close(cx);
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
    let (turned, clicked) = shared.read_with(cx, |shared, _| {
        (shared.picking.turned(), shared.picking.clicked())
    });
    let live = Live {
        area,
        pointer,
        turned,
        clicked,
    };
    Ok(Some((live, open)))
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
