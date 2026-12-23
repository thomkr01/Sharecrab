//! A small picture that goes with the pointer, above everything. Clicks go through it.

use std::{
    os::{fd::AsFd, unix::net::UnixStream},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::{MemfdFlags, memfd_create},
    io::Errno,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_output::WlOutput,
        wl_region::WlRegion,
        wl_registry,
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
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
        Event,
        shape::{self, ConnectionExt as _},
        xinput::{self, ConnectionExt as _},
        xproto::{
            ClipOrdering, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux,
            KeyButMask, Rectangle, StackMode, VisualClass, WindowClass,
        },
    },
};

use super::{NO_DESKTOP, Session, around, session, wayland, x11};
use crate::{Can, Screen};

/// A square picture: blue, green, red and how solid it is, the colours already dimmed by that.
pub struct Look {
    pub pixels: Vec<u8>,
    pub side: u32,
}

/// Makes the picture for a screen with this scale, and for a mouse button that is held or not.
pub type Draw = Box<dyn Fn(f64, bool) -> Look + Send>;

pub fn can() -> Can {
    let can = match session() {
        Some(Session::X11) => x11::can(),
        Some(Session::Wayland) => {
            around::can_follow()
                && wayland::has(&[Layers::interface().name, WpViewporter::interface().name])
        }
        None => false,
    };
    if can { Can::Yes } else { Can::No }
}

/// The picture is shown until this is dropped.
pub struct Ring {
    stop: Option<UnixStream>,
    shows: Option<JoinHandle<()>>,
}

impl Drop for Ring {
    fn drop(&mut self) {
        self.stop = None;
        // KWin keeps its script if Sharecrab ends before this is over.
        let shows = self.shows.take();
        if let Some(shows) = shows.filter(|shows| shows.thread().id() != thread::current().id()) {
            let _ = shows.join();
        }
    }
}

impl Ring {
    /// `ended` hears why, when the desktop ended it.
    pub fn new(draw: Draw, ended: impl FnOnce(anyhow::Error) + Send + 'static) -> Result<Self> {
        let session = session().context(NO_DESKTOP)?;
        let (stop, stopped) = UnixStream::pair()?;
        let show = move || match session {
            Session::X11 => on_x11(&draw, &stopped),
            Session::Wayland => loop {
                let mut layers = Layered::new(&draw)?;
                let over = around::follow(&stopped, |at| layers.show(at));
                if !layers.told.changed {
                    return over;
                }
                // The other parts of the desktop see to the screens too.
                thread::sleep(CHANGED);
            },
        };
        let shows = thread::Builder::new()
            .name("sharecrab-ring".into())
            .spawn(move || {
                if let Err(error) = show() {
                    ended(error);
                }
            })?;
        Ok(Self {
            stop: Some(stop),
            shows: Some(shows),
        })
    }
}

fn on_x11(draw: &Draw, stopped: &UnixStream) -> Result<()> {
    let (connection, root) = x11::connect()?;
    let looks = [false, true].map(|held| draw(x11::scale(&connection), held));
    let side = u16::try_from(looks[0].side)?;
    // Only such a window can be see-through.
    let depth = root.allowed_depths.iter().find(|depth| depth.depth == 32);
    let visual = depth.and_then(|depth| {
        let mut visuals = depth.visuals.iter();
        visuals.find(|visual| visual.class == VisualClass::TRUE_COLOR)
    });
    let visual = visual.context("X11 has no see-through windows")?.visual_id;
    let colours = connection.generate_id()?;
    connection.create_colormap(ColormapAlloc::NONE, colours, root.root, visual)?;
    let window = connection.generate_id()?;
    let options = CreateWindowAux::new()
        .override_redirect(1)
        .border_pixel(0)
        .background_pixel(0)
        .colormap(colours);
    connection
        .create_window(
            32,
            window,
            root.root,
            0,
            0,
            side,
            side,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &options,
        )?
        .check()?;
    let (set, order) = (shape::SO::SET, ClipOrdering::UNSORTED);
    connection
        .shape_rectangles(set, shape::SK::INPUT, order, window, 0, 0, &[])?
        .check()?;
    if !x11::is_composited(&connection)? {
        // Nothing mixes it with what is behind it, so only its solid part is there.
        let solid = solid(&looks[0]);
        connection.shape_rectangles(set, shape::SK::BOUNDING, order, window, 0, 0, &solid)?;
    }
    let brush = connection.generate_id()?;
    connection.create_gc(brush, window, &Default::default())?;
    // The picture is the ground of the window, so X11 draws it by itself.
    let mut grounds = [0; 2];
    for (ground, look) in grounds.iter_mut().zip(&looks) {
        *ground = connection.generate_id()?;
        connection.create_pixmap(32, *ground, window, side, side)?;
        let format = x11rb::protocol::xproto::ImageFormat::Z_PIXMAP;
        connection
            .put_image(
                format,
                *ground,
                brush,
                side,
                side,
                0,
                0,
                0,
                32,
                &look.pixels,
            )?
            .check()?;
    }
    connection.xinput_xi_query_version(2, 2)?.reply()?;
    let mouse = xinput::EventMask {
        deviceid: xinput::Device::ALL_MASTER.into(),
        mask: vec![
            xinput::XIEventMask::RAW_MOTION
                | xinput::XIEventMask::RAW_BUTTON_PRESS
                | xinput::XIEventMask::RAW_BUTTON_RELEASE,
        ],
    };
    connection
        .xinput_xi_select_events(root.root, &[mouse])?
        .check()?;
    let mut before = None;
    loop {
        let mouse = connection.query_pointer(root.root)?.reply()?;
        let buttons = KeyButMask::BUTTON1 | KeyButMask::BUTTON2 | KeyButMask::BUTTON3;
        let held = mouse.mask.intersects(buttons);
        if before != Some(held) {
            use x11rb::protocol::xproto::ChangeWindowAttributesAux as Change;
            let ground = Change::new().background_pixmap(grounds[usize::from(held)]);
            connection.change_window_attributes(window, &ground)?;
            connection.clear_area(false, window, 0, 0, 0, 0)?;
        }
        let half = i32::from(side) / 2;
        let place = ConfigureWindowAux::new()
            .x(i32::from(mouse.root_x) - half)
            .y(i32::from(mouse.root_y) - half)
            .stack_mode(StackMode::ABOVE);
        connection.configure_window(window, &place)?;
        if before.is_none() {
            connection.map_window(window)?;
        }
        before = Some(held);
        connection.flush()?;
        loop {
            // (All that came in together is one move.)
            let mut moved = false;
            while let Some(event) = connection.poll_for_event()? {
                moved |= matches!(
                    event,
                    Event::XinputRawMotion(_)
                        | Event::XinputRawButtonPress(_)
                        | Event::XinputRawButtonRelease(_)
                );
            }
            if moved {
                break;
            }
            let mut ready = [
                PollFd::new(connection.stream(), PollFlags::IN),
                PollFd::new(stopped, PollFlags::IN),
            ];
            match poll(&mut ready, None) {
                Ok(_) if !ready[1].revents().is_empty() => return Ok(()),
                Ok(_) | Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

/// The rows of the picture that are more solid than not.
fn solid(look: &Look) -> Vec<Rectangle> {
    let mut found = Vec::new();
    for (y, row) in look.pixels.chunks_exact(look.side as usize * 4).enumerate() {
        let solid = |x: usize| row.get(x * 4 + 3).is_some_and(|solid| *solid > 127);
        let mut from = None;
        for x in 0..=look.side as usize {
            match (solid(x), from) {
                (true, None) => from = Some(x),
                (false, Some(start)) => {
                    from = None;
                    found.push(Rectangle {
                        x: start as i16,
                        y: y as i16,
                        width: (x - start) as u16,
                        height: 1,
                    });
                }
                _ => {}
            }
        }
    }
    found
}

/// One small layer on each screen. Wayland tells no program that a button is held elsewhere.
struct Layered {
    queue: EventQueue<Told>,
    told: Told,
    layers: Vec<(Screen, WlSurface, LayerSurface)>,
    /// Half of the picture, in units.
    half: i32,
}

#[derive(Default)]
struct Told {
    /// The layers that the compositor has given a place.
    ready: Vec<bool>,
    /// A screen has come or gone.
    changed: bool,
}

/// How long the compositor may take to give the layers their places.
const LONGEST_WAIT: Duration = Duration::from_secs(1);
/// Until the desktop has settled after a screen came or went.
const CHANGED: Duration = Duration::from_millis(500);
/// A layer that isn't on its screen.
const AWAY: i32 = -10_000;

impl Layered {
    fn new(draw: &Draw) -> Result<Self> {
        let connection = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init::<Told>(&connection)?;
        let handle = queue.handle();
        let compositor: WlCompositor = globals.bind(&handle, 1..=4, ())?;
        let viewports: WpViewporter = globals.bind(&handle, 1..=1, ())?;
        let shells: Layers = globals.bind(&handle, 1..=4, ())?;
        let shm: WlShm = globals.bind(&handle, 1..=1, ())?;
        let units = draw(1., false).side;
        let mut layers = Vec::new();
        let mut pictures = Vec::new();
        for (index, output) in wayland::outputs(&connection)?.into_iter().enumerate() {
            let surface = compositor.create_surface(&handle, ());
            surface.set_input_region(Some(&compositor.create_region(&handle, ())));
            let overlay = Layer::Overlay;
            let name = "sharecrab-ring".into();
            let layer = shells.get_layer_surface(
                &surface,
                Some(&output.output),
                overlay,
                name,
                &handle,
                index,
            );
            layer.set_anchor(Anchor::Top | Anchor::Left);
            layer.set_exclusive_zone(-1);
            layer.set_size(units, units);
            layer.set_margin(AWAY, 0, 0, AWAY);
            surface.commit();
            let look = draw(output.screen.scale(), false);
            pictures.push(buffer(&shm, &look, &handle)?);
            layers.push((output.screen, surface, layer));
        }
        let mut told = Told {
            ready: vec![false; layers.len()],
            changed: false,
        };
        let end = Instant::now() + LONGEST_WAIT;
        while told.ready.contains(&false) {
            ensure!(
                wayland::wait(&mut queue, &mut told, end)? && !told.changed,
                "the desktop gave the ring no place"
            );
        }
        for ((_, surface, _), picture) in layers.iter().zip(&pictures) {
            let viewport: WpViewport = viewports.get_viewport(surface, &handle, ());
            viewport.set_destination(units as i32, units as i32);
            surface.attach(Some(picture), 0, 0);
            surface.damage(0, 0, i32::MAX, i32::MAX);
            surface.commit();
        }
        queue.flush()?;
        Ok(Self {
            queue,
            told,
            layers,
            half: units as i32 / 2,
        })
    }

    fn show(&mut self, (x, y): (i32, i32)) -> Result<()> {
        while wayland::wait(&mut self.queue, &mut self.told, Instant::now())? {}
        ensure!(!self.told.changed, "the screens are others now");
        for (screen, surface, layer) in &self.layers {
            let place = &screen.place;
            // Over an edge between two screens, each shows its part.
            let at = |at: i32, from: i32, length: u32| {
                let near = (-self.half..length as i32 + self.half).contains(&(at - from));
                near.then_some(at - from - self.half)
            };
            let on = at(x, place.x, place.width).zip(at(y, place.y, place.height));
            let (left, top) = on.unwrap_or((AWAY, AWAY));
            layer.set_margin(top, 0, 0, left);
            surface.commit();
        }
        self.queue.flush()?;
        Ok(())
    }
}

fn buffer(shm: &WlShm, look: &Look, handle: &QueueHandle<Told>) -> Result<WlBuffer> {
    let file = memfd_create("sharecrab-ring", MemfdFlags::CLOEXEC)?;
    std::io::Write::write_all(&mut std::fs::File::from(file.try_clone()?), &look.pixels)?;
    let (side, bytes) = (look.side as i32, i32::try_from(look.pixels.len())?);
    let pool = shm.create_pool(file.as_fd(), bytes, handle, ());
    Ok(pool.create_buffer(0, side, side, side * 4, Format::Argb8888, handle, ()))
}

impl Dispatch<LayerSurface, usize> for Told {
    fn event(
        told: &mut Self,
        surface: &LayerSurface,
        event: layer::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            layer::Event::Configure { serial, .. } => {
                surface.ack_configure(serial);
                told.ready[*index] = true;
            }
            layer::Event::Closed => told.changed = true,
            _ => {}
        }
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

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Told {
    fn event(
        told: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // (The layer of a screen that is gone closes.)
        if let wl_registry::Event::Global { interface, .. } = event {
            told.changed |= interface == WlOutput::interface().name;
        }
    }
}

delegate_noop!(Told: ignore WlShm);
delegate_noop!(Told: ignore WlBuffer);
delegate_noop!(Told: WlCompositor);
delegate_noop!(Told: WlRegion);
delegate_noop!(Told: WlShmPool);
delegate_noop!(Told: WpViewporter);
delegate_noop!(Told: WpViewport);
delegate_noop!(Told: Layers);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_solid_part_is_kept() {
        let solid_at = [0, 200, 200, 0, 0, 0, 0, 0, 255];
        let pixels = solid_at.iter().flat_map(|a| [0, 0, 0, *a]).collect();
        let rows = solid(&Look { pixels, side: 3 });
        let rows: Vec<_> = rows.iter().map(|r| (r.x, r.y, r.width, r.height)).collect();
        assert_eq!(rows, [(1, 0, 2, 1), (2, 2, 1, 1)]);
    }
}
