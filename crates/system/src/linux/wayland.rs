//! Where the screens are on a Wayland desktop. A program may always ask that.

use anyhow::{Context, Result};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_output, wl_registry},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};

use crate::{Place, Screen};

/// A screen, and what the compositor knows it by.
pub struct Output {
    pub screen: Screen,
    pub output: wl_output::WlOutput,
    pub transform: wl_output::Transform,
}

pub fn screens() -> Result<Vec<Screen>> {
    let outputs = outputs(&Connection::connect_to_env()?)?;
    Ok(outputs.into_iter().map(|output| output.screen).collect())
}

#[derive(Default)]
struct Found(Vec<Told>);

struct Told {
    output: wl_output::WlOutput,
    transform: wl_output::Transform,
    name: String,
    position: (i32, i32),
    size: (i32, i32),
    pixels: (i32, i32),
}

pub fn outputs(connection: &Connection) -> Result<Vec<Output>> {
    let (globals, mut queue) = registry_queue_init::<Found>(connection)?;
    let handle = queue.handle();
    let places: zxdg_output_manager_v1::ZxdgOutputManagerV1 = globals
        .bind(&handle, 2..=3, ())
        .context("the desktop does not tell where its screens are")?;
    let mut found = Found::default();
    for global in globals.contents().clone_list() {
        if global.interface == wl_output::WlOutput::interface().name {
            let index = found.0.len();
            let version = global.version.min(4);
            let output: wl_output::WlOutput =
                globals
                    .registry()
                    .bind(global.name, version, &handle, index);
            places.get_xdg_output(&output, &handle, index);
            found.0.push(Told {
                output,
                transform: wl_output::Transform::Normal,
                name: String::new(),
                position: (0, 0),
                size: (0, 0),
                pixels: (0, 0),
            });
        }
    }
    queue.roundtrip(&mut found)?;
    let on = found.0.into_iter().filter(|told| told.pixels.0 > 0);
    let mut outputs: Vec<_> = on.map(Told::output).collect();
    // Screens that show the same are one for the person.
    let mut seen = Vec::new();
    outputs.retain(|output| {
        let new = !seen.contains(&output.screen.place);
        seen.push(output.screen.place);
        new
    });
    Ok(outputs)
}

impl Told {
    fn output(self) -> Output {
        use wl_output::Transform;
        let (mut across, mut down) = self.pixels;
        let on_its_side = matches!(
            self.transform,
            Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270
        );
        if on_its_side {
            (across, down) = (down, across);
        }
        Output {
            output: self.output,
            transform: self.transform,
            screen: Screen {
                name: self.name,
                place: Place {
                    x: self.position.0,
                    y: self.position.1,
                    width: self.size.0 as u32,
                    height: self.size.1 as u32,
                },
                pixels: (across as u32, down as u32),
            },
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for Found {
    fn event(
        found: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let output = &mut found.0[*index];
        match event {
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                ..
            } if flags.contains(wl_output::Mode::Current) => {
                output.pixels = (width, height);
            }
            wl_output::Event::Geometry {
                transform: WEnum::Value(transform),
                ..
            } => output.transform = transform,
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for Found {
    fn event(
        found: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let output = &mut found.0[*index];
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => output.position = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => output.size = (width, height),
            zxdg_output_v1::Event::Name { name } => output.name = name,
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Found {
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

delegate_noop!(Found: zxdg_output_manager_v1::ZxdgOutputManagerV1);
