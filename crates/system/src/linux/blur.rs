//! Whether the desktop can blur what is behind a window. Only some Wayland compositors do.

use std::sync::OnceLock;

use anyhow::Result;
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1::{
    self, Capability, ExtBackgroundEffectManagerV1,
};
use wayland_protocols_plasma::blur::client::org_kde_kwin_blur_manager::OrgKdeKwinBlurManager;

use super::{Session, session, wayland};
use crate::Can;

/// Asked only once.
pub fn can() -> Can {
    static CAN: OnceLock<Can> = OnceLock::new();
    *CAN.get_or_init(|| {
        let blurs = session() == Some(Session::Wayland)
            && (wayland::has(&[OrgKdeKwinBlurManager::interface().name])
                || blurs().unwrap_or_default());
        if blurs { Can::Yes } else { Can::No }
    })
}

/// A compositor can have the manager and still tell that it blurs nothing, as without a graphics card.
fn blurs() -> Result<bool> {
    let (globals, mut queue) = registry_queue_init::<Told>(&Connection::connect_to_env()?)?;
    let _manager: ExtBackgroundEffectManagerV1 = globals.bind(&queue.handle(), 1..=1, ())?;
    let mut told = Told::default();
    queue.roundtrip(&mut told)?;
    Ok(told.blur)
}

#[derive(Default)]
struct Told {
    blur: bool,
}

impl Dispatch<ExtBackgroundEffectManagerV1, ()> for Told {
    fn event(
        told: &mut Self,
        _: &ExtBackgroundEffectManagerV1,
        event: ext_background_effect_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_background_effect_manager_v1::Event::Capabilities { flags } = event {
            told.blur = matches!(flags, WEnum::Value(flags) if flags.contains(Capability::Blur));
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Told {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
