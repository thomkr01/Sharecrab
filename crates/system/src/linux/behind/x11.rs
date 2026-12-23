//! X11: the server keeps a picture of each window. Those below ours are laid over the wallpaper, as
//! the desktop does it, and the server tells which of them changes.

use std::{collections::HashMap, time::Instant};

use anyhow::{Context, Result, ensure};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        composite::{ConnectionExt as _, Redirect},
        damage::{ConnectionExt as _, Damage, ReportLevel},
        randr::{ConnectionExt as _, NotifyMask},
        render::{
            Color, ConnectionExt as _, CreatePictureAux, PictOp, PictType, Pictformat, Picture,
            QueryPictFormatsReply, Repeat, Transform,
        },
        shape::{self, ConnectionExt as _},
        shm::ConnectionExt as _,
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, EventMask,
            GetGeometryReply, ImageFormat, ImageOrder, MapState, Pixmap, Rectangle, Screen as Root,
            Visualid, Window, WindowClass,
        },
    },
    rust_connection::RustConnection,
};

use super::{BACK, Behind, FRONT, Half, Seen, Source, Waker, area, common};
use crate::{
    Place, Screen,
    system::{film::x11::Shared, x11::screens_of},
};

x11rb::atom_manager! {
    Names: NamesCookie {
        _XROOTPMAP_ID,
        _NET_ACTIVE_WINDOW,
        _NET_WM_WINDOW_OPACITY,
    }
}

pub fn can() -> bool {
    let formats = |connection: &RustConnection| {
        connection.composite_query_version(0, 4)?.reply()?;
        connection.damage_query_version(1, 1)?.reply()?;
        alpha_format(&connection.render_query_pict_formats()?.reply()?)
    };
    super::super::x11::connect().is_ok_and(|(connection, _)| {
        connection.setup().image_byte_order == ImageOrder::LSB_FIRST && formats(&connection).is_ok()
    })
}

/// Eight bits each of alpha, red, green and blue, in this order from the highest.
fn alpha_format(formats: &QueryPictFormatsReply) -> Result<Pictformat> {
    let wanted = |format: &&x11rb::protocol::render::Pictforminfo| {
        let direct = format.direct;
        format.type_ == PictType::DIRECT
            && format.depth == 32
            && (direct.alpha_mask, direct.alpha_shift) == (0xff, 24)
            && (direct.red_mask, direct.red_shift) == (0xff, 16)
            && (direct.blue_mask, direct.blue_shift) == (0xff, 0)
    };
    let format = formats.formats.iter().find(wanted);
    Ok(format.context("X11 has no pictures with alpha")?.id)
}

pub struct Below {
    connection: RustConnection,
    root: Root,
    names: Names,
    formats: HashMap<Visualid, Pictformat>,
    alpha: Pictformat,
    window: Window,
    /// How many pixels beside the window are wanted too.
    around: u32,
    screens: Vec<Screen>,
    /// The windows below ours, the lowest first, as last looked at.
    under: Vec<Under>,
    /// Our window's place, and whether others cover it fully.
    place: Option<Place>,
    covered: bool,
    front: bool,
    sheet: Option<Sheet>,
    /// Windows were moved, opened or closed; something that shows was drawn.
    moved: bool,
    drawn: bool,
    hidden: bool,
    last: Option<Instant>,
}

/// A window below ours.
#[derive(Debug)]
struct Under {
    window: Window,
    place: Place,
    visual: Visualid,
    /// How solid the desktop shows it, of 0xffff.
    opacity: u16,
    damage: Damage,
    /// The server's picture of it. It is another one after each new size.
    kept: Option<(Pixmap, Picture)>,
    /// The parts that are there, when it isn't a rectangle.
    shape: Option<Vec<Rectangle>>,
}

/// What everything is laid on, at half the size, and memory that the server shares with us for it.
struct Sheet {
    size: (u16, u16),
    pixmap: Pixmap,
    picture: Picture,
    shared: Option<Shared>,
}

impl Below {
    pub fn new(window: Window, around: u32) -> Result<Self> {
        let (connection, root) = super::super::x11::connect()?;
        ensure!(
            connection.setup().image_byte_order == ImageOrder::LSB_FIRST,
            "this X11 server has another order of colours"
        );
        connection.composite_query_version(0, 4)?.reply()?;
        connection.damage_query_version(1, 1)?.reply()?;
        connection.shape_query_version()?.reply()?;
        connection.render_query_version(0, 11)?.reply()?;
        let formats = connection.render_query_pict_formats()?.reply()?;
        let alpha = alpha_format(&formats)?;
        let depths = formats.screens.iter().flat_map(|screen| &screen.depths);
        let visuals = depths.flat_map(|depth| &depth.visuals);
        let formats = visuals
            .map(|visual| (visual.visual, visual.format))
            .collect();
        let names = Names::new(&connection)?.reply()?;
        connection.randr_select_input(root.root, NotifyMask::CRTC_CHANGE)?;
        let watched = EventMask::SUBSTRUCTURE_NOTIFY
            | EventMask::STRUCTURE_NOTIFY
            | EventMask::PROPERTY_CHANGE;
        let ask = |mask| ChangeWindowAttributesAux::new().event_mask(mask);
        connection
            .change_window_attributes(root.root, &ask(watched))?
            .check()?;
        connection
            .change_window_attributes(window, &ask(EventMask::STRUCTURE_NOTIFY))?
            .check()?;
        Ok(Self {
            screens: screens_of(&connection, &root)?,
            connection,
            root,
            names,
            formats,
            alpha,
            window,
            around,
            under: Vec::new(),
            place: None,
            covered: false,
            front: false,
            sheet: None,
            moved: true,
            drawn: true,
            hidden: false,
            last: None,
        }
        .with_front()?)
    }

    fn with_front(mut self) -> Result<Self> {
        self.look_for_front()?;
        Ok(self)
    }

    fn number(&self, window: Window, name: Atom) -> Result<Option<u32>> {
        let ask = self
            .connection
            .get_property(false, window, name, AtomEnum::ANY, 0, 1)?;
        let reply = ask.reply()?;
        Ok(reply.value32().and_then(|mut numbers| numbers.next()))
    }

    fn look_for_front(&mut self) -> Result<()> {
        self.front =
            self.number(self.root.root, self.names._NET_ACTIVE_WINDOW)? == Some(self.window);
        Ok(())
    }

    fn area(&self, place: Place) -> Place {
        area(place, self.around, &self.screens).0
    }

    /// Takes in what the server told.
    fn hear(&mut self, event: Event) -> Result<()> {
        match event {
            Event::DamageNotify(event) => {
                self.connection
                    .damage_subtract(event.damage, x11rb::NONE, x11rb::NONE)?;
                let under = self.under.iter().find(|under| under.damage == event.damage);
                if let (Some(under), Some(place)) = (under, self.place) {
                    let there = Place {
                        x: under.place.x + i32::from(event.area.x),
                        y: under.place.y + i32::from(event.area.y),
                        width: event.area.width.into(),
                        height: event.area.height.into(),
                    };
                    self.drawn |= common(there, self.area(place)).is_some();
                }
            }
            Event::PropertyNotify(event) if event.window == self.root.root => {
                if event.atom == self.names._NET_ACTIVE_WINDOW {
                    self.look_for_front()?;
                }
                self.drawn |= event.atom == self.names._XROOTPMAP_ID;
            }
            Event::PropertyNotify(event) => {
                if event.atom == self.names._NET_WM_WINDOW_OPACITY {
                    self.forget(event.window)?;
                }
            }
            // The server has a new picture of a window that opens. (`look` sees a new size.)
            Event::MapNotify(event) => self.forget(event.window)?,
            Event::ShapeNotify(event) => self.forget(event.affected_window)?,
            Event::ConfigureNotify(event) if event.window == self.root.root => {
                (self.root.width_in_pixels, self.root.height_in_pixels) =
                    (event.width, event.height);
                self.screens = screens_of(&self.connection, &self.root)?;
                (self.moved, self.drawn) = (true, true);
            }
            Event::RandrNotify(_) => {
                self.screens = screens_of(&self.connection, &self.root)?;
                (self.moved, self.drawn) = (true, true);
            }
            Event::ConfigureNotify(event) => {
                self.moved = true;
                let border = 2 * u32::from(event.border_width);
                let size = (
                    u32::from(event.width) + border,
                    u32::from(event.height) + border,
                );
                let other = |under: &Under| {
                    under.window == event.window && (under.place.width, under.place.height) != size
                };
                if self.under.iter().any(other) {
                    self.forget(event.window)?;
                }
            }
            Event::CirculateNotify(_)
            | Event::ReparentNotify(_)
            | Event::UnmapNotify(_)
            | Event::DestroyNotify(_)
            | Event::GravityNotify(_) => self.moved = true,
            // A window can go at any moment, and then the server doesn't find it. (Others too.)
            _ => {}
        }
        Ok(())
    }

    /// Look at a window anew.
    fn forget(&mut self, window: Window) -> Result<()> {
        self.moved = true;
        if let Some(at) = self.under.iter().position(|under| under.window == window) {
            let under = self.under.remove(at);
            self.let_go(under)?;
            self.drawn = true;
        }
        Ok(())
    }

    fn let_go(&self, mut under: Under) -> Result<()> {
        self.drop_picture(&mut under)?;
        self.connection.damage_destroy(under.damage)?;
        self.connection
            .composite_unredirect_window(under.window, Redirect::AUTOMATIC)?;
        Ok(())
    }

    fn drop_picture(&self, under: &mut Under) -> Result<()> {
        if let Some((pixmap, picture)) = under.kept.take() {
            self.connection.render_free_picture(picture)?;
            self.connection.free_pixmap(pixmap)?;
        }
        Ok(())
    }

    /// Finds our window and those below it. What was already known of them stays.
    fn look(&mut self) -> Result<()> {
        self.moved = false;
        let before = self.place;
        let connection = &self.connection;
        let shown = connection.get_window_attributes(self.window)?.reply()?;
        let size = connection.get_geometry(self.window)?.reply()?;
        let corner = connection
            .translate_coordinates(self.window, self.root.root, 0, 0)?
            .reply()?;
        self.place = (shown.map_state == MapState::VIEWABLE).then_some(Place {
            x: corner.dst_x.into(),
            y: corner.dst_y.into(),
            width: size.width.into(),
            height: size.height.into(),
        });
        self.drawn |= before != self.place;
        let Some(place) = self.place else {
            return Ok(());
        };
        let area = self.area(place);

        let mut frame = self.window;
        loop {
            let parent = connection.query_tree(frame)?.reply()?.parent;
            if parent == self.root.root || parent == x11rb::NONE {
                break;
            }
            frame = parent;
        }
        let layers = connection.query_tree(self.root.root)?.reply()?.children;
        let ours = layers.iter().position(|window| *window == frame);
        let (below, above) = layers.split_at(ours.context("our window is not on the screen")?);

        // All questions first, then all answers: one wait instead of one for each window.
        let ask = |windows: &[Window]| -> Result<Vec<_>> {
            let ask = |window: &Window| {
                let shown = connection.get_window_attributes(*window)?;
                Ok((*window, shown, connection.get_geometry(*window)?))
            };
            windows.iter().map(ask).collect()
        };
        let (below, above) = (ask(below)?, ask(&above[1..])?);
        let mut covered = false;
        for (window, shown, size) in above {
            let (Ok(shown), Ok(size)) = (shown.reply(), size.reply()) else {
                continue;
            };
            // (One with alpha can let ours through.)
            covered |= shown.map_state == MapState::VIEWABLE
                && shown.class == WindowClass::INPUT_OUTPUT
                && size.depth == 24
                && place.is_in(&outside(&size))
                // (It could have closed a moment ago.)
                && self.is_solid(window).unwrap_or_default();
        }
        // What it missed while it was covered has to be seen.
        self.drawn |= self.covered && !covered;
        self.covered = covered;

        // Some desktops keep minimised windows under one of their own that takes no part in the picture.
        let whole = |size: &GetGeometryReply| {
            (size.width, size.height) == (self.root.width_in_pixels, self.root.height_in_pixels)
        };
        let mut seen = Vec::new();
        for (window, shown, size) in below {
            let (Ok(shown), Ok(size)) = (shown.reply(), size.reply()) else {
                continue;
            };
            if shown.map_state != MapState::VIEWABLE {
                continue;
            }
            match shown.class {
                WindowClass::INPUT_ONLY if shown.override_redirect && whole(&size) => seen.clear(),
                WindowClass::INPUT_OUTPUT => seen.push((window, shown.visual, outside(&size))),
                _ => {}
            }
        }
        let mut old: Vec<Under> = std::mem::take(&mut self.under);
        let mut others = false;
        for (window, visual, there) in seen {
            if common(there, area).is_none() {
                continue;
            }
            let known = old.iter().position(|under| under.window == window);
            // Another one before it: the order is new.
            others |= known != Some(0);
            let under = match known.map(|at| old.remove(at)) {
                Some(mut under) => {
                    if under.place != there {
                        others = true;
                        if (under.place.width, under.place.height) != (there.width, there.height) {
                            self.drop_picture(&mut under)?;
                            under.shape = self.shape(window)?;
                        }
                        under.place = there;
                    }
                    under
                }
                None => match self.new_under(window, there, visual) {
                    Ok(under) => under,
                    // It closed a moment ago.
                    Err(error) => {
                        log::debug!("a window below isn't seen: {error:#}");
                        continue;
                    }
                },
            };
            self.under.push(under);
        }
        others |= !old.is_empty();
        for under in old {
            self.let_go(under)?;
        }
        self.drawn |= others;
        Ok(())
    }

    /// Whether nothing of ours shows through this window, or beside its shape.
    fn is_solid(&self, window: Window) -> Result<bool> {
        let opacity = self.number(window, self.names._NET_WM_WINDOW_OPACITY)?;
        Ok(opacity.is_none_or(|opacity| opacity == u32::MAX) && self.shape(window)?.is_none())
    }

    fn new_under(&self, window: Window, place: Place, visual: Visualid) -> Result<Under> {
        let connection = &self.connection;
        let watched = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        connection.change_window_attributes(window, &watched)?;
        connection.shape_select_input(window, true)?;
        // Without a desktop that shows windows see-through, the server keeps no pictures of them by itself.
        connection.composite_redirect_window(window, Redirect::AUTOMATIC)?;
        let damage = connection.generate_id()?;
        connection.damage_create(damage, window, ReportLevel::BOUNDING_BOX)?;
        let opacity = self.number(window, self.names._NET_WM_WINDOW_OPACITY)?;
        Ok(Under {
            window,
            place,
            visual,
            opacity: opacity.map_or(u16::MAX, |opacity| (opacity >> 16) as u16),
            damage,
            kept: None,
            shape: self.shape(window)?,
        })
    }

    fn shape(&self, window: Window) -> Result<Option<Vec<Rectangle>>> {
        let shaped = self.connection.shape_query_extents(window)?.reply()?;
        if !shaped.bounding_shaped {
            return Ok(None);
        }
        let parts = self
            .connection
            .shape_get_rectangles(window, shape::SK::BOUNDING)?
            .reply()?;
        Ok(Some(parts.rectangles))
    }

    /// A picture that is read at half the size: each pixel is the middle of four.
    fn halved(&self, from: Pixmap, visual: Visualid, repeat: bool) -> Result<Picture> {
        let connection = &self.connection;
        let format = self
            .formats
            .get(&visual)
            .context("a window without a format")?;
        let picture = connection.generate_id()?;
        let repeat = if repeat { Repeat::NORMAL } else { Repeat::NONE };
        connection.render_create_picture(
            picture,
            from,
            *format,
            &CreatePictureAux::new().repeat(repeat),
        )?;
        connection.render_set_picture_filter(picture, b"bilinear", &[])?;
        Ok(picture)
    }

    /// The picture's corner lies `x` and `y` pixels before that of the sheet.
    fn shift(&self, picture: Picture, (x, y): (i32, i32)) -> Result<()> {
        const ONE: i32 = 1 << 16;
        let transform = Transform {
            matrix11: 2 * ONE,
            matrix13: x * ONE,
            matrix22: 2 * ONE,
            matrix23: y * ONE,
            matrix33: ONE,
            ..Default::default()
        };
        self.connection
            .render_set_picture_transform(picture, transform)?;
        Ok(())
    }

    fn sheet(&mut self, size: (u16, u16)) -> Result<Sheet> {
        if let Some(sheet) = self.sheet.take() {
            if sheet.size == size {
                return Ok(sheet);
            }
            self.free_sheet(sheet)?;
        }
        let connection = &self.connection;
        let (pixmap, picture) = (connection.generate_id()?, connection.generate_id()?);
        connection
            .create_pixmap(32, pixmap, self.root.root, size.0, size.1)?
            .check()?;
        connection.render_create_picture(picture, pixmap, self.alpha, &CreatePictureAux::new())?;
        let shared = Shared::new(connection, u32::from(size.0) * u32::from(size.1) * 4)
            .inspect_err(|error| log::info!("no memory shared with X11: {error:#}"))
            .ok();
        Ok(Sheet {
            size,
            pixmap,
            picture,
            shared,
        })
    }

    fn free_sheet(&self, sheet: Sheet) -> Result<()> {
        self.connection.render_free_picture(sheet.picture)?;
        self.connection.free_pixmap(sheet.pixmap)?;
        if let Some(Shared { segment, .. }) = sheet.shared {
            self.connection.shm_detach(segment)?;
        }
        Ok(())
    }

    fn picture(&mut self, place: Place) -> Result<Behind> {
        let area = self.area(place);
        let half = |length: u32| length.div_ceil(2);
        let size = (half(area.width), half(area.height));
        let sheet = self.sheet((size.0.try_into()?, size.1.try_into()?))?;
        let connection = &self.connection;
        let whole = Rectangle {
            x: 0,
            y: 0,
            width: sheet.size.0,
            height: sheet.size.1,
        };
        connection.render_fill_rectangles(
            PictOp::SRC,
            sheet.picture,
            Color::default(),
            &[whole],
        )?;
        if let Some(wallpaper) = self.number(self.root.root, self.names._XROOTPMAP_ID)? {
            let picture = self.halved(wallpaper, self.root.root_visual, true)?;
            self.shift(picture, (area.x, area.y))?;
            let Rectangle { width, height, .. } = whole;
            connection.render_composite(
                PictOp::SRC,
                picture,
                x11rb::NONE,
                sheet.picture,
                0,
                0,
                0,
                0,
                0,
                0,
                width,
                height,
            )?;
            connection.render_free_picture(picture)?;
        }
        for at in 0..self.under.len() {
            if self.under[at].kept.is_none() {
                let (window, visual) = (self.under[at].window, self.under[at].visual);
                let pixmap = connection.generate_id()?;
                connection.composite_name_window_pixmap(window, pixmap)?;
                self.under[at].kept = Some((pixmap, self.halved(pixmap, visual, false)?));
            }
            let under = &self.under[at];
            let Some((_, picture)) = under.kept else {
                continue;
            };
            let from = (area.x - under.place.x, area.y - under.place.y);
            self.shift(picture, from)?;
            let cut = under.shape.as_ref().map(|parts| {
                let part = |part: &Rectangle| halves(part, from);
                parts.iter().map(part).collect::<Vec<_>>()
            });
            if let Some(parts) = &cut {
                connection.render_set_picture_clip_rectangles(sheet.picture, 0, 0, parts)?;
            }
            let mask = if under.opacity < u16::MAX {
                let mask = connection.generate_id()?;
                let alpha = Color {
                    alpha: under.opacity,
                    ..Default::default()
                };
                connection.render_create_solid_fill(mask, alpha)?;
                mask
            } else {
                x11rb::NONE
            };
            let part = Rectangle {
                x: 0,
                y: 0,
                width: under.place.width as u16,
                height: under.place.height as u16,
            };
            // Only where it is.
            let Rectangle {
                x,
                y,
                width,
                height,
            } = halves(&part, from);
            connection.render_composite(
                PictOp::OVER,
                picture,
                mask,
                sheet.picture,
                x,
                y,
                0,
                0,
                x,
                y,
                width,
                height,
            )?;
            if mask != x11rb::NONE {
                connection.render_free_picture(mask)?;
            }
            if cut.is_some() {
                connection.render_set_picture_clip_rectangles(sheet.picture, 0, 0, &[whole])?;
            }
        }
        let pixels = self.read(&sheet);
        self.sheet = Some(sheet);
        Ok(Behind {
            half: Some(Half {
                pixels: pixels?,
                size,
            }),
            window: (place.x - area.x, place.y - area.y),
        })
    }

    fn read(&self, sheet: &Sheet) -> Result<Vec<u8>> {
        let (connection, (width, height)) = (&self.connection, sheet.size);
        let format = ImageFormat::Z_PIXMAP;
        if let Some(Shared { segment, memory }) = &sheet.shared {
            connection
                .shm_get_image(
                    sheet.pixmap,
                    0,
                    0,
                    width,
                    height,
                    u32::MAX,
                    format.into(),
                    *segment,
                    0,
                )?
                .reply()?;
            return Ok(memory[..usize::from(width) * usize::from(height) * 4].to_vec());
        }
        let image = connection
            .get_image(format, sheet.pixmap, 0, 0, width, height, u32::MAX)?
            .reply()?;
        Ok(image.data)
    }
}

impl Below {
    /// Nobody sees the window: nothing is kept for it.
    fn rest(&mut self) -> Result<()> {
        for under in std::mem::take(&mut self.under) {
            self.let_go(under)?;
        }
        if let Some(sheet) = self.sheet.take() {
            self.free_sheet(sheet)?;
        }
        self.drawn = true;
        self.moved = true;
        self.connection.flush()?;
        Ok(())
    }
}

impl Source for Below {
    fn next(&mut self, waker: &Waker) -> Result<Seen> {
        loop {
            while let Some(event) = self.connection.poll_for_event()? {
                self.hear(event)?;
            }
            let pace = if self.front { FRONT } else { BACK };
            let left = self.last.map_or(pace, |last| last.elapsed());
            let wait = pace.checked_sub(left).filter(|left| !left.is_zero());
            if (self.moved || self.drawn) && wait.is_none() {
                self.last = Some(Instant::now());
                if self.moved {
                    self.look()?;
                }
                let Some(place) = self.place else {
                    self.drawn = false;
                    if !std::mem::replace(&mut self.hidden, true) {
                        self.rest()?;
                        return Ok(Seen::Hidden);
                    }
                    continue;
                };
                self.hidden = false;
                if self.drawn && !self.covered {
                    self.drawn = false;
                    return Ok(Seen::New(self.picture(place)?));
                }
                // (Under another window, `look` sees when it's free again.)
                self.drawn = false;
                continue;
            }
            self.connection.flush()?;
            // An answer can have brought events with it: they are here already.
            if let Some(event) = self.connection.poll_for_event()? {
                self.hear(event)?;
                continue;
            }
            let due = (self.moved || self.drawn).then_some(wait).flatten();
            if waker.wait(self.connection.stream(), due)? {
                return Ok(Seen::Woken);
            }
        }
    }
}

/// The place of a window with its border.
fn outside(size: &GetGeometryReply) -> Place {
    let border = 2 * u32::from(size.border_width);
    Place {
        x: size.x.into(),
        y: size.y.into(),
        width: u32::from(size.width) + border,
        height: u32::from(size.height) + border,
    }
}

/// A part of a window on the sheet at half the size, no smaller than it is. `from` is the sheet's corner in the window.
fn halves(part: &Rectangle, from: (i32, i32)) -> Rectangle {
    let side = |at: i16, length: u16, from: i32| {
        let start = (i32::from(at) - from).max(0);
        let end = (i32::from(at) + i32::from(length) - from).max(start);
        let (start, end) = (start / 2, (end + 1) / 2);
        let most = i32::from(i16::MAX);
        (start.min(most) as i16, (end - start).min(most) as u16)
    };
    let (x, width) = side(part.x, part.width, from.0);
    let (y, height) = side(part.y, part.height, from.1);
    Rectangle {
        x,
        y,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_at_half_the_size_is_not_too_small() {
        let part = Rectangle {
            x: 10,
            y: 0,
            width: 5,
            height: 20,
        };
        let is = halves(&part, (3, 4));
        // From 7 to 12, and from -4 (cut off at 0) to 16.
        assert_eq!((is.x, is.width, is.y, is.height), (3, 3, 0, 8));
        assert_eq!(halves(&part, (100, 0)).width, 0);
    }
}
