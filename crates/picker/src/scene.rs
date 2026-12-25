//! What one screen shows, worked out without drawing it. All places are pixels
//! of that screen.

use crate::{
    desk::{Rect, Spot},
    look,
    picking::Picking,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// Shown bright and framed. It can go on outside the screen.
    pub chosen: Option<Rect>,
    pub size: Option<Note>,
    /// The two lines through the pointer.
    pub cross: Option<(i32, i32)>,
    pub lens: Option<Lens>,
    /// The help, and whether it is the one for drawing.
    pub help: Option<bool>,
}

impl Scene {
    /// For a screen that goes on: no picture of it can be made larger.
    pub fn live(self) -> Self {
        Self { lens: None, ..self }
    }
}

/// A line of text and the top left corner of its box.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub x: i32,
    pub y: i32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lens {
    /// The pixel in the middle.
    pub spot: Spot,
    pub at: Rect,
    /// The side of one enlarged pixel.
    pub cell: i32,
    pub note: Note,
}

/// Units to whole pixels, never less than one.
pub fn pixels(units: f32, scale: f32) -> i32 {
    ((units * scale).round() as i32).max(1)
}

/// `scale` is the pixels in one unit on this screen, `colour` tells red, green
/// and blue of a pixel.
pub fn scene(
    picking: &Picking,
    screen: usize,
    scale: f32,
    colour: impl Fn(Spot) -> Option<[u8; 3]>,
) -> Scene {
    let desk = &picking.desk;
    let spot = picking.spot().and_then(|spot| desk.home(spot));
    let here = spot.filter(|spot| spot.screen == screen);
    let area = picking.area();
    let chosen = area
        .filter(|area| desk.on_screen(*area, screen).is_some())
        .map(|area| desk.area_from(area, screen));
    let size = area.zip(chosen).and_then(|(area, chosen)| {
        // On the screen that shows the corner, or on the first one that shows any of it.
        let corner = Spot {
            screen: area.screen,
            x: area.part.x,
            y: area.part.y,
        };
        let shows = desk.home(corner).map(|corner| corner.screen).or_else(|| {
            (0..desk.screens().len()).find(|screen| desk.on_screen(area, *screen).is_some())
        });
        let ((x, y), (width, height)) = (desk.position(corner), desk.cut_size(area));
        let (gap, height_of_note) = (
            pixels(look::SIZE_GAP, scale),
            pixels(look::TEXT_LINE + 2. * look::LABEL_PAD_Y, scale),
        );
        // Above the area, else below it, else in it.
        let (above, below) = (chosen.y - gap - height_of_note, chosen.bottom() + gap);
        let note = if above >= 0 {
            above
        } else if below + height_of_note <= desk.screens()[screen].pixels.1 as i32 {
            below
        } else {
            chosen.y.max(0) + gap
        };
        (shows == Some(screen)).then(|| Note {
            x: chosen.x,
            y: note,
            text: format!("X: {x} Y: {y} W: {width} H: {height}"),
        })
    });
    Scene {
        chosen,
        size,
        cross: here
            .filter(|_| !picking.dragging())
            .map(|spot| (spot.x, spot.y)),
        lens: here.map(|spot| {
            let (x, y) = desk.position(spot);
            let mut text = format!("X: {x} Y: {y}");
            if let Some([red, green, blue]) = colour(spot) {
                text += &format!("  #{red:02X}{green:02X}{blue:02X}");
            }
            lens(spot, desk.screens()[screen].pixels, scale, text)
        }),
        // Before the pointer is known, every screen explains itself.
        help: (here.is_some() || spot.is_none()).then(|| picking.draws()),
    }
}

/// Right of and below the pointer, or on the other side where the screen ends.
fn lens(spot: Spot, (width, height): (u32, u32), scale: f32, text: String) -> Lens {
    let cell = pixels(look::LENS_CELL, scale);
    let side = cell * look::LENS_PIXELS;
    let gap = pixels(look::LENS_GAP, scale);
    let beside = |spot: i32, needs: i32, ends: u32| {
        if spot + gap + needs <= ends as i32 {
            spot + gap
        } else {
            (spot - gap - needs).max(0)
        }
    };
    let x = beside(spot.x, side, width);
    let y = beside(spot.y, side + pixels(look::LENS_TEXT_ROOM, scale), height);
    Lens {
        spot,
        at: Rect::from_edges(x, y, x + side, y + side),
        cell,
        note: Note {
            x,
            y: y + side + pixels(look::LENS_TEXT_GAP, scale),
            text,
        },
    }
}
