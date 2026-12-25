//! What the person does, and what is chosen by it. Knows no window and no system.

use sharecrab_linux::{Place, Screen};

use crate::{
    desk::{Area, Desk, Rect, Spot},
    look,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Chosen(Area),
    Cancelled,
}

pub struct Picking {
    pub desk: Desk,
    /// Windows that a click can take, the front one first.
    windows: Vec<Place>,
    /// The pixel that the person points at. Not known before the first move.
    spot: Option<Spot>,
    /// Where the button went down.
    start: Option<Spot>,
    /// Where the mouse is. The arrow keys lead the spot away from it.
    mouse: Option<Spot>,
    keyed: Keyed,
    end: Option<End>,
    /// The window that a click took, counted among those that were given.
    clicked: Option<usize>,
    /// The right button went down here.
    right_down: bool,
    /// One pixel is chosen, not an area.
    one_pixel: bool,
    /// The wheel ends a drag.
    wheel: bool,
    /// The turn of the wheel that ended it: above 0 is up.
    turned: Option<i32>,
    /// The area is drawn on before it is taken. None: that is not offered.
    draws: Option<bool>,
}

/// What the arrow keys did.
#[derive(Default)]
struct Keyed {
    /// How far they led the spot away from the mouse, in the pixels of the
    /// screen that is named here.
    by: Option<Spot>,
    /// Where the mouse was then.
    mouse: Option<Spot>,
    /// They shaped the area that is being dragged.
    area: bool,
}

impl Picking {
    pub fn new(screens: Vec<Screen>, windows: Vec<Place>) -> Self {
        Self {
            desk: Desk::new(screens),
            windows,
            spot: None,
            start: None,
            mouse: None,
            keyed: Keyed::default(),
            end: None,
            clicked: None,
            right_down: false,
            one_pixel: false,
            wheel: false,
            turned: None,
            draws: None,
        }
    }

    /// For a colour: a click or Enter takes the pixel that is pointed at.
    pub fn one_pixel(screens: Vec<Screen>) -> Self {
        Self {
            one_pixel: true,
            ..Self::new(screens, Vec::new())
        }
    }

    /// The wheel ends a drag and takes its area.
    pub fn with_wheel(self, wheel: bool) -> Self {
        Self { wheel, ..self }
    }

    /// Offers to draw on the area, and whether that is on at first.
    pub fn with_drawing(self, draws: Option<bool>) -> Self {
        Self { draws, ..self }
    }

    /// The area is drawn on before it is taken. The wheel asks for something else.
    pub fn draws(&self) -> bool {
        self.draws == Some(true) && self.turned.is_none()
    }

    pub fn switch_drawing(&mut self) {
        self.draws = self.draws.map(|draws| !draws);
    }

    /// The turn of the wheel that ended the drag, if one did: above 0 is up.
    pub fn turned(&self) -> Option<i32> {
        self.turned
    }

    /// The wheel was turned. Only a drag that is large enough ends by it.
    pub fn turn(&mut self, turn: i32) {
        if !self.wheel || !self.dragging() || turn == 0 || self.end.is_some() {
            return;
        }
        let large = |area: &Area| area.part.width.min(area.part.height) >= look::WHEEL_AREA;
        if let Some(area) = self.area().filter(large) {
            self.turned = Some(turn);
            self.end = Some(End::Chosen(area));
        }
    }

    fn take_spot(&mut self) {
        let Some(spot) = self.spot else {
            return;
        };
        let area = Area {
            screen: spot.screen,
            part: Rect::from_edges(spot.x, spot.y, spot.x + 1, spot.y + 1),
        };
        self.end.get_or_insert(End::Chosen(area));
    }

    pub fn spot(&self) -> Option<Spot> {
        self.spot
    }

    pub fn end(&self) -> Option<End> {
        self.end
    }

    /// Where the mouse is.
    pub fn mouse(&self) -> Option<Spot> {
        self.mouse
    }

    pub fn dragging(&self) -> bool {
        self.start.is_some()
    }

    /// The window that a click took, counted among those that were given.
    pub fn clicked(&self) -> Option<usize> {
        self.clicked
    }

    /// The mouse is here. During a drag it may be outside its screen.
    pub fn point(&mut self, mouse: Spot, slack: i32) {
        let mouse = self.on_a_screen(mouse);
        self.mouse = Some(mouse);
        // A hand on the mouse trembles, and that must not undo the arrow keys.
        // A real move gives the spot back to the mouse.
        let trembles = self.keyed.mouse.is_some_and(|before| {
            before.screen == mouse.screen
                && (before.x - mouse.x).abs().max((before.y - mouse.y).abs()) <= slack
        });
        if !self.dragging() && !trembles {
            self.keyed = Keyed::default();
        }
        let spot = self.keyed.by.map_or(mouse, |by| {
            let mouse = self.desk.seen_from(mouse, by.screen);
            Spot {
                x: mouse.x + by.x,
                y: mouse.y + by.y,
                ..by
            }
        });
        self.spot = Some(self.keep_on_desk(spot));
    }

    /// Against the right or the bottom edge of a screen, a desktop can tell a place that is just past it.
    /// Beside a larger screen that is still within the box around all.
    fn on_a_screen(&self, mouse: Spot) -> Spot {
        let back = |(x, y): (i32, i32)| Spot {
            x: mouse.x - x,
            y: mouse.y - y,
            ..mouse
        };
        let mut near = [(0, 0), (0, 1), (1, 0), (1, 1)].into_iter().map(back);
        near.find(|spot| self.desk.home(*spot).is_some())
            .unwrap_or(mouse)
    }

    /// A drag stays in the pixels of the screen where it began, a free spot
    /// belongs to the screen that shows it.
    fn keep_on_desk(&self, spot: Spot) -> Spot {
        if let Some(start) = self.start {
            return clamp(
                self.desk.seen_from(spot, start.screen),
                self.desk.bounds(start.screen),
            );
        }
        self.desk.home(spot).unwrap_or_else(|| {
            let (width, height) = self.desk.screens()[spot.screen].pixels;
            clamp(spot, Rect::from_edges(0, 0, width as i32, height as i32))
        })
    }

    /// An arrow key. During a drag it moves the free corner, or with `all` the
    /// whole area.
    pub fn arrow(&mut self, (x, y): (i32, i32), all: bool) {
        let (Some(spot), Some(mouse)) = (self.spot, self.mouse) else {
            return;
        };
        let (mut x, mut y) = (x, y);
        if let Some(start) = &mut self.start {
            if all {
                // Both corners go equally far, or the area changes its size.
                let inside = self.desk.bounds(start.screen);
                let left = inside.x - start.x.min(spot.x);
                let right = inside.right() - 1 - start.x.max(spot.x);
                let up = inside.y - start.y.min(spot.y);
                let down = inside.bottom() - 1 - start.y.max(spot.y);
                (x, y) = (x.clamp(left, right), y.clamp(up, down));
                start.x += x;
                start.y += y;
            }
            self.keyed.area = true;
        }
        let to = self.keep_on_desk(Spot {
            x: spot.x + x,
            y: spot.y + y,
            ..spot
        });
        let from = self.desk.seen_from(mouse, to.screen);
        self.keyed.by = Some(Spot {
            x: to.x - from.x,
            y: to.y - from.y,
            ..to
        });
        self.keyed.mouse = Some(mouse);
        self.spot = Some(to);
    }

    pub fn press(&mut self) {
        self.start = self.spot;
        self.keyed.area = false;
    }

    pub fn release(&mut self, slack: i32) {
        // Without a start this is no click: the button was down when the picker
        // opened, or the drag was called off.
        let (Some(start), Some(spot)) = (self.start, self.spot) else {
            return;
        };
        if self.one_pixel {
            return self.take_spot();
        }
        let moved = (start.x - spot.x).abs().max((start.y - spot.y).abs());
        let dragged = moved > slack || self.keyed.area;
        if !dragged {
            self.start = None;
            let spot = self.keep_on_desk(spot);
            self.spot = Some(spot);
            self.clicked = self.window_at(spot).map(|(index, _)| index);
        }
        let area = self.area().unwrap_or_else(|| self.desk.whole());
        self.end.get_or_insert(End::Chosen(area));
    }

    /// Enter.
    pub fn take_whole(&mut self) {
        if self.one_pixel {
            return self.take_spot();
        }
        self.end.get_or_insert(End::Chosen(self.desk.whole()));
    }

    /// The screen that is pointed at.
    pub fn take_screen(&mut self) {
        if self.one_pixel {
            return self.take_spot();
        }
        let Some(spot) = self.spot.and_then(|spot| self.desk.home(spot)) else {
            return;
        };
        let (width, height) = self.desk.screens()[spot.screen].pixels;
        let area = Area {
            screen: spot.screen,
            part: Rect::from_edges(0, 0, width as i32, height as i32),
        };
        self.end.get_or_insert(End::Chosen(area));
    }

    pub fn press_right(&mut self) {
        self.right_down = true;
    }

    /// As Esc, if it went down here too.
    pub fn release_right(&mut self) {
        if std::mem::take(&mut self.right_down) {
            self.back();
        }
    }

    /// Calls off the drag, or if there is none the picker.
    pub fn back(&mut self) {
        if self.start.take().is_some() {
            self.keyed = Keyed::default();
            // The spot can lie outside the screen where the drag began.
            self.spot = self.spot.map(|spot| self.keep_on_desk(spot));
        } else {
            self.cancel();
        }
    }

    pub fn cancel(&mut self) {
        self.end.get_or_insert(End::Cancelled);
    }

    /// What is chosen now: the drag, else the window under the pointer.
    pub fn area(&self) -> Option<Area> {
        let spot = self.spot?;
        let Some(start) = self.start.filter(|_| !self.one_pixel) else {
            return self.window_at(spot).map(|(_, area)| area);
        };
        Some(Area {
            screen: start.screen,
            part: Rect::from_edges(
                start.x.min(spot.x),
                start.y.min(spot.y),
                start.x.max(spot.x) + 1,
                start.y.max(spot.y) + 1,
            ),
        })
    }

    fn window_at(&self, spot: Spot) -> Option<(usize, Area)> {
        let areas = self.windows.iter();
        let areas = areas.map(|window| self.desk.area_of(*window, spot.screen));
        let (index, area) = areas
            .enumerate()
            .find(|(_, area)| area.part.contains(spot.x, spot.y))?;
        let part = area.part.overlap(&self.desk.bounds(spot.screen))?;
        Some((index, Area { part, ..area }))
    }
}

fn clamp(spot: Spot, inside: Rect) -> Spot {
    Spot {
        x: spot.x.clamp(inside.x, inside.right() - 1),
        y: spot.y.clamp(inside.y, inside.bottom() - 1),
        ..spot
    }
}

/// How far an arrow key goes.
pub fn step(key: &str, far: bool) -> Option<(i32, i32)> {
    let step = if far { look::STEP_FAR } else { look::STEP };
    Some(match key {
        "left" => (-step, 0),
        "right" => (step, 0),
        "up" => (0, -step),
        "down" => (0, step),
        _ => return None,
    })
}
