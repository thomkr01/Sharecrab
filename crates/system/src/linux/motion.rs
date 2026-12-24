//! Whether the person wants to see things move on the desktop.

use std::{collections::HashMap, time::Duration};

use ashpd::zbus::{self, OwnedVariant};
use async_io::Timer;
use futures_lite::future;

use super::portal;

/// The first window waits for the answer, so a desktop that has to start its
/// portal for it gets no more time than this.
const PATIENCE: Duration = Duration::from_millis(300);

const GNOME: &str = "org.gnome.desktop.interface";
const KDE: &str = "org.kde.kdeglobals.KDE";
const ALL: &str = "org.freedesktop.appearance";

type Settings = HashMap<String, HashMap<String, OwnedVariant>>;

/// `true` where the desktop doesn't say.
pub fn wanted() -> bool {
    let slow = async {
        Timer::after(PATIENCE).await;
        None
    };
    let asked = async { settings().await.ok() };
    future::block_on(future::or(asked, slow)).is_none_or(|settings| allowed(&settings))
}

async fn settings() -> zbus::Result<Settings> {
    let connection = zbus::Connection::session().await?;
    let portal = zbus::Proxy::new(
        &connection,
        portal::DESKTOP,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .await?;
    portal.call("ReadAll", &(vec![GNOME, KDE, ALL],)).await
}

fn allowed(settings: &Settings) -> bool {
    let value = |part: &str, name: &str| settings.get(part)?.get(name);
    let gnome = value(GNOME, "enable-animations").and_then(|on| bool::try_from(on).ok());
    // How long animations take, as a part of the usual time. KDE gives it as text.
    let kde = value(KDE, "AnimationDurationFactor")
        .and_then(|part| <&str>::try_from(part).ok()?.parse::<f64>().ok());
    let less = value(ALL, "reduced-motion").and_then(|less| u32::try_from(less).ok());
    gnome != Some(false) && kde != Some(0.0) && less != Some(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ashpd::zbus::Variant as Value;

    #[test]
    fn each_desktop_can_say_no() {
        let says = |part: &str, name: &str, value: Value| {
            let value = OwnedVariant::try_from(value).unwrap();
            allowed(&HashMap::from([(
                part.into(),
                HashMap::from([(name.into(), value)]),
            )]))
        };
        assert!(allowed(&HashMap::new()));
        assert!(!says(GNOME, "enable-animations", false.into()));
        assert!(says(GNOME, "enable-animations", true.into()));
        assert!(!says(KDE, "AnimationDurationFactor", "0".into()));
        assert!(says(KDE, "AnimationDurationFactor", "0.5".into()));
        assert!(!says(ALL, "reduced-motion", 1u32.into()));
        assert!(says(ALL, "reduced-motion", 0u32.into()));
    }
}
