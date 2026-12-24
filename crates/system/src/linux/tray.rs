//! The icon in the tray.

use anyhow::Result;
use futures_lite::future::block_on;
use image::RgbaImage;
use ksni::{
    Icon, ToolTip, Tray,
    blocking::{Handle, TrayMethods},
    menu::{CheckmarkItem, StandardItem},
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
pub struct Shown<D: Does>(Handle<Entry<D>>);

/// What a line of the menu stands for.
pub trait Does: Clone + Send + 'static {}
impl<D: Clone + Send + 'static> Does for D {}

/// A line of the menu.
pub struct Line<D> {
    pub text: String,
    /// For a switch: whether it's on.
    pub on: Option<bool>,
    pub does: D,
}

/// The lines, in groups with a gap between them.
pub type Menu<D> = Vec<Vec<Line<D>>>;

impl<D: Does> Drop for Shown<D> {
    fn drop(&mut self) {
        self.0.shutdown().wait();
    }
}

impl<D: Does> Shown<D> {
    /// Another icon, tip or menu.
    pub fn renew(&self, icon: &RgbaImage, tip: &str, menu: Menu<D>) {
        self.0.update(|entry| {
            (entry.icon, entry.tip, entry.menu) = (pixels(icon), tip.into(), menu);
        });
    }
}

struct Entry<D> {
    icon: Icon,
    tip: String,
    menu: Menu<D>,
    chosen: Box<dyn Fn(Option<D>) + Send>,
}

/// `chosen` gets what a line stands for, and nothing for a click on the icon
/// itself.
pub fn show<D: Does>(
    icon: &RgbaImage,
    tip: &str,
    menu: Menu<D>,
    chosen: impl Fn(Option<D>) + Send + 'static,
) -> Result<Shown<D>> {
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

impl<D: Does> Tray for Entry<D> {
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
        (self.chosen)(None);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let line = |line: &Line<D>| {
            let (label, does) = (line.text.clone(), line.does.clone());
            let activate = Box::new(move |entry: &mut Self| (entry.chosen)(Some(does.clone())));
            match line.on {
                None => StandardItem {
                    label,
                    activate,
                    ..Default::default()
                }
                .into(),
                Some(checked) => CheckmarkItem {
                    label,
                    checked,
                    activate,
                    ..Default::default()
                }
                .into(),
            }
        };
        let mut lines = Vec::new();
        for group in &self.menu {
            if !lines.is_empty() {
                lines.push(ksni::MenuItem::Separator);
            }
            lines.extend(group.iter().map(line));
        }
        lines
    }
}
