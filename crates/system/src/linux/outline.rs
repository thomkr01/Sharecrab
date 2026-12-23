//! A thin frame around a part of the screen, above everything. Clicks and the wheel go through it to
//! what is under it. It lies outside of that part, so it is not in a picture of it.

use std::{
    os::fd::AsFd,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{MemfdFlags, memfd_create};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_region::WlRegion,
        wl_registry,
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
        wl_subcompositor::WlSubcompositor,
        wl_subsurface::WlSubsurface,
        wl_surface::{self, WlSurface},
    },
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1 as Layers},
    zwlr_layer_surface_v1::{self as layer, Anchor, ZwlrLayerSurfaceV1 as LayerSurface},
};
use x11rb::{
    connection::Connection as _,
    protocol::{
        shape::{self, ConnectionExt as _},
        xproto::{
            ClipOrdering, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux,
            StackMode, Window, WindowClass,
        },
    },
    rust_connection::RustConnection,
};

use super::{wayland, windows, x11};
use crate::{Above, Can, Place, Screen};

/// The outermost line of the frame.
const LINE: i32 = 1;
/// How long the compositor may take to give the frame its place.
const LONGEST_WAIT: Duration = Duration::from_secs(1);

pub fn can() -> Can {
    let can = match windows::above() {
        Some(Above::X11) => x11::connect().is_ok_and(|(connection, _)| shapes(&connection).is_ok()),
        Some(Above::Layer) => wayland::has(&[WpViewporter::interface().name]),
        None => false,
    };
    if can { Can::Yes } else { Can::No }
}

fn shapes(connection: &RustConnection) -> Result<()> {
    connection.shape_query_version()?.reply()?;
    Ok(())
}

/// The frame, until this is dropped.
pub struct Outline {
    screen: Screen,
    /// How thick the frame is inside its line.
    rest: i32,
    way: Way,
}

enum Way {
    /// The four sides of the line, and of the rest.
    X11(Box<RustConnection>, [[Window; 4]; 2]),
    Wayland(Box<Layered>),
}

impl Outline {
    /// For parts of this screen, which is one of `windows::screens()` where windows above all others
    /// belong to an X server. The colours are 0xRRGGBB: the outermost line, and the rest.
    pub fn new(screen: Screen, [line, rest]: [u32; 2], thick: i32) -> Result<Self> {
        ensure!(thick > LINE, "the frame is too thin");
        let way = match windows::above().context("no window can lie above all others here")? {
            Above::X11 => {
                let (connection, root) = x11::connect()?;
                shapes(&connection)?;
                // In a depth with transparency: the desktop can draw a shadow around other windows,
                // over the part.
                let clear = root.allowed_depths.iter().find(|depth| depth.depth == 32);
                let (depth, visual) = clear
                    .and_then(|depth| Some((32, depth.visuals.first()?.visual_id)))
                    .unwrap_or((root.root_depth, root.root_visual));
                let colours = connection.generate_id()?;
                connection
                    .create_colormap(ColormapAlloc::NONE, colours, root.root, visual)?
                    .check()?;
                let side = |colour| -> Result<Window> {
                    let window = connection.generate_id()?;
                    // X11 draws the colour by itself. (Not a border: GNOME puts a window with one
                    // at the wrong place.)
                    let look = CreateWindowAux::new()
                        .override_redirect(1)
                        .background_pixel(0xff00_0000 | colour)
                        .border_pixel(0)
                        .colormap(colours);
                    let class = WindowClass::INPUT_OUTPUT;
                    connection
                        .create_window(
                            depth, window, root.root, 0, 0, 1, 1, 0, class, visual, &look,
                        )?
                        .check()?;
                    let (set, order) = (shape::SO::SET, ClipOrdering::UNSORTED);
                    connection
                        .shape_rectangles(set, shape::SK::INPUT, order, window, 0, 0, &[])?
                        .check()?;
                    Ok(window)
                };
                let four = |colour| -> Result<[Window; 4]> {
                    Ok([side(colour)?, side(colour)?, side(colour)?, side(colour)?])
                };
                let sides = [four(line)?, four(rest)?];
                Way::X11(Box::new(connection), sides)
            }
            Above::Layer => Way::Wayland(Box::new(Layered::new(&screen, [line, rest])?)),
        };
        Ok(Self {
            screen,
            rest: thick - LINE,
            way,
        })
    }

    /// Puts the frame around this part of the screen, counted in its pixels from its corner.
    pub fn show(&mut self, part: Place) -> Result<()> {
        ensure!(part.width > 0 && part.height > 0, "there is nothing in it");
        match &mut self.way {
            Way::X11(connection, windows) => {
                show_on_x11(connection, windows, part.beside(&self.screen), self.rest)
            }
            Way::Wayland(layered) => layered.show(units(part, self.screen.scale()), self.rest),
        }
    }
}

/// Each side is a window of its own. One window with a hole would be simpler, but GNOME can move it
/// before it knows the new hole, and then the frame is over the part.
fn show_on_x11(
    connection: &RustConnection,
    [line, rest_of_it]: &[[Window; 4]; 2],
    part: Place,
    rest: i32,
) -> Result<()> {
    let inner = wider(part, rest);
    let places = sides(wider(inner, LINE), inner)
        .into_iter()
        .chain(sides(inner, part));
    // All at once: nobody sees or copies the screen between them.
    connection.grab_server()?;
    for (window, place) in line.iter().chain(rest_of_it).zip(places) {
        let place = ConfigureWindowAux::new()
            .x(place.x)
            .y(place.y)
            .width(place.width)
            .height(place.height)
            .stack_mode(StackMode::ABOVE);
        connection.configure_window(*window, &place)?;
        connection.map_window(*window)?;
    }
    connection.ungrab_server()?.check()?;
    Ok(())
}

/// A layer over the screen that shows nothing itself, with the eight parts of the frame on it.
struct Layered {
    queue: EventQueue<Told>,
    told: Told,
    surface: WlSurface,
    parts: Vec<(WlSurface, WlSubsurface, WpViewport)>,
}

#[derive(Default)]
struct Told {
    /// The size of the layer, once the compositor has said it.
    size: Option<(u32, u32)>,
    viewport: Option<(WlSurface, WpViewport)>,
    closed: bool,
}

impl Layered {
    fn new(screen: &Screen, colours: [u32; 2]) -> Result<Self> {
        let connection = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<Told>(&connection)?;
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ())?;
        let subcompositor: WlSubcompositor = globals.bind(&handle, 1..=1, ())?;
        let viewports: WpViewporter = globals.bind(&handle, 1..=1, ())?;
        let layers: Layers = globals.bind(&handle, 1..=4, ())?;
        let output = wayland::outputs(&connection)?
            .into_iter()
            .find(|output| output.screen.name == screen.name)
            .context("this screen is gone")?
            .output;
        // One pixel of each colour. The compositor makes them as large as they are needed.
        let opaque = |colour| 0xff00_0000 | colour;
        let [clear, line, rest] = dots(
            &globals.bind(&handle, 1..=1, ())?,
            [0, opaque(colours[0]), opaque(colours[1])],
            &handle,
        )?;

        let surface = compositor.create_surface(&handle, ());
        let nowhere = compositor.create_region(&handle, ());
        surface.set_input_region(Some(&nowhere));
        let layer = layers.get_layer_surface(
            &surface,
            Some(&output),
            Layer::Overlay,
            "sharecrab-outline".into(),
            &handle,
            (),
        );
        layer.set_anchor(Anchor::all());
        layer.set_exclusive_zone(-1);
        surface.commit();
        let mut told = Told::default();
        let end = Instant::now() + LONGEST_WAIT;
        while told.size.is_none() {
            ensure!(
                wayland::wait(&mut queue, &mut told, end)? && !told.closed,
                "the desktop gave the frame no place"
            );
        }
        let viewport = viewports.get_viewport(&surface, &handle, ());
        surface.attach(Some(&clear), 0, 0);
        told.viewport = Some((surface.clone(), viewport));
        told.cover();

        let parts = (0..8).map(|index| {
            let part = compositor.create_surface(&handle, ());
            part.set_input_region(Some(&nowhere));
            let on = subcompositor.get_subsurface(&part, &surface, &handle, ());
            let viewport = viewports.get_viewport(&part, &handle, ());
            part.attach(Some(if index < 4 { &line } else { &rest }), 0, 0);
            (part, on, viewport)
        });
        Ok(Self {
            parts: parts.collect(),
            surface,
            queue,
            told,
        })
    }

    /// Around a part of the screen that is counted in units.
    fn show(&mut self, part: Place, rest: i32) -> Result<()> {
        while wayland::wait(&mut self.queue, &mut self.told, Instant::now())? {}
        if self.told.closed {
            bail!("the screen of the frame is gone");
        }
        let inner = wider(part, rest);
        let line = sides(wider(inner, LINE), inner);
        let places = line.into_iter().chain(sides(inner, part));
        for ((surface, on, viewport), place) in self.parts.iter().zip(places) {
            on.set_position(place.x, place.y);
            viewport.set_destination(place.width as i32, place.height as i32);
            surface.damage(0, 0, i32::MAX, i32::MAX);
            surface.commit();
        }
        // The parts wait for this, so they move together.
        self.surface.commit();
        self.queue.flush()?;
        Ok(())
    }
}

impl Told {
    fn cover(&self) {
        if let (Some((surface, viewport)), Some((width, height))) = (&self.viewport, self.size) {
            viewport.set_destination(width.max(1) as i32, height.max(1) as i32);
            surface.commit();
        }
    }
}

/// A picture of one pixel for each colour.
fn dots(shm: &WlShm, colours: [u32; 3], handle: &QueueHandle<Told>) -> Result<[WlBuffer; 3]> {
    let file = memfd_create("sharecrab-outline", MemfdFlags::CLOEXEC)?;
    let bytes: Vec<u8> = colours
        .iter()
        .flat_map(|colour| colour.to_le_bytes())
        .collect();
    std::io::Write::write_all(&mut std::fs::File::from(file.try_clone()?), &bytes)?;
    let pool = shm.create_pool(file.as_fd(), bytes.len() as i32, handle, ());
    let dot = |index| pool.create_buffer(4 * index, 1, 1, 4, Format::Argb8888, handle, ());
    Ok([dot(0), dot(1), dot(2)])
}

fn wider(place: Place, by: i32) -> Place {
    Place {
        x: place.x - by,
        y: place.y - by,
        width: place.width + 2 * by as u32,
        height: place.height + 2 * by as u32,
    }
}

/// What is left of `outer` around `hole`: above, below, left and right of it.
fn sides(outer: Place, hole: Place) -> [Place; 4] {
    let (above, before) = ((hole.y - outer.y) as u32, (hole.x - outer.x) as u32);
    let row = |y, height| Place { y, height, ..outer };
    let column = |x, width| Place { x, width, ..hole };
    [
        row(outer.y, above),
        row(
            hole.y + hole.height as i32,
            outer.height - above - hole.height,
        ),
        column(outer.x, before),
        column(
            hole.x + hole.width as i32,
            outer.width - before - hole.width,
        ),
    ]
}

/// A part of a screen in whole units, none of its pixels left out.
fn units(part: Place, scale: f64) -> Place {
    let edges = |from: i32, length: u32| {
        let first = (f64::from(from) / scale).floor() as i32;
        let end = ((f64::from(from) + f64::from(length)) / scale).ceil() as i32;
        (first, (end - first) as u32)
    };
    let ((x, width), (y, height)) = (edges(part.x, part.width), edges(part.y, part.height));
    Place {
        x,
        y,
        width,
        height,
    }
}

impl Dispatch<LayerSurface, ()> for Told {
    fn event(
        told: &mut Self,
        surface: &LayerSurface,
        event: layer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            layer::Event::Configure {
                serial,
                width,
                height,
            } => {
                surface.ack_configure(serial);
                told.size = Some((width, height));
                told.cover();
            }
            layer::Event::Closed => told.closed = true,
            _ => {}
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

impl Dispatch<WlSurface, ()> for Told {
    fn event(
        _: &mut Self,
        _: &WlSurface,
        _: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Told: ignore WlShm);
delegate_noop!(Told: ignore WlBuffer);
delegate_noop!(Told: WlCompositor);
delegate_noop!(Told: WlSubcompositor);
delegate_noop!(Told: WlSubsurface);
delegate_noop!(Told: WlRegion);
delegate_noop!(Told: WlShmPool);
delegate_noop!(Told: WpViewporter);
delegate_noop!(Told: WpViewport);
delegate_noop!(Told: Layers);

#[cfg(test)]
mod tests {
    use super::*;

    fn place(x: i32, y: i32, width: u32, height: u32) -> Place {
        Place {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn the_frame_leaves_the_part_free() {
        let part = place(10, 20, 30, 40);
        let sides = sides(wider(part, 3), part);
        assert_eq!(
            sides,
            [
                place(7, 17, 36, 3),
                place(7, 60, 36, 3),
                place(7, 20, 3, 40),
                place(40, 20, 3, 40),
            ]
        );
    }

    #[test]
    fn units_never_cut_into_the_part() {
        assert_eq!(units(place(3, 3, 6, 5), 2.), place(1, 1, 4, 3));
        assert_eq!(units(place(10, 20, 30, 40), 1.), place(10, 20, 30, 40));
        assert_eq!(units(place(100, 0, 100, 3), 1.5), place(66, 0, 68, 2));
    }
}
