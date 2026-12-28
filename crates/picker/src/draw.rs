//! One window of the picker, drawn with GPUI. It shows one screen, or on X11 all.

use std::sync::Arc;

use sharecrab_linux::windows::Keyboard;
use gpui::{
    AnyView, App, Bounds, ContentMask, Context, Corners, CursorStyle, DispatchPhase, Entity, FocusHandle,
    Font, FontWeight, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Render, RenderImage, ScrollEvent, ShapedLine, SharedString, TextAlign,
    TextRun, Window, black, canvas, div, fill, point, prelude::*, px, rgb,
};

use crate::{
    Help,
    desk::{Area, Rect, Spot},
    look,
    open::keyboard,
    picking::{Picking, step},
    scene::{Lens, Scene, pixels, scene},
};

/// What all windows of the picker share.
pub struct Shared {
    pub picking: Picking,
    /// None when the screens go on under the windows.
    pub frames: Vec<Arc<RenderImage>>,
    pub accent: u32,
    pub font: &'static str,
    pub help: Help,
    /// This area is chosen and drawn on: the windows only show it, and then what is around it.
    pub stays: Option<Area>,
}

impl Shared {
    pub fn is_live(&self) -> bool {
        self.frames.is_empty()
    }

    fn colour(&self, spot: Spot) -> Option<[u8; 3]> {
        let spot = self.picking.desk.home(spot)?;
        let across = self.picking.desk.screens()[spot.screen].pixels.0 as usize;
        let from = (spot.y as usize * across + spot.x as usize) * 4;
        let pixel = self
            .frames
            .get(spot.screen)?
            .as_bytes(0)?
            .get(from..from + 3)?;
        Some([pixel[2], pixel[1], pixel[0]])
    }
}

/// A screen in a window.
#[derive(Clone, Copy)]
pub struct Part {
    pub screen: usize,
    /// Where it begins in the window, in the window's pixels.
    pub at: (i32, i32),
    /// How many of those one pixel of the screen is. GNOME's X server has pixels of its own.
    pub finer: f32,
}

impl Part {
    pub fn new(screen: usize, at: (i32, i32)) -> Self {
        Self {
            screen,
            at,
            finer: 1.,
        }
    }

    /// The pixels of the screen in one unit of the window.
    fn scale(&self, window: &Window) -> f32 {
        window.scale_factor() / self.finer
    }
}

pub struct Pane {
    shared: Entity<Shared>,
    pub parts: Vec<Part>,
    shown: Vec<Scene>,
    focus: FocusHandle,
    /// Held where no window manager gives it to the window.
    pub keyboard: Option<Keyboard>,
    /// What is drawn on, over the screen.
    pub over: Option<AnyView>,
}

impl Pane {
    pub fn new(
        shared: Entity<Shared>,
        parts: Vec<Part>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // A move on one screen does not draw the others anew.
        cx.observe_in(&shared, window, |pane, _, window, cx| {
            if pane.scenes(window, cx) != pane.shown {
                cx.notify();
            }
        })
        .detach();
        // The window went with its screen. The pictures do not fit any more, and
        // the last window must not leave a picker that nobody can end.
        cx.on_release(|pane, cx| cancel(&pane.shared, cx)).detach();
        Self {
            shared,
            parts,
            shown: Vec::new(),
            focus,
            keyboard: None,
            over: None,
        }
    }

    /// Asks where the pointer is. On X11 nothing tells it before the first move.
    pub fn find_pointer(&self, window: &Window, cx: &mut App) {
        let at = window.mouse_position();
        point_at(&self.shared, &self.parts, at, window, cx, |_, _| {});
    }

    /// Another program can take the keyboard while the person draws. A click brings it back.
    fn keep_keyboard(&mut self, window: &Window) {
        if self.keyboard.is_none() || window.is_window_active() {
            return;
        }
        // Given back first: the other program is the one that gets it in the end.
        drop(self.keyboard.take());
        match keyboard(window) {
            Ok(keyboard) => self.keyboard = Some(keyboard),
            Err(error) => log::warn!("the drawing has no keyboard: {error:#}"),
        }
    }

    fn scenes(&self, window: &Window, cx: &App) -> Vec<Scene> {
        let shared = self.shared.read(cx);
        if let Some(area) = shared.stays {
            // Bright until what is over it shows it.
            let desk = &shared.picking.desk;
            let shown = |part: &Part| desk.on_screen(area, part.screen).map(|_| desk.area_from(area, part.screen));
            let scene = |part| Scene {
                chosen: self.over.is_none().then(|| shown(part)).flatten(),
                ..Scene::default()
            };
            return self.parts.iter().map(scene).collect();
        }
        let one = |part: &Part| {
            let scene = scene(&shared.picking, part.screen, part.scale(window), |spot| {
                shared.colour(spot)
            });
            if shared.is_live() {
                scene.live()
            } else {
                scene
            }
        };
        self.parts.iter().map(one).collect()
    }
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.shown.is_empty() {
            // The next frame begins when the desktop has shown the first one.
            window.on_next_frame(|_, _| log::info!("a window of the picker shows its screen"));
        }
        self.shown = self.scenes(window, cx);
        let (scenes, parts) = (self.shown.clone(), self.parts.clone());
        let shared = self.shared.clone();
        let keys = self.shared.clone();
        let stays = shared.read(cx).stays.is_some();
        let pane = cx.entity();
        div()
            .size_full()
            .when(!self.shared.read(cx).is_live(), |pane| pane.bg(black()))
            .track_focus(&self.focus)
            .when(!stays, |pane| {
                pane.on_key_down(move |event, _, cx| key(&keys, event, cx))
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, cx| {
                        // (Each press, also one on what lies over the picture.)
                        window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture {
                                pane.update(cx, |pane, _| pane.keep_keyboard(window));
                            }
                        });
                        // Also while a drag is outside the window.
                        if !stays {
                            window.set_window_cursor_style(CursorStyle::Crosshair);
                        }
                        for (part, scene) in parts.iter().zip(&scenes) {
                            let brush = Brush::new(*part, &shared, window, cx);
                            // An area can go on over the edge of the screen, into the next one.
                            let bounds = brush.bounds(brush.screen);
                            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                                brush.scene(scene, window, cx);
                            });
                        }
                        if !stays {
                            listen(shared, parts, window);
                        }
                    },
                )
                .size_full(),
            )
            .children(
                self.over
                    .clone()
                    .map(|over| div().absolute().inset_0().child(over)),
            )
    }
}

pub fn cancel(shared: &Entity<Shared>, cx: &mut App) {
    shared.update(cx, |shared, cx| {
        shared.picking.cancel();
        cx.notify();
    });
}

fn key(shared: &Entity<Shared>, event: &KeyDownEvent, cx: &mut App) {
    let press = &event.keystroke;
    shared.update(cx, |shared, cx| {
        match press.key.as_str() {
            // Still down from the hotkey that opened the picker: not meant for it. (And one Esc is one step back.)
            "enter" | "f" | "d" if press.modifiers.modified() || event.is_held => return,
            "escape" if event.is_held => return,
            "escape" => shared.picking.back(),
            "enter" => shared.picking.take_whole(),
            "f" => shared.picking.take_screen(),
            "d" => shared.picking.switch_drawing(),
            key => match step(key, press.modifiers.shift) {
                Some(by) => shared.picking.arrow(by, press.modifiers.control),
                None => return,
            },
        }
        cx.notify();
    });
}

/// The mouse is at a place in the window. `then` is what it does there.
fn point_at(
    shared: &Entity<Shared>,
    parts: &[Part],
    at: gpui::Point<Pixels>,
    window: &Window,
    cx: &mut App,
    then: fn(&mut Picking, i32),
) {
    // The picking finds out which screen shows it.
    let Some(first) = parts.first() else {
        return;
    };
    let pixel = |units: Pixels, from: i32| {
        let along = f32::from(units) * window.scale_factor() - from as f32;
        // GPUI can turn pixel 7 into units that give 6.9999 here.
        (along / first.finer + 0.01).floor() as i32
    };
    let spot = Spot {
        screen: first.screen,
        x: pixel(at.x, first.at.0),
        y: pixel(at.y, first.at.1),
    };
    let scale = first.scale(window);
    shared.update(cx, |shared, cx| {
        let slack = pixels(look::CLICK_SLACK, scale);
        shared.picking.point(spot, slack);
        then(&mut shared.picking, slack);
        cx.notify();
    });
}

/// The mouse. During a drag its events come to the window where the drag
/// began, also from other screens.
fn listen(shared: Entity<Shared>, parts: Vec<Part>, window: &mut Window) {
    let turned = shared.clone();
    let act = move |at, window: &Window, cx: &mut App, then: fn(&mut Picking, i32)| {
        point_at(&shared, &parts, at, window, cx, then);
    };
    window.on_mouse_event({
        let act = act.clone();
        move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                act(event.position, window, cx, |_, _| {});
            }
        }
    });
    window.on_mouse_event({
        let act = act.clone();
        move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                act(event.position, window, cx, |picking, _| picking.press());
            } else if phase == DispatchPhase::Bubble && event.button == MouseButton::Right {
                act(event.position, window, cx, |picking, _| {
                    picking.press_right()
                });
            }
        }
    });
    window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble {
            let up = f32::from(event.delta.pixel_delta(px(1.)).y);
            let turn = i32::from(up > 0.) - i32::from(up < 0.);
            turned.update(cx, |shared, cx| {
                shared.picking.turn(turn);
                cx.notify();
            });
        }
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        match event.button {
            MouseButton::Left => act(event.position, window, cx, Picking::release),
            MouseButton::Right => act(event.position, window, cx, |picking, _| {
                picking.release_right()
            }),
            _ => {}
        }
    });
}

/// Draws one screen. It counts in the pixels of the picture and turns them into
/// GPUI's units, so that each comes to lie on one pixel of the screen.
struct Brush {
    /// Where the screen begins in the window.
    corner: gpui::Point<Pixels>,
    scale: f32,
    /// None when the screen goes on under it.
    frame: Option<Arc<RenderImage>>,
    screen: Rect,
    accent: u32,
    font: &'static str,
    help: Help,
    shared: Entity<Shared>,
}

impl Brush {
    fn new(part: Part, shared: &Entity<Shared>, window: &Window, cx: &App) -> Self {
        let state = shared.read(cx);
        let (width, height) = state.picking.desk.screens()[part.screen].pixels;
        let along = |pixels: i32| px(pixels as f32 / window.scale_factor());
        Self {
            corner: point(along(part.at.0), along(part.at.1)),
            scale: part.scale(window),
            frame: state.frames.get(part.screen).cloned(),
            screen: Rect::from_edges(0, 0, width as i32, height as i32),
            accent: state.accent,
            font: state.font,
            help: state.help.clone(),
            shared: shared.clone(),
        }
    }

    fn pixels(&self, units: f32) -> i32 {
        pixels(units, self.scale)
    }

    fn at(&self, x: i32, y: i32) -> gpui::Point<Pixels> {
        self.corner + point(px(x as f32 / self.scale), px(y as f32 / self.scale))
    }

    fn bounds(&self, part: Rect) -> Bounds<Pixels> {
        Bounds::from_corners(
            self.at(part.x, part.y),
            self.at(part.right(), part.bottom()),
        )
    }

    fn fill(&self, part: Rect, colour: impl Into<gpui::Background>, window: &mut Window) {
        window.paint_quad(fill(self.bounds(part), colour));
    }

    /// The part of the screen around `hole`, in four pieces.
    fn around(&self, hole: Rect, all: Rect, colour: gpui::Hsla, window: &mut Window) {
        let pieces = [
            Rect::from_edges(all.x, all.y, all.right(), hole.y),
            Rect::from_edges(all.x, hole.bottom(), all.right(), all.bottom()),
            Rect::from_edges(all.x, hole.y, hole.x, hole.bottom()),
            Rect::from_edges(hole.right(), hole.y, all.right(), hole.bottom()),
        ];
        for piece in pieces {
            if piece.width > 0 && piece.height > 0 {
                self.fill(piece, colour, window);
            }
        }
    }

    /// A frame of the given thickness inside the edge of `part`.
    fn frame(&self, part: Rect, thick: i32, colour: u32, window: &mut Window) {
        let hole = Rect::from_edges(
            part.x + thick,
            part.y + thick,
            (part.right() - thick).max(part.x + thick),
            (part.bottom() - thick).max(part.y + thick),
        );
        self.around(hole, part, rgb(colour).into(), window);
    }

    fn scene(&self, scene: &Scene, window: &mut Window, cx: &mut App) {
        if let Some(frame) = self.frame.clone() {
            let whole = self.bounds(self.screen);
            let painted = window.paint_image(whole, whole, Corners::default(), frame, 0, false);
            if let Err(error) = painted {
                log::error!("the picker cannot draw the screen: {error:#}");
            }
        }
        // GPUI draws what overlaps in the order in which it is painted.
        self.choice(scene, window);
        if let Some((x, y)) = scene.cross {
            self.cross(x, y, window);
        }
        if let Some(draws) = scene.help {
            let help = if draws { &self.help.drawing } else { &self.help.taking };
            self.help(help, window, cx);
        }
        // (Over the help: the area can be under it.)
        if let Some(size) = &scene.size {
            self.label(size.x, size.y, &size.text, window, cx);
        }
        if let Some(lens) = &scene.lens {
            self.lens(lens, window, cx);
        }
    }

    /// The dimmed screen and the chosen area in its frame.
    fn choice(&self, scene: &Scene, window: &mut Window) {
        let dim = black().opacity(if self.frame.is_some() {
            look::DIM
        } else {
            look::DIM_LIVE
        });
        let Some(chosen) = scene.chosen else {
            self.fill(self.screen, dim, window);
            return;
        };
        self.around(chosen, self.screen, dim, window);
        let line = self.pixels(look::FRAME);
        let outer = Rect::from_edges(
            chosen.x - line,
            chosen.y - line,
            chosen.right() + line,
            chosen.bottom() + line,
        );
        self.frame(outer, 2 * line, self.accent, window);
    }

    fn cross(&self, x: i32, y: i32, window: &mut Window) {
        let colour = rgb(look::CROSS).alpha(if self.frame.is_some() {
            1.
        } else {
            look::CROSS_LIVE
        });
        let (dot, thick) = (self.pixels(look::CROSS_DOT), self.pixels(look::CROSS_WIDTH));
        for left in (0..self.screen.width).step_by(2 * dot as usize) {
            let part = Rect::from_edges(left, y, left + dot, y + thick);
            self.fill(part, colour, window);
        }
        for top in (0..self.screen.height).step_by(2 * dot as usize) {
            let part = Rect::from_edges(x, top, x + thick, top + dot);
            self.fill(part, colour, window);
        }
    }

    fn lens(&self, lens: &Lens, window: &mut Window, cx: &mut App) {
        let Lens { at, cell, .. } = *lens;
        let line = self.pixels(look::LENS_LINE);
        let edge = Rect::from_edges(
            at.x - line,
            at.y - line,
            at.right() + line,
            at.bottom() + line,
        );
        self.fill(edge, rgb(look::LENS_FRAME), window);
        // What no screen shows is black.
        self.fill(at, black(), window);
        let half = look::LENS_PIXELS / 2;
        for down in 0..look::LENS_PIXELS {
            for across in 0..look::LENS_PIXELS {
                let spot = Spot {
                    x: lens.spot.x + across - half,
                    y: lens.spot.y + down - half,
                    ..lens.spot
                };
                let Some([red, green, blue]) = self.shared.read(cx).colour(spot) else {
                    continue;
                };
                let (x, y) = (at.x + across * cell, at.y + down * cell);
                let colour = u32::from_be_bytes([0, red, green, blue]);
                self.fill(
                    Rect::from_edges(x, y, x + cell, y + cell),
                    rgb(colour),
                    window,
                );
            }
        }
        for i in 1..look::LENS_PIXELS {
            let (x, y) = (at.x + i * cell, at.y + i * cell);
            let grid = rgb(look::LENS_GRID);
            self.fill(
                Rect::from_edges(x, at.y, x + line, at.bottom()),
                grid,
                window,
            );
            self.fill(
                Rect::from_edges(at.x, y, at.right(), y + line),
                grid,
                window,
            );
        }
        let (x, y) = (at.x + half * cell, at.y + half * cell);
        let middle = Rect::from_edges(x, y, x + cell + line, y + cell + line);
        self.frame(middle, line, look::LENS_FRAME, window);
        self.label(lens.note.x, lens.note.y, &lens.note.text, window, cx);
    }

    /// The help in the middle of the top, in as many lines as it needs.
    fn help(&self, help: &[&str], window: &mut Window, cx: &mut App) {
        let room = self.screen.width - 2 * self.pixels(look::EDGE);
        let mut lines: Vec<String> = Vec::new();
        for part in help {
            let longer = lines
                .last()
                .map(|line| format!("{line}{}{part}", look::HELP_BETWEEN));
            match longer.filter(|line| self.label_size(&self.shape(line, window)).0 <= room) {
                Some(longer) => *lines.last_mut().expect("it was made longer") = longer,
                None => lines.push((*part).to_owned()),
            }
        }
        let mut y = self.pixels(look::HELP_TOP);
        for line in lines {
            let (width, height) = self.label_size(&self.shape(&line, window));
            self.label((self.screen.width - width) / 2, y, &line, window, cx);
            y += height;
        }
    }

    fn shape(&self, text: &str, window: &Window) -> ShapedLine {
        let font = Font {
            weight: FontWeight::SEMIBOLD,
            ..gpui::font(self.font)
        };
        let run = TextRun {
            len: text.len(),
            font,
            color: rgb(look::LABEL_TEXT).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = SharedString::from(text.to_owned());
        window
            .text_system()
            .shape_line(text, px(look::TEXT), &[run], None)
    }

    /// The size of the box around a line of text, in pixels.
    fn label_size(&self, line: &ShapedLine) -> (i32, i32) {
        (
            self.pixels(f32::from(line.width()) + 2. * look::LABEL_PAD_X),
            self.pixels(look::TEXT_LINE + 2. * look::LABEL_PAD_Y),
        )
    }

    /// A line of text in a dark box, moved so that all of it is on the screen.
    fn label(&self, x: i32, y: i32, text: &str, window: &mut Window, cx: &mut App) {
        let line = self.shape(text, window);
        let (width, height) = self.label_size(&line);
        let x = x.min(self.screen.width - width).max(0);
        let y = y.min(self.screen.height - height).max(0);
        let back = Rect::from_edges(x, y, x + width, y + height);
        self.fill(back, rgb(look::LABEL_BACK), window);
        let inside = point(px(look::LABEL_PAD_X), px(look::LABEL_PAD_Y));
        let height = px(look::TEXT_LINE);
        let at = self.at(x, y) + inside;
        if let Err(error) = line.paint(at, height, TextAlign::Left, None, window, cx) {
            log::error!("the picker cannot draw its text: {error:#}");
        }
    }
}
