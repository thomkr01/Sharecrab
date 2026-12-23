//! The icon in the tray.

use anyhow::Result;
use futures_lite::future::block_on;
use image::RgbaImage;
use ksni::{
    Icon, ToolTip, Tray,
    blocking::{Handle, TrayMethods},
    menu::StandardItem,
};

use super::session;
use crate::Can;

const WATCHER: &str = "org.kde.StatusNotifierWatcher";

/// Asks now, because the tray can be a part of the desktop that the person
/// switches on and off.
pub fn can() -> Can {
    let shown = async {
        let connection = ashpd::zbus::Connection::session().await?;
        let watcher =
            ashpd::zbus::Proxy::new(&connection, WATCHER, "/StatusNotifierWatcher", WATCHER)
                .await?;
        watcher
            .get_property::<bool>("IsStatusNotifierHostRegistered")
            .await
    };
    if session().is_some() && block_on(shown).unwrap_or(false) {
        Can::Yes
    } else {
        Can::No
    }
}

/// Shows the icon until this is dropped.
pub struct Shown(Handle<Entry>);

impl Drop for Shown {
    fn drop(&mut self) {
        self.0.shutdown().wait();
    }
}

impl Shown {
    /// Another icon, tip or menu.
    pub fn renew(&self, icon: &RgbaImage, tip: &str, menu: Vec<(String, String)>) {
        self.0.update(|entry| {
            (entry.icon, entry.tip, entry.menu) = (pixels(icon), tip.into(), menu);
        });
    }
}

struct Entry {
    icon: Icon,
    tip: String,
    menu: Vec<(String, String)>,
    chosen: Box<dyn Fn(&str) + Send>,
}

/// `menu` holds an action and its text for each line, and an empty text for a
/// line between groups. `chosen` gets the action, and `open` for a click on the
/// icon itself.
pub fn show(
    icon: &RgbaImage,
    tip: &str,
    menu: Vec<(String, String)>,
    chosen: impl Fn(&str) + Send + 'static,
) -> Result<Shown> {
    Ok(Shown(
        Entry {
            icon: pixels(icon),
            tip: tip.into(),
            menu,
            chosen: Box::new(chosen),
        }
        .spawn()?,
    ))
}

/// The tray wants the opacity first.
fn pixels(icon: &RgbaImage) -> Icon {
    let data = icon.pixels().flat_map(|pixel| {
        let [red, green, blue, alpha] = pixel.0;
        [alpha, red, green, blue]
    });
    Icon {
        width: icon.width() as i32,
        height: icon.height() as i32,
        data: data.collect(),
    }
}

impl Tray for Entry {
    fn id(&self) -> String {
        crate::APP_ID.into()
    }

    fn title(&self) -> String {
        "Sharecrab".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![self.icon.clone()]
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: self.tip.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _: i32, _: i32) {
        (self.chosen)("open");
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let line = |(action, text): &(String, String)| {
            if text.is_empty() {
                return ksni::MenuItem::Separator;
            }
            let action = action.clone();
            StandardItem {
                label: text.clone(),
                activate: Box::new(move |entry: &mut Self| (entry.chosen)(&action)),
                ..Default::default()
            }
            .into()
        };
        self.menu.iter().map(line).collect()
    }
}
