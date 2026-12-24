//! Pictures of the screens. On Wayland there are three ways. A compositor that
//! hands out copies of its screens is the quickest. Else the portal has two ways.
//! Screen sharing comes first: after the first question there is none, and each
//! screen comes in its own pixels. The other, one picture of the whole desktop,
//! is for the desktops that share only one screen at a time. There GNOME would
//! flash, and screens with different scales lose sharpness.

use std::{collections::HashMap, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use ashpd::{
    Error,
    desktop::{
        ResponseError,
        screenshot::{ScreenshotOptions, ScreenshotProxy},
    },
    zbus,
};
use futures_lite::future::block_on;
use image::{RgbaImage, imageops};

use super::{NO_DESKTOP, Session, cast, copy, portal, session, wayland, x11};
use crate::{Can, NoPicture, Picture, Place, Screen};

pub fn can() -> Can {
    match session() {
        Some(Session::X11) => {
            if x11::can() {
                Can::Yes
            } else {
                Can::No
            }
        }
        // Without a name the desktop keeps one answer for all nameless programs
        // together. It works, so this doesn't ask for an installed program.
        Some(Session::Wayland) => {
            if copy::can() || block_on(portal::has("Screenshot")) {
                Can::Yes
            } else {
                Can::No
            }
        }
        None => Can::No,
    }
}

pub fn list() -> Result<Vec<Screen>> {
    match session().context(NO_DESKTOP)? {
        Session::X11 => x11::screens(),
        Session::Wayland => wayland::screens(),
    }
}

/// The main screen, as the person chose it. Where the desktop does not tell, the one at its corner.
pub fn main() -> Result<Screen> {
    let screens = list()?;
    let names = match session().context(NO_DESKTOP)? {
        Session::X11 => x11::main_screen().map(Vec::from_iter),
        Session::Wayland => match wayland::order() {
            Ok(order) if order.is_empty() => Ok(block_on(gnome_main())),
            order => order,
        },
    };
    let names = names.unwrap_or_else(|error| {
        log::warn!("the main screen is unknown: {error:#}");
        Vec::new()
    });
    choose(screens, &names).context("no screen is on")
}

/// The first of `names` that is there, else the screen at the corner, else any.
fn choose(mut screens: Vec<Screen>, names: &[String]) -> Option<Screen> {
    let named = |name: &String| screens.iter().position(|screen| screen.name == *name);
    let corner = |screen: &Screen| (screen.place.x, screen.place.y) == (0, 0);
    let index = names.iter().find_map(named);
    let index = index.or_else(|| screens.iter().position(corner));
    (!screens.is_empty()).then(|| screens.swap_remove(index.unwrap_or(0)))
}

/// How long the desktop may take to answer.
const PATIENCE: Duration = Duration::from_secs(5);

/// The names of the main screen on GNOME, more than one when screens show the same.
/// Empty on other desktops.
async fn gnome_main() -> Vec<String> {
    const DISPLAYS: &str = "org.gnome.Mutter.DisplayConfig";
    let place = "/org/gnome/Mutter/DisplayConfig";
    type Name = (String, String, String, String);
    type Extra = HashMap<String, zbus::OwnedVariant>;
    type Mode = (String, i32, i32, f64, f64, Vec<f64>, Extra);
    type Shown = (i32, i32, f64, u32, bool, Vec<Name>, Extra);
    type State = (u32, Vec<(Name, Vec<Mode>, Extra)>, Vec<Shown>, Extra);
    let asked = async {
        let connection = zbus::connection::Builder::session().method_timeout(PATIENCE).build().await?;
        let displays = portal::running(&connection, (DISPLAYS, place, DISPLAYS)).await?;
        displays.call::<_, _, State>("GetCurrentState", &()).await
    };
    let Ok((_, _, shown, _)) = asked.await else {
        return Vec::new();
    };
    let main = shown.into_iter().find(|screen| screen.4);
    let names = main.map(|screen| screen.5).unwrap_or_default();
    names.into_iter().map(|name| name.0).collect()
}

/// Freezes all screens at one moment, without those that sleep. Can wait for the person: the desktop may
/// ask the first time. Fails with [`NoPicture`] when it isn't allowed. `pointer`: with the mouse pointer,
/// where [`super::film::can`] is `Yes`; the portal's picture of the whole desktop never has it.
pub fn picture(pointer: bool) -> Result<Vec<Picture>> {
    match session().context(NO_DESKTOP)? {
        Session::X11 => x11::picture(pointer),
        Session::Wayland => {
            match copy::picture(None, pointer) {
                Ok(Some(pictures)) => return Ok(pictures),
                Ok(None) => {}
                Err(error) => log::warn!("no copy from the compositor: {error:#}"),
            }
            let screens = wayland::screens()?;
            if cast::can() {
                match cast::picture(&screens, pointer) {
                    Err(error) if !error.is::<NoPicture>() => {
                        log::warn!("no picture through screen sharing: {error:#}");
                    }
                    pictures => return pictures,
                }
            }
            let whole = block_on(whole())?;
            // The question can have been open for long, so look at the screens again.
            cut(&whole, wayland::screens()?)
        }
    }
}

/// Whether [`part`] works here.
pub fn can_follow() -> Can {
    let can = match session() {
        Some(Session::X11) => x11::can(),
        Some(Session::Wayland) => copy::can(),
        None => false,
    };
    if can { Can::Yes } else { Can::No }
}

/// A part of one screen as it is now, counted in its pixels from its corner. It never asks the person,
/// and it is quick enough to follow a page that scrolls.
pub fn part(screen: &Screen, part: Place) -> Result<RgbaImage> {
    match session().context(NO_DESKTOP)? {
        Session::X11 => x11::part(part.beside(screen)),
        Session::Wayland => {
            let pictures = copy::picture(Some(&screen.name), false)?.context(NO_COPIES)?;
            let image = &pictures.first().context("this screen is gone")?.image;
            let (x, y) = (part.x.try_into()?, part.y.try_into()?);
            let whole = Place {
                x: 0,
                y: 0,
                width: image.width(),
                height: image.height(),
            };
            ensure!(part.is_in(&whole), "this is not a part of the screen");
            Ok(imageops::crop_imm(image, x, y, part.width, part.height).to_image())
        }
    }
}

const NO_COPIES: &str = "this desktop hands out no copies of its screens";

/// The whole desktop in one picture.
async fn whole() -> Result<RgbaImage> {
    let connection = portal::connect().await?;
    portal::unless_gone(&connection, ask(&connection)).await
}

async fn ask(connection: &zbus::Connection) -> Result<RgbaImage> {
    let portal = ScreenshotProxy::with_connection(connection.clone()).await?;
    let options = ScreenshotOptions::default().set_interactive(false);
    let answer = portal.screenshot(None, options).await?.response();
    let address = match answer {
        Ok(answer) => answer.uri().to_string(),
        Err(Error::Response(ResponseError::Cancelled)) => bail!(NoPicture::Refused),
        // The desktop gives no reason, so look at what it remembers.
        Err(Error::Response(ResponseError::Other)) => match portal::remembered(connection).await {
            Some(true) => bail!("the desktop failed to take a picture"),
            Some(false) => bail!(NoPicture::Refused),
            None => bail!(NoPicture::NeedsWindow),
        },
        Err(error) => return Err(error.into()),
    };
    let path = portal::path_of(&address)?;
    let picture = image::open(&path).with_context(|| format!("cannot read {}", path.display()));
    // The desktop made this file for us, in the person's folder for pictures.
    let _ = std::fs::remove_file(&path);
    Ok(picture?.into_rgba8())
}

/// Cuts the whole desktop into its screens. The desktop draws it with the
/// largest scale of all screens, so a screen with a smaller one comes out too
/// large and is brought back to its own pixels.
fn cut(whole: &RgbaImage, screens: Vec<Screen>) -> Result<Vec<Picture>> {
    let edge = |side: fn(&Place) -> i64| screens.iter().map(move |screen| side(&screen.place));
    let left = edge(|place| place.x.into())
        .min()
        .context("the desktop has no screen")?;
    let top = edge(|place| place.y.into()).min().unwrap_or_default();
    let right = edge(|place| i64::from(place.x) + i64::from(place.width))
        .max()
        .unwrap_or_default();
    let bottom = edge(|place| i64::from(place.y) + i64::from(place.height))
        .max()
        .unwrap_or_default();
    let scale = f64::from(whole.width()) / (right - left) as f64;
    let at = |units: i64| (units as f64 * scale).round() as u32;
    // Desktops round a scale such as 1.25 in their own ways.
    if at(bottom - top).abs_diff(whole.height()) > 4 {
        bail!("the picture of the desktop does not fit its screens");
    }
    screens
        .into_iter()
        .map(|screen| {
            let Place {
                x,
                y,
                width,
                height,
            } = screen.place;
            let (x, y) = (i64::from(x) - left, i64::from(y) - top);
            let (x0, y0) = (at(x), at(y));
            let (x1, y1) = (at(x + i64::from(width)), at(y + i64::from(height)));
            let (x1, y1) = (x1.min(whole.width()), y1.min(whole.height()));
            if x0 >= x1 || y0 >= y1 {
                bail!("the picture of the desktop does not fit its screens");
            }
            let mut image = imageops::crop_imm(whole, x0, y0, x1 - x0, y1 - y0).to_image();
            if image.dimensions() != screen.pixels {
                let (width, height) = screen.pixels;
                image = imageops::resize(&image, width, height, imageops::FilterType::CatmullRom);
            }
            Ok(Picture { screen, image })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn screen(x: i32, width: u32, height: u32, pixels: (u32, u32)) -> Screen {
        Screen {
            name: x.to_string(),
            place: Place {
                x,
                y: 0,
                width,
                height,
            },
            pixels,
        }
    }

    #[test]
    fn each_screen_gets_its_part_in_its_own_pixels() {
        // The left screen has a scale of 1 and starts left of zero, the right one 2.
        let screens = vec![screen(-4, 4, 4, (4, 4)), screen(0, 4, 4, (8, 8))];
        let (left, right) = (Rgba([9, 0, 0, 255]), Rgba([0, 9, 0, 255]));
        let whole = RgbaImage::from_fn(16, 8, |x, _| if x < 8 { left } else { right });
        let pictures = cut(&whole, screens).unwrap();
        assert_eq!(pictures[0].image, RgbaImage::from_pixel(4, 4, left));
        assert_eq!(pictures[1].image, RgbaImage::from_pixel(8, 8, right));
    }

    #[test]
    fn the_main_screen_is_the_named_one_else_the_one_at_the_corner() {
        let screens = [-4, 0, 4].map(|x| screen(x, 4, 4, (4, 4)));
        let chosen = |names: &[&str]| {
            let names: Vec<_> = names.iter().map(|name| name.to_string()).collect();
            choose(screens.to_vec(), &names).unwrap().name
        };
        assert_eq!(chosen(&["gone", "4", "-4"]), "4");
        assert_eq!(chosen(&["gone"]), "0");
        assert_eq!(choose(screens[..1].to_vec(), &[]).unwrap().name, "-4");
        assert_eq!(choose(Vec::new(), &[]), None);
    }

    #[test]
    fn a_picture_that_is_a_pixel_short_still_fits() {
        // 1706 units at a scale of 1.5 are 2559 pixels, the screen has 2560.
        let screens = vec![
            screen(0, 1706, 960, (2560, 1440)),
            screen(1706, 1920, 1080, (1920, 1080)),
        ];
        let pictures = cut(&RgbaImage::new(5439, 1619), screens).unwrap();
        assert_eq!(pictures[0].image.dimensions(), (2560, 1440));
        assert_eq!(pictures[1].image.dimensions(), (1920, 1080));
    }

    #[test]
    fn a_picture_of_other_screens_is_an_error() {
        assert!(
            cut(
                &RgbaImage::new(8, 1),
                vec![
                    screen(0, 4, 4, (8, 8)),
                    Screen {
                        place: Place {
                            x: 0,
                            y: 4,
                            width: 4,
                            height: 4
                        },
                        ..screen(0, 4, 4, (8, 8))
                    }
                ]
            )
            .is_err()
        );
        assert!(cut(&RgbaImage::new(8, 8), Vec::new()).is_err());
    }
}
