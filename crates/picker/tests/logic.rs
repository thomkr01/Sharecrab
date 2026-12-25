//! The picker without a window: what is chosen, what each screen shows, and
//! which pixels come back.

use sharecrab_linux::{Place, Screen};
use sharecrab_picker::{
    desk::{Area, Desk, Rect, Spot, apart},
    picking::{End, Picking, step},
    scene::{Scene, scene},
};

const SLACK: i32 = 3;

fn screen(name: &str, (x, y): (i32, i32), units: (u32, u32), pixels: (u32, u32)) -> Screen {
    let (width, height) = units;
    Screen {
        name: name.into(),
        place: Place {
            x,
            y,
            width,
            height,
        },
        pixels,
    }
}

/// A screen with a scale of 1, and right of it one with 2.
fn mixed() -> Vec<Screen> {
    vec![
        screen("plain", (0, 0), (100, 80), (100, 80)),
        screen("fine", (100, 0), (100, 80), (200, 160)),
    ]
}

fn one() -> Vec<Screen> {
    vec![screen("one", (0, 0), (1000, 800), (1000, 800))]
}

fn at(screen: usize, x: i32, y: i32) -> Spot {
    Spot { screen, x, y }
}

fn area(screen: usize, x: i32, y: i32, width: i32, height: i32) -> Area {
    let part = Rect {
        x,
        y,
        width,
        height,
    };
    Area { screen, part }
}

fn dragged(screens: Vec<Screen>, from: Spot, to: Spot) -> Picking {
    let mut picking = Picking::new(screens, Vec::new());
    picking.point(from, SLACK);
    picking.press();
    picking.point(to, SLACK);
    picking
}

fn shown(picking: &Picking, screen: usize, scale: f32) -> Scene {
    scene(picking, screen, scale, |_| Some([255, 122, 88]))
}

/// Every pixel of every screen is different, also from its neighbour in blue.
fn frames(screens: &[Screen]) -> Vec<Vec<u8>> {
    let frame = |(index, screen): (usize, &Screen)| {
        let (width, height) = screen.pixels;
        let pixel = |i: u32| [(i % 251) as u8, (i / 251) as u8, index as u8 * 100 + 50, 0];
        (0..width * height).flat_map(pixel).collect()
    };
    screens.iter().enumerate().map(frame).collect()
}

/// The pixel of a frame as the cut picture must have it.
fn pixel(frames: &[Vec<u8>], screens: &[Screen], spot: Spot) -> [u8; 4] {
    let across = screens[spot.screen].pixels.0 as i32;
    let from = (spot.y * across + spot.x) as usize * 4;
    let pixel = &frames[spot.screen][from..from + 4];
    [pixel[2], pixel[1], pixel[0], 255]
}

fn cut(screens: Vec<Screen>, area: Area) -> (image::RgbaImage, Vec<Vec<u8>>) {
    let frames = frames(&screens);
    let borrowed: Vec<&[u8]> = frames.iter().map(Vec::as_slice).collect();
    (Desk::new(screens).cut(area, &borrowed), frames)
}

#[test]
fn a_drag_takes_both_corner_pixels_in_every_direction() {
    for (from, to) in [
        ((10, 20), (409, 319)),
        ((409, 319), (10, 20)),
        ((10, 319), (409, 20)),
    ] {
        let mut picking = dragged(one(), at(0, from.0, from.1), at(0, to.0, to.1));
        picking.release(SLACK);
        assert_eq!(picking.end(), Some(End::Chosen(area(0, 10, 20, 400, 300))));
    }
}

#[test]
fn a_drag_ends_at_the_edge_of_the_desktop() {
    let picking = dragged(one(), at(0, 900, 700), at(0, 5000, 5000));
    assert_eq!(picking.area(), Some(area(0, 900, 700, 100, 100)));
}

#[test]
fn the_edge_of_a_screen_beside_a_larger_one_is_its_last_pixel() {
    let screens = vec![
        screen("low", (0, 0), (100, 80), (100, 80)),
        screen("high", (100, 0), (100, 120), (100, 120)),
    ];
    let from = at(0, 10, 20);
    let picking = dragged(screens.clone(), from, at(0, 60, 80));
    assert_eq!(picking.area(), Some(area(0, 10, 20, 51, 60)));
    // On to the other screen, the area is as large as the drag.
    let picking = dragged(screens, from, at(0, 150, 110));
    assert_eq!(picking.area(), Some(area(0, 10, 20, 141, 91)));
}

#[test]
fn a_click_takes_the_front_window_or_else_everything() {
    let window = |x, y, width, height| Place {
        x,
        y,
        width,
        height,
    };
    let windows = vec![window(100, 100, 200, 100), window(50, 50, 2000, 300)];
    let click = |x, y| {
        let mut picking = Picking::new(one(), windows.clone());
        picking.point(at(0, x, y), SLACK);
        picking.press();
        picking.point(at(0, x + 3, y), SLACK);
        picking.release(SLACK);
        picking.end()
    };
    assert_eq!(
        click(150, 150),
        Some(End::Chosen(area(0, 100, 100, 200, 100)))
    );
    // The part of the window that lies outside the screen is not there.
    assert_eq!(click(60, 60), Some(End::Chosen(area(0, 50, 50, 950, 300))));
    assert_eq!(click(5, 5), Some(End::Chosen(area(0, 0, 0, 1000, 800))));
}

#[test]
fn escape_calls_off_the_drag_first_and_then_the_picker() {
    let mut picking = dragged(one(), at(0, 10, 10), at(0, 200, 200));
    picking.back();
    assert_eq!((picking.end(), picking.area()), (None, None));
    // The button is still down, and its release must not choose anything.
    picking.point(at(0, 210, 210), SLACK);
    picking.release(SLACK);
    assert_eq!(picking.end(), None);
    picking.back();
    assert_eq!(picking.end(), Some(End::Cancelled));
}

#[test]
fn the_wheel_takes_the_area_of_a_drag() {
    let turned = |wheel, to, turn| {
        let mut picking = dragged(one(), at(0, 10, 20), to).with_wheel(wheel);
        picking.turn(turn);
        // The button goes up later, and that must not choose another area.
        picking.point(at(0, 500, 500), SLACK);
        (picking.end(), picking.turned())
    };
    let to = at(0, 409, 319);
    let taken = Some(End::Chosen(area(0, 10, 20, 400, 300)));
    assert_eq!(turned(true, to, -1), (taken, Some(-1)));
    assert_eq!(turned(true, to, 1), (taken, Some(1)));
    assert_eq!(turned(true, to, 0), (None, None), "sideways");
    assert_eq!(turned(false, to, -1), (None, None), "not offered");
    assert_eq!(turned(true, at(0, 24, 319), -1), (None, None), "too small");
    let mut picking = Picking::new(one(), Vec::new()).with_wheel(true);
    picking.point(at(0, 10, 10), SLACK);
    picking.turn(-1);
    assert_eq!((picking.end(), picking.turned()), (None, None), "no drag");
}

#[test]
fn the_first_end_counts() {
    let mut picking = dragged(one(), at(0, 10, 10), at(0, 200, 200));
    picking.release(SLACK);
    picking.cancel();
    assert_eq!(picking.end(), Some(End::Chosen(area(0, 10, 10, 191, 191))));
}

#[test]
fn enter_takes_all_screens_in_the_finest_pixels() {
    let mut picking = Picking::new(mixed(), Vec::new());
    picking.take_whole();
    assert_eq!(picking.end(), Some(End::Chosen(area(1, -200, 0, 400, 160))));
}

#[test]
fn one_key_takes_the_screen_that_is_pointed_at() {
    let mut picking = Picking::new(mixed(), Vec::new());
    picking.take_screen();
    assert_eq!(picking.end(), None);
    picking.point(at(1, 50, 60), SLACK);
    picking.take_screen();
    assert_eq!(picking.end(), Some(End::Chosen(area(1, 0, 0, 200, 160))));
}

#[test]
fn a_click_tells_which_window_it_took() {
    let window = |x| Place {
        x,
        y: 0,
        width: 50,
        height: 50,
    };
    let clicked = |x| {
        let mut picking = Picking::new(one(), vec![window(0), window(100)]);
        picking.point(at(0, x, 10), SLACK);
        picking.press();
        picking.release(SLACK);
        picking.clicked()
    };
    assert_eq!(
        (clicked(110), clicked(10), clicked(70)),
        (Some(1), Some(0), None)
    );
}

#[test]
fn the_right_button_counts_only_if_it_went_down_here() {
    let mut picking = Picking::new(one(), Vec::new());
    picking.point(at(0, 5, 5), SLACK);
    picking.release_right();
    assert_eq!(picking.end(), None);
    picking.press_right();
    picking.release_right();
    assert_eq!(picking.end(), Some(End::Cancelled));
}

#[test]
fn a_colour_needs_the_press_too() {
    let mut picking = Picking::one_pixel(one());
    picking.point(at(0, 5, 6), SLACK);
    picking.release(SLACK);
    assert_eq!(picking.end(), None);
    picking.press();
    picking.release(SLACK);
    assert_eq!(picking.end(), Some(End::Chosen(area(0, 5, 6, 1, 1))));
}

#[test]
fn arrow_keys_shape_and_move_the_area() {
    let mut picking = dragged(one(), at(0, 10, 10), at(0, 19, 19));
    picking.arrow((1, 0), false);
    picking.arrow((0, -10), false);
    assert_eq!(picking.area(), Some(area(0, 10, 9, 11, 2)));
    picking.arrow((10, 10), true);
    assert_eq!(picking.area(), Some(area(0, 20, 19, 11, 2)));
    // The mouse goes on from there, and does not jump back.
    picking.point(at(0, 20, 19), SLACK);
    assert_eq!(picking.spot(), Some(at(0, 31, 19)));
    // At the edge the area stops and keeps its size.
    let before = picking.area().unwrap().part;
    for _ in 0..200 {
        picking.arrow((-10, 0), true);
    }
    let after = picking.area().unwrap().part;
    assert_eq!((after.width, after.height), (before.width, before.height));
    assert_eq!(after.x, 0);
}

#[test]
fn an_area_reaches_the_edge_whichever_corner_leads() {
    for (from, to) in [(15, 40), (40, 15)] {
        let mut picking = dragged(one(), at(0, from, 10), at(0, to, 30));
        for _ in 0..3 {
            picking.arrow((-10, 0), true);
        }
        assert_eq!(picking.area(), Some(area(0, 0, 10, 26, 21)));
    }
}

#[test]
fn keys_lead_to_a_screen_with_another_scale_and_the_spot_stays_there() {
    let mut picking = Picking::new(mixed(), Vec::new());
    picking.point(at(0, 95, 10), SLACK);
    for _ in 0..3 {
        picking.arrow((10, 0), false);
    }
    let led = picking.spot();
    assert_eq!(led, Some(at(1, 31, 21)));
    picking.point(at(0, 95, 10), SLACK);
    assert_eq!(picking.spot(), led);
}

#[test]
fn an_area_made_with_keys_is_not_a_click() {
    let mut picking = dragged(one(), at(0, 10, 10), at(0, 10, 10));
    picking.arrow((1, 0), false);
    picking.release(SLACK);
    assert_eq!(picking.end(), Some(End::Chosen(area(0, 10, 10, 2, 1))));
}

#[test]
fn a_trembling_mouse_keeps_the_place_of_the_keys_and_a_move_does_not() {
    let mut picking = Picking::new(one(), Vec::new());
    picking.arrow((1, 0), false);
    assert_eq!(
        picking.spot(),
        None,
        "nothing to move before the pointer is known"
    );
    picking.point(at(0, 50, 50), SLACK);
    picking.arrow((10, 0), false);
    picking.point(at(0, 51, 50), SLACK);
    assert_eq!(picking.spot(), Some(at(0, 61, 50)));
    picking.point(at(0, 80, 50), SLACK);
    assert_eq!(picking.spot(), Some(at(0, 80, 50)));
}

#[test]
fn keys_have_their_steps() {
    assert_eq!(step("left", false), Some((-1, 0)));
    assert_eq!(step("down", true), Some((0, 10)));
    assert_eq!(step("a", false), None);
}

#[test]
fn a_spot_belongs_to_the_screen_that_shows_it() {
    let desk = Desk::new(mixed());
    assert_eq!(desk.home(at(0, 100, 10)), Some(at(1, 1, 21)));
    assert_eq!(desk.home(at(1, -1, 10)), Some(at(0, 99, 5)));
    assert_eq!(desk.home(at(0, 10, 90)), None);
}

#[test]
fn a_drag_over_two_scales_is_the_same_area_on_both() {
    let picking = dragged(mixed(), at(0, 90, 10), at(0, 109, 19));
    let left = shown(&picking, 0, 1.).chosen;
    let right = shown(&picking, 1, 2.).chosen;
    // Each side goes on where the other screen begins, so no frame is drawn there.
    assert_eq!(left, Some(Rect::from_edges(90, 10, 110, 20)));
    assert_eq!(right, Some(Rect::from_edges(-20, 20, 20, 40)));
}

#[test]
fn each_screen_shows_only_its_own_part() {
    let mut picking = Picking::new(mixed(), Vec::new());
    assert!(shown(&picking, 0, 1.).help.is_some() && shown(&picking, 1, 2.).help.is_some());
    picking.point(at(1, 50, 60), SLACK);
    let (left, right) = (shown(&picking, 0, 1.), shown(&picking, 1, 2.));
    assert_eq!((left.cross, left.lens, left.help), (None, None, None));
    assert_eq!((right.cross, right.help), (Some((50, 60)), Some(false)));
    // Places are counted over the desktop, in the pixels of this screen.
    assert_eq!(right.lens.unwrap().note.text, "X: 250 Y: 60  #FF7A58");
}

#[test]
fn the_size_label_says_what_comes_back() {
    let picking = dragged(mixed(), at(0, 90, 40), at(0, 109, 49));
    let (left, right) = (shown(&picking, 0, 1.), shown(&picking, 1, 2.));
    let note = left.size.unwrap();
    assert_eq!((note.x, note.y), (90, 8));
    assert_eq!(note.text, "X: 90 Y: 40 W: 40 H: 20");
    assert_eq!((right.size, right.cross), (None, None));
    assert_eq!(picking.desk.cut_size(picking.area().unwrap()), (40, 20));
}

#[test]
fn the_size_label_stays_on_the_screen() {
    let label = |top, bottom| {
        let picking = dragged(one(), at(0, 300, top), at(0, 400, bottom));
        shown(&picking, 0, 1.).size.unwrap().y
    };
    // Above the area, below it, or in it.
    assert_eq!(label(100, 200), 68);
    assert_eq!(label(10, 200), 205);
    assert_eq!(label(10, 790), 14);
}

#[test]
fn the_magnifier_turns_to_the_side_with_room() {
    let mut picking = Picking::new(one(), Vec::new());
    picking.point(at(0, 100, 100), SLACK);
    let lens = shown(&picking, 0, 1.).lens.unwrap();
    assert_eq!(lens.at, Rect::from_edges(120, 120, 270, 270));
    assert_eq!((lens.note.x, lens.note.y), (120, 274));
    picking.point(at(0, 990, 790), SLACK);
    let lens = shown(&picking, 0, 1.).lens.unwrap();
    assert_eq!(lens.at, Rect::from_edges(820, 580, 970, 730));
    // The text is under it, inside the screen.
    assert!(lens.note.y + 28 <= 800, "{lens:?}");
    let large = shown(&picking, 0, 1.5).lens.unwrap();
    assert_eq!((large.cell, large.at.width), (15, 225));
}

#[test]
fn a_cut_has_exactly_the_pixels_of_the_screen() {
    let (screens, area) = (one(), area(0, 123, 45, 67, 89));
    let (image, frames) = cut(screens.clone(), area);
    assert_eq!(image.dimensions(), (67, 89));
    for (x, y, found) in image.enumerate_pixels() {
        let spot = at(0, 123 + x as i32, 45 + y as i32);
        assert_eq!(found.0, pixel(&frames, &screens, spot));
    }
}

#[test]
fn a_cut_over_two_scales_keeps_the_fine_pixels() {
    let screens = mixed();
    let (image, frames) = cut(screens.clone(), area(0, 90, 10, 20, 10));
    assert_eq!(image.dimensions(), (40, 20));
    for (x, y, found) in image.enumerate_pixels() {
        let (x, y) = (x as i32, y as i32);
        let spot = if x < 20 {
            at(0, 90 + x / 2, 10 + y / 2)
        } else {
            at(1, x - 20, 20 + y)
        };
        assert_eq!(found.0, pixel(&frames, &screens, spot), "at {x},{y}");
    }
}

#[test]
fn a_scale_between_whole_numbers_loses_no_pixel() {
    // 2560 pixels at 1.5 are 1706.67 units, and the desktop says 1706.
    let screens = vec![
        screen("fine", (0, 0), (1706, 960), (2560, 1440)),
        screen("same", (1706, 0), (1280, 720), (1920, 1080)),
    ];
    let desk = Desk::new(screens.clone());
    let picking = dragged(screens.clone(), at(0, 2500, 0), at(0, 2559, 1439));
    assert_eq!(picking.area(), Some(area(0, 2500, 0, 60, 1440)));
    // The neighbour has the same scale, so it is copied and not made larger.
    let across = area(0, 2500, 100, 120, 50);
    assert_eq!(desk.cut_size(across), (120, 50));
    let (image, frames) = cut(screens.clone(), across);
    let start = desk.on_screen(across, 1).unwrap();
    for x in 0..start.width {
        let found = image.get_pixel(120 - start.width as u32 + x as u32, 7).0;
        assert_eq!(found, pixel(&frames, &screens, at(1, x, start.y + 7)));
    }
}

/// Each pair of screens touches in units, but the desktop rounded the size of
/// the first one down or up.
#[test]
fn screens_that_touch_have_no_gap_and_no_overlap() {
    for units in [1706, 1707] {
        for scale in [1, 2] {
            let fine = 1280 * scale;
            let screens = vec![
                screen("one", (0, 0), (units, 20), (2560, 30)),
                screen("two", (units as i32, 0), (units, 20), (2560, 30)),
                screen(
                    "three",
                    (2 * units as i32, 0),
                    (1280, 20),
                    (fine, 20 * scale),
                ),
            ];
            let desk = Desk::new(screens.clone());
            // The last column of the first screen is its own, and not enlarged.
            let last = area(0, 2550, 5, 10, 10);
            let (image, frames) = cut(screens.clone(), last);
            assert_eq!(image.dimensions(), (10, 10));
            for (x, y, found) in image.enumerate_pixels() {
                let spot = at(0, 2550 + x as i32, 5 + y as i32);
                assert_eq!(found.0, pixel(&frames, &screens, spot), "at {x},{y}");
            }
            // The red of the test pixels names the screen, and black has none.
            let (image, _) = cut(screens, desk.whole());
            let row: Vec<_> = (0..image.width())
                .map(|x| image.get_pixel(x, 3)[0])
                .collect();
            assert!(row.iter().all(|red| *red > 0), "{units} {scale}");
            assert!(row.is_sorted(), "{units} {scale}");
        }
    }
}

#[test]
fn half_a_coarse_pixel_at_the_edge_of_a_cut_is_not_black() {
    let screens = mixed();
    for (left, top) in [(-1, 0), (-3, 5), (-4, 7)] {
        let (image, frames) = cut(screens.clone(), area(1, left, top, 10, 9));
        assert_eq!(image.dimensions(), (10, 9));
        for (x, y, found) in image.enumerate_pixels() {
            let (x, y) = (x as i32 + left, y as i32 + top);
            let spot = if x < 0 {
                at(0, 100 + x.div_euclid(2), y / 2)
            } else {
                at(1, x, y)
            };
            assert_eq!(found.0, pixel(&frames, &screens, spot), "at {x},{y}");
        }
    }
}

#[test]
fn a_monitor_that_shows_the_same_as_another_counts_once() {
    let place = |x, width| Place {
        x,
        y: 0,
        width,
        height: 100,
    };
    assert_eq!(
        apart(&[place(0, 50), place(0, 100), place(100, 100)]),
        [1, 2]
    );
    assert_eq!(apart(&[place(0, 100), place(0, 100)]), [0]);
}

#[test]
fn what_no_screen_shows_is_black() {
    let screens = vec![
        screen("tall", (0, 0), (10, 20), (10, 20)),
        screen("low", (10, 0), (10, 10), (10, 10)),
    ];
    let whole = Desk::new(screens.clone()).whole();
    let (image, _) = cut(screens, whole);
    assert_eq!(image.dimensions(), (20, 20));
    assert_eq!(image.get_pixel(15, 15).0, [0, 0, 0, 255]);
    assert_ne!(image.get_pixel(15, 5).0, [0, 0, 0, 255]);
}

#[test]
fn drawing_is_switched_on_and_off() {
    let mut picking = dragged(one(), at(0, 10, 20), at(0, 409, 319));
    picking.switch_drawing();
    assert!(!picking.draws(), "not offered");
    let mut picking = picking.with_drawing(Some(false)).with_wheel(true);
    assert!(!picking.draws());
    picking.switch_drawing();
    assert!(picking.draws());
    assert_eq!(shown(&picking, 0, 1.).help, Some(true));
    picking.turn(-1);
    assert!(!picking.draws(), "the page is scrolled instead");
}
