//! What the shutter covers, on every system the same.

use super::{is_over, pose, turned, Start, CLOSES, FADES, LOADING_FRAMES, OPENS, RATE, RIM};
use crate::icons::{banner_back, theme, Turning};
use crate::sys::shutter::picture;

/// The C of the setup's card at 100 %, at one of its pictures.
fn card(frame: usize) -> Start {
    Start { at: (45.0, -28.0), half: 27.0, frame: frame as f32, card: [-260.0, -125.0, 260.0, 125.0], alone: false }
}

#[test]
fn it_covers_the_window_and_clears_it() {
    let nothing = image::RgbaImage::new(1, 1);
    let sizes = [(1180, 760), (560, 380), (380, 900), (2560, 1040)];
    let opens = CLOSES + 0.7;
    // Closed: while it waits, and at the moment it opens. On the card it took over at any picture.
    let closed: Vec<_> = sizes.iter().zip([0, 66, 75, 140]).flat_map(|(s, f)| [pose(*s, 0.0, &card(f), CLOSES, None), pose(*s, 0.0, &card(f), CLOSES + 0.4, None), pose(*s, 0.0, &card(f), opens, Some(opens))]).collect();
    // (Without the card behind them: the blades alone cover it.)
    let bare: Vec<_> = closed.iter().map(|p| super::Pose { place: [p.place[0], p.place[1], p.place[2], 0.0], loading: [0.0; 4], ..*p }).collect();
    for (pose, picture) in bare.iter().zip(picture(&bare, &nothing).unwrap()) {
        assert!(picture.pixels().all(|p| p[3] == 255), "open somewhere: {pose:?}");
    }
    let clear: Vec<_> = sizes.iter().map(|s| pose(*s, 0.0, &card(66), opens + OPENS, Some(opens))).collect();
    for (pose, picture) in clear.iter().zip(picture(&clear, &nothing).unwrap()) {
        assert!(picture.pixels().all(|p| p[3] == 0), "a blade is left: {pose:?}");
    }
}

#[test]
fn its_first_picture_is_the_one_on_the_card() {
    let mut turning = Turning::new();
    for frame in [0, 40, 66, 120] {
        let start = Start { alone: true, ..card(frame) };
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
        // (Its corners belong to the outermost shadow, which is as good as clear.)
        let most = is.pixels().zip(was.pixels()).map(|(a, b)| (0..3).map(|v| a[v].abs_diff(b[v])).max().unwrap()).max().unwrap();
        assert!(most <= 5, "{frame}: {most}");
    }
}

#[test]
fn its_blades_are_where_the_cards_are() {
    let mut turning = Turning::new();
    let side = 200;
    for frame in (0..LOADING_FRAMES).step_by(5) {
        let start = Start { at: (0.0, 0.0), half: side as f32 / 2.0, frame: frame as f32, card: [-100.0, -100.0, 100.0, 100.0], alone: false };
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
    for frame in (0..LOADING_FRAMES).step_by(12).map(|f| f as f32) {
        for opens in [CLOSES, CLOSES + 0.3, CLOSES + 5.0] {
            let speeds: Vec<f32> = (-20..800).map(|i| i as f32 / 100.0).map(|t| (turned(frame, t + 0.01, Some(opens)) - turned(frame, t, Some(opens))) / 0.01).collect();
            // The card's own turn changes its speed by up to 30 degrees a second in this time.
            assert!(speeds.windows(2).all(|s| (s[1] - s[0]).abs() < 35.0), "{frame}, {opens}: {speeds:?}");
        }
        // At first it turns as the card's C goes on turning.
        let ahead = turned(frame, FADES, None) - super::loading(frame + FADES * RATE)[0];
        assert!(ahead.abs() < 1.5, "{frame}: {ahead}");
    }
    assert!(!is_over(CLOSES + OPENS - 0.01, Some(CLOSES)) && is_over(CLOSES + OPENS, Some(CLOSES)));
    assert!(!is_over(100.0, None));
}
