//! Messages on the desktop. The desktop decides their look and place.

use anyhow::Result;
use futures_lite::future::block_on;
use image::{RgbaImage, imageops};
use notify_rust::{Hint, Image, Notification, Timeout};

use ashpd::zbus;

use super::{portal, session};
use crate::Can;

/// Large enough for every desktop, and small enough to send quickly.
const PICTURE: u32 = 512;

pub fn can() -> Can {
    let server = portal::offered("org.freedesktop.Notifications");
    if session().is_some() && block_on(server) {
        Can::Yes
    } else {
        Can::No
    }
}

/// Shows a message. Do not call it on the thread that draws: a desktop can
/// take long to start its message part. `clicked` is called when the person clicks it, on a thread
/// of its own. Not every desktop reports a click.
pub fn show(
    title: &str,
    text: &str,
    picture: Option<&RgbaImage>,
    clicked: impl FnOnce() + Send + 'static,
) -> Result<()> {
    let mut notice = notice(title, text);
    notice
        // The name `default` is the click on the message itself.
        .action("default", "Open");
    if let Some(picture) = picture {
        // notify-rust 4.19 asks the desktop for this on first use, from
        // inside its own waiting, and panics there. So it is asked here.
        let _ = *notify_rust::SPEC_VERSION;
        let small = fit(picture);
        let (width, height) = small.dimensions();
        notice.image_data(Image::from_rgba(
            width as i32,
            height as i32,
            small.into_raw(),
        )?);
    }
    let shown = notice.show()?;
    std::thread::Builder::new()
        .name("notice".into())
        .spawn(move || {
            shown.wait_for_action(|action| {
                if action == "default" {
                    clicked();
                }
            });
        })?;
    Ok(())
}

/// A message with buttons, which stays until it is answered or this is dropped.
pub struct Offer {
    id: u32,
}

/// Shows such a message. `pressed` is told which of the buttons it was, on a thread of its own. A click
/// on the message itself is the first one. As with [`show`], do not call it on the thread that draws.
pub fn offer(
    title: &str,
    text: &str,
    buttons: &[&str],
    pressed: impl FnOnce(usize) + Send + 'static,
) -> Result<Offer> {
    let mut message = notice(title, text);
    message.timeout(Timeout::Never);
    if let Some(first) = buttons.first() {
        message.action("default", first);
    }
    for (index, button) in buttons.iter().enumerate() {
        message.action(&index.to_string(), button);
    }
    let shown = message.show()?;
    let id = shown.id();
    std::thread::Builder::new()
        .name("notice".into())
        .spawn(move || {
            shown.wait_for_action(|action| {
                if action == "default" {
                    pressed(0);
                } else if let Ok(index) = action.parse() {
                    pressed(index);
                }
            });
        })?;
    Ok(Offer { id })
}

impl Drop for Offer {
    fn drop(&mut self) {
        let close = async {
            let connection = zbus::Connection::session().await?;
            let name = "org.freedesktop.Notifications";
            let path = "/org/freedesktop/Notifications";
            connection
                .call_method(Some(name), path, Some(name), "CloseNotification", &self.id)
                .await
        };
        if let Err(error) = block_on(close) {
            // An answered one is gone already.
            log::debug!("the message stays: {error}");
        }
    }
}

fn notice(title: &str, text: &str) -> Notification {
    let mut notice = Notification::new();
    notice
        .appname("Sharecrab")
        .icon(crate::APP_ID)
        .summary(title)
        // Many desktops read the text as markup.
        .body(&plain(text))
        .hint(Hint::DesktopEntry(crate::APP_ID.into()));
    notice
}

fn plain(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn fit(picture: &RgbaImage) -> RgbaImage {
    let (width, height) = picture.dimensions();
    let longest = width.max(height);
    if longest <= PICTURE {
        return picture.clone();
    }
    let side = |side: u32| (side * PICTURE / longest).max(1);
    imageops::thumbnail(picture, side(width), side(height))
}

#[cfg(test)]
mod tests {
    use super::{fit, plain};

    #[test]
    fn a_long_picture_keeps_its_shape_and_markup_stays_text() {
        let picture = image::RgbaImage::new(4000, 10);
        assert_eq!(fit(&picture).dimensions(), (512, 1));
        assert_eq!(plain("a<b> & c"), "a&lt;b&gt; &amp; c");
    }
}
