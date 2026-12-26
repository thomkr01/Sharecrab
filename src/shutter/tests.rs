//! What the shutter covers, on every system the same.

use super::{is_over, loading, pose, Pose, Start, FADES, HURRIES, LOADING_FRAMES, OPENS, RATE, RIM, SPINS, SWUNG, TURNS};
use crate::icons::{banner_back, theme, Turning};
use crate::sys::shutter::picture;

/// The C of the setup's card at 100 %, at one of its pictures.
fn card(frame: usize) -> Start {
    Start { at: (45.0, -28.0), half: 27.0, frame: frame as f32, card: [-260.0, -125.0, 260.0, 125.0] }
}

/// One picture of a screen.
const ONE: f32 = 1.0 / RATE;
const SIZES: [(u32, u32); 4] = [(1180, 760), (560, 380), (380, 900), (2560, 1040)];

/// How many pixels the blades alone leave open, without the card behind them.
fn open(poses: &[Pose]) -> Vec<usize> {
    let bare: Vec<_> = poses.iter().map(|p| Pose { place: [p.place[0], p.place[1], p.place[2], 0.0], loading: [0.0; 4], ..*p }).collect();
    picture(&bare, &image::RgbaImage::new(1, 1)).unwrap().iter().map(|picture| picture.pixels().filter(|p| p[3] < 255).count()).collect()
}

#[test]
fn it_covers_the_window_and_clears_it() {
    // Closed: while it waits, and at the moment it opens. On the card it took over at any picture.
    for (size, frame) in SIZES.into_iter().zip([0, 66, 75, 140]) {
        let start = card(frame);
        let opens = start.closes() + 0.7;
        let closed = [0.1, 0.4, 0.6].map(|t| pose(size, 0.0, &start, start.closes() + t, None));
        assert_eq!(open(&closed), [0; 3], "{size:?}");
        assert_eq!(open(&[pose(size, 0.0, &start, opens, Some(opens))]), [0], "{size:?}");
        let clear = &picture(&[pose(size, 0.0, &start, opens + OPENS, Some(opens))], &image::RgbaImage::new(1, 1)).unwrap()[0];
        assert!(clear.pixels().all(|p| p[3] == 0), "a blade is left: {size:?}");
    }
}

#[test]
fn it_is_closed_in_the_picture_in_which_the_window_has_its_size() {
    for (size, frame) in SIZES.into_iter().zip([50, 66, 87, 140]) {
        let start = card(frame);
        let closes = start.closes();
        let at = |pictures: i32| pose(size, 0.0, &start, closes + pictures as f32 * ONE, Some(closes));
        let whole = |p: &Pose| p.card == [0.0, 0.0, size.0 as f32, size.1 as f32];
        assert!(!whole(&at(-1)) && whole(&at(0)), "{size:?}");
        let middle = |p: &Pose| {
            // (The corners outside of the card don't count.)
            let small = Pose { frame: [200.0, 200.0, p.frame[2], 0.0], card: [0.0, 0.0, 200.0, 200.0], ..*p };
            open(&[small])[0]
        };
        assert!(middle(&at(-3)) > 0 && middle(&at(-1)) > 0, "closed before the window has its size: {size:?}");
        assert_eq!(open(&[at(0)]), [0], "open somewhere: {size:?}");
        let after: Vec<_> = (0..12).map(|i| middle(&at(i * 3))).collect();
        assert!(after.is_sorted() && *after.last().unwrap() > 0, "{size:?}: {after:?}");
    }
}

#[test]
fn it_begins_only_out_of_the_turning_c_and_never_stands_still() {
    let mut longest = 0.0f32;
    for frame in 0..LOADING_FRAMES {
        let start = card(frame);
        let waits = start.waits();
        longest = longest.max(waits);
        let taken = start.taken().0;
        assert!((SPINS[0] - 0.01..=SPINS[1] + 0.01).contains(&taken), "{frame}: {taken}");
        let turned = |t: f32| pose((1180, 760), 0.0, &start, t, None).blades[1];
        let mut t = waits;
        while t < start.closes() + 1.0 {
            let speed = (turned(t + 0.005) - turned(t)) / 0.005;
            assert!(speed > if t < start.closes() { TURNS * 0.95 } else { 35.0 }, "{frame}: {speed} degrees a second at {t}");
            t += 0.01;
        }
    }
    assert_eq!(longest, HURRIES);
}

#[test]
fn its_first_picture_is_the_one_on_the_card() {
    let mut turning = Turning::new();
    for frame in [0, 40, 66, 120] {
        let start = card(frame);
        let (size, side) = ((520, 250), start.pixels());
        let c = turning.picture(start.picture(0.0), side);
        let is = &picture(&[pose(size, 0.0, &start, 0.0, None)], &c).unwrap()[0];
        let mut was = banner_back(theme(), size.0, size.1);
        let (left, top) = (260 + 45 - side / 2, 125 - 28 - side / 2);
        for (x, y, c) in c.enumerate_pixels() {
            let to = was.get_pixel_mut(left + x, top + y);
            for v in 0..3 {
                to[v] = c[v] + (u32::from(to[v]) * u32::from(255 - c[3]) / 255) as u8;
            }
        }
        // (Where it's clear, the card is seen through it.)
        let over = |a: u8, clear: u8, b: u8| a.saturating_add((u32::from(b) * u32::from(255 - clear) / 255) as u8);
        let most = is.pixels().zip(was.pixels()).map(|(a, b)| (0..3).map(|v| over(a[v], a[3], b[v]).abs_diff(b[v])).max().unwrap()).max().unwrap();
        assert!(is.pixels().filter(|p| p[3] == 255).count() as f32 > start.half * start.half, "the C is on it");
        assert!(most <= 5, "{frame}: {most}");
    }
}

#[test]
fn its_blades_are_where_the_cards_are() {
    let mut turning = Turning::new();
    let side = 200;
    for frame in (0..LOADING_FRAMES).step_by(5) {
        let start = Start { at: (0.0, 0.0), half: side as f32 / 2.0, frame: frame as f32, card: [-100.0, -100.0, 100.0, 100.0] };
        let mut pose = pose((side, side), 0.0, &start, 0.0, None);
        pose.loading = [0.0; 4];
        let was = turning.picture(frame, side);
        let is = &picture(&[pose], &was).unwrap()[0];
        // (A shadow alone covers less than half.)
        let other = is.pixels().zip(was.pixels()).filter(|(a, b)| (a[3] > 127) != (b[3] > 190)).count();
        let all = std::f32::consts::PI * (side as f32 / 2.0 * RIM).powi(2);
        assert!((other as f32) < all * 0.08, "{frame}: {other} of {all}");
    }
}

#[test]
fn the_blades_turn_without_a_jump() {
    for frame in 0..LOADING_FRAMES {
        let start = card(frame);
        let closes = start.closes();
        let speeds = |opens: Option<f32>| -> Vec<f32> {
            let turned = |i: i32| pose((1180, 760), 0.0, &start, i as f32 * ONE, opens).blades[1];
            (-12..480).map(|i| (turned(i + 1) - turned(i)) * RATE).collect()
        };
        let all = [closes, closes + 0.3, closes + 5.0].map(|opens| speeds(Some(opens)));
        // Degrees a second, from one picture to the next. (The animation on the card itself has up to 19.)
        let most = all.iter().flat_map(|speeds| speeds.windows(2)).map(|s| (s[1] - s[0]).abs()).fold(0.0, f32::max);
        assert!(most < 30.0, "{frame}: {most}");
        // Once the work is done it only goes forward, but for a swing that has begun: that goes on no faster.
        let least = all[0][12..].iter().copied().fold(f32::MAX, f32::min);
        let allowed = match frame as f32 {
            // (What it had at the end of the work, give or take a picture.)
            f if f < SWUNG => all[0][11].min(0.0) - 5.0,
            f if f < SPINS[0] => -40.0,
            _ => -0.01,
        };
        assert!(least >= allowed, "{frame}: {least}, not {allowed}");
        // At first it turns as the card's C goes on turning.
        let (taken, ahead) = start.taken();
        let more = pose((1180, 760), 0.0, &start, start.waits() + FADES, None).blades[1] - ahead - loading(taken + FADES * RATE)[0];
        assert!(more.abs() < 4.0, "{frame}: {more}");
    }
    assert!(!is_over(2.0 + OPENS - 0.01, Some(2.0)) && is_over(2.0 + OPENS, Some(2.0)));
    assert!(!is_over(100.0, None));
}

#[test]
fn the_cards_pictures_give_way_where_the_blades_are() {
    for frame in 0..LOADING_FRAMES {
        let start = card(frame);
        for i in 0..=((start.waits() + FADES) * RATE) as i32 {
            let t = i as f32 * ONE;
            let pose = pose((1180, 760), 0.0, &start, t, None);
            let beside = pose.blades[1] - loading(frame as f32 + t * RATE)[0];
            assert!((beside * pose.loading[1]).abs() < 1.5, "{frame}: {beside} degrees at {t}");
        }
    }
}
