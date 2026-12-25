//! What opens in a window (a menu, a panel, a tip) stays on the screen where it opened, also in a window that
//! lies over several screens. The lowest edge of such a window can be below the end of one of them.

use gpui::{point, px, AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, Point, Window, WindowId};
use std::cell::RefCell;

thread_local! {
    /// The window that lies over several screens, and where these are in it. There is one at a time.
    static OVER: RefCell<Option<(WindowId, Vec<Bounds<Pixels>>)>> = const { RefCell::new(None) };
}

/// This window shows these screens. Any other window counts as being on one.
pub fn lies_over(window: &Window, screens: Vec<Bounds<Pixels>>) {
    OVER.set(Some((window.window_handle().window_id(), screens)));
}

/// The part of the window that can be seen around this point: a screen, or all of the window.
pub fn room(window: &Window, at: Point<Pixels>) -> Bounds<Pixels> {
    let whole = Bounds { origin: Point::default(), size: window.viewport_size() };
    let id = window.window_handle().window_id();
    let screen = OVER.with_borrow(|over| over.as_ref().filter(|(of, _)| *of == id)?.1.iter().find(|s| s.contains(&at)).copied());
    screen.map_or(whole, |s| s.intersect(&whole))
}

/// Something that opened at `at`, and how far it stays from the screen's edge.
pub fn stays(at: Point<Pixels>, edge: Pixels, child: impl IntoElement) -> Stays {
    Stays { at, edge: Some(edge), child: child.into_any_element() }
}

/// Something beside the pointer: without room below, it goes above it.
pub fn stays_beside(pointer: Point<Pixels>, child: impl IntoElement) -> Stays {
    Stays { at: pointer, edge: None, child: child.into_any_element() }
}

pub struct Stays {
    at: Point<Pixels>,
    edge: Option<Pixels>,
    child: AnyElement,
}

/// How far it moves to be inside. Its beginning counts when it's larger than the room.
fn moves(b: Bounds<Pixels>, room: Bounds<Pixels>, at: Point<Pixels>, edge: Option<Pixels>) -> Point<Pixels> {
    let gap = edge.unwrap_or_default();
    let along = |from: Pixels, to: Pixels, first: Pixels, last: Pixels| if to > last { (last - gap - to).max(first + gap - from) } else { px(0.0) };
    let x = along(b.left(), b.right(), room.left(), room.right());
    let above = edge.is_none() && b.bottom() > room.bottom() && at.y - b.size.height >= room.top();
    let y = if above { at.y - b.bottom() } else { along(b.top(), b.bottom(), room.top(), room.bottom()) };
    point(x.min(px(0.0)), y.min(px(0.0))).map(|v| v.round())
}

impl Element for Stays {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let by = moves(bounds, room(window, self.at), self.at, self.edge);
        window.with_element_offset(by, |window| self.child.prepaint(window, cx));
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) }
    }

    #[test]
    fn a_panel_goes_up_to_stay_on_a_lower_screen() {
        let (low, at) = (bounds(0.0, 0.0, 1920.0, 1080.0), point(px(500.0), px(1002.0)));
        let by = |x, y, h| moves(bounds(x, y, 300.0, h), low, at, Some(px(8.0)));
        assert_eq!(by(500.0, 952.0, 480.0), point(px(0.0), px(1080.0 - 8.0 - 480.0 - 952.0)));
        assert_eq!(by(500.0, 500.0, 480.0), Point::default(), "it has room");
        assert_eq!(by(1700.0, 500.0, 480.0), point(px(-88.0), px(0.0)), "nor onto the screen beside it");
        assert_eq!(by(500.0, 20.0, 1200.0), point(px(0.0), px(-12.0)), "too large: its beginning can be seen");
    }

    #[test]
    fn a_tip_goes_above_the_pointer() {
        let (low, pointer) = (bounds(0.0, 0.0, 1920.0, 1080.0), point(px(500.0), px(1060.0)));
        let by = moves(bounds(501.0, 1061.0, 200.0, 44.0), low, pointer, None);
        assert_eq!(by, point(px(0.0), px(-45.0)));
    }
}
