//! How far the C and the waves are on a picture of the update's card: the card that takes its place goes on from
//! there. (The program that shows it can't be asked: it can be an older version.)

use crate::icons::{banner_back, banner_c, light_at, logo_colours, theme, titled_top, wave_rgba, Glow, Turning, LOADING_FRAMES, WAVE_HIGH};
use image::RgbaImage;
use std::time::{Duration, Instant, SystemTime};

/// When the C and the waves of this program's own card began to move, in milliseconds since 1970.
static SINCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// This program shows such a card from now on. It tells when the C and the waves begin to move.
pub fn begins() -> Instant {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    SINCE.store(now, std::sync::atomic::Ordering::Relaxed);
    Instant::now()
}

#[cfg(target_os = "linux")] // (On Windows, the setup reads it from the card's picture.)
pub fn since() -> Option<u64> {
    Some(SINCE.load(std::sync::atomic::Ordering::Relaxed)).filter(|since| *since > 0)
}

/// The size of both cards, at 100 %.
pub const UPDATE_CARD: (f32, f32) = (520.0, 250.0);
/// Of the animations' pictures, only one in so many is compared at first.
const COARSE: usize = 4;
/// Their pictures a second.
const RATE: f32 = 60.0;
/// How many pictures the C can be behind the waves: it stands still in a longer pause of the program.
const BEHIND: usize = 40;
/// How different two pictures of the same thing are at most, on average (0 to 255).
const SAME: f32 = 6.0;

/// When its C and its waves began to move. `then`: when the picture was made.
pub fn began_on(picture: &RgbaImage, then: Instant) -> Option<[Instant; 2]> {
    let behind = banner_back(theme(), picture.width(), picture.height());
    let turn = picture_of(picture, &behind)? as f32 / RATE;
    // Whole turns look alike. "Install now" writes the settings as it opens the card.
    let pressed = std::fs::metadata(crate::settings::Settings::path()).and_then(|m| m.modified()).ok();
    let since = pressed.and_then(|at| SystemTime::now().duration_since(at).ok()).map_or(turn, |d| d.as_secs_f32());
    let all = LOADING_FRAMES as f32 / RATE;
    let turns = turn + all * ((since - turn) / all).round().max(0.0);
    let waves = waves_of(picture, &behind, turns).unwrap_or(turns);
    Some([then.checked_sub(Duration::from_secs_f32(turns))?, then.checked_sub(Duration::from_secs_f32(waves))?])
}

/// Which of `all` pictures is the most like the one that is there, and none if it isn't like that one either.
/// `differs`: how much one is not.
fn closest(all: usize, mut differs: impl FnMut(usize) -> f32) -> Option<usize> {
    let mut best = |some: &mut dyn Iterator<Item = usize>| some.map(|n| (differs(n), n)).min_by(|a, b| a.0.total_cmp(&b.0));
    let (_, near) = best(&mut (0..all).step_by(COARSE))?;
    let (off, n) = best(&mut (near.saturating_sub(COARSE)..(near + COARSE + 1).min(all)))?;
    (off < SAME).then_some(n)
}

/// How much this part of the card, from `x` and `y`, is not `drawn` over the card's background. `drawn` comes
/// premultiplied; only its upper `rows` count.
fn differs(card: &RgbaImage, behind: &RgbaImage, (x, y): (u32, u32), drawn: &RgbaImage, rows: u32) -> f32 {
    let mut all = 0u64;
    for (u, v, c) in drawn.enumerate_pixels().take_while(|(_, v, _)| *v < rows) {
        let (Some(is), Some(back)) = (card.get_pixel_checked(x + u, y + v), behind.get_pixel_checked(x + u, y + v)) else { return f32::MAX };
        all += (0..3).map(|i| u64::from((u32::from(c[i]) + u32::from(back[i]) * (255 - u32::from(c[3])) / 255).abs_diff(u32::from(is[i])))).sum::<u64>();
    }
    all as f32 / (drawn.width() * rows * 3).max(1) as f32
}

/// How many seconds the waves on this picture of the card have moved. The C has `turns`.
fn waves_of(card: &RgbaImage, behind: &RgbaImage, turns: f32) -> Option<f32> {
    let (w, h) = (card.width(), (card.height() as f32 * WAVE_HIGH).round() as u32);
    // (The bar of the download is at the bottom.)
    let rows = h - h / 10;
    let time = |n: usize| turns + n as f32 / RATE;
    closest(BEHIND, |n| {
        let mut waves = wave_rgba(logo_colours(theme()), w, h, time(n), Some(light_at(time(n))), Glow::Card);
        crate::icons::premultiply(&mut waves);
        differs(card, behind, (0, card.height() - h), &waves, rows)
    })
    .map(time)
}

/// Which of the loading animation's pictures is on this picture of the card. None: it isn't told clearly.
fn picture_of(card: &RgbaImage, behind: &RgbaImage) -> Option<usize> {
    // (A desktop can make the card as large as it likes.)
    let (at, half) = banner_c(card.width() as f32, titled_top(card.height() as f32));
    let side = (half * 2.0).round() as u32;
    let [x, y] = [at.0, at.1].map(|v| (v - half).round() as u32);
    let mut turning = Turning::new();
    closest(LOADING_FRAMES, |n| differs(card, behind, (x, y), &turning.picture(n, side), side))
}

#[test]
fn each_turn_of_the_c_is_known_from_a_picture_of_the_card() {
    let (w, h) = (780, 375);
    let ((x, y), half) = banner_c(UPDATE_CARD.0, titled_top(UPDATE_CARD.1));
    let back = banner_back(theme(), w, h);
    let mut turning = Turning::new();
    for n in (0..LOADING_FRAMES).step_by(23) {
        let c = turning.picture(n, (half * 3.0).round() as u32);
        let mut card = back.clone();
        for (u, v, c) in c.enumerate_pixels() {
            let to = card.get_pixel_mut(((x - half) * 1.5).round() as u32 + u, ((y - half) * 1.5).round() as u32 + v);
            to.0 = std::array::from_fn(|i| if i == 3 { 255 } else { (u32::from(c[i]) + u32::from(to[i]) * (255 - u32::from(c[3])) / 255) as u8 });
        }
        assert_eq!(picture_of(&card, &back), Some(n));
    }
    assert_eq!(picture_of(&back, &back), None, "a card without it");
}

#[test]
fn how_far_the_waves_are_is_known_from_a_picture_of_the_card() {
    let (w, h) = (780, 375);
    let back = banner_back(theme(), w, h);
    for (turns, ahead) in [(1.3, 0), (4.9, 7), (31.0, 24)] {
        let mut card = back.clone();
        image::imageops::overlay(&mut card, &wave_rgba(logo_colours(theme()), w, 105, turns + ahead as f32 / RATE, Some(light_at(turns + ahead as f32 / RATE)), Glow::Card), 0, 270);
        assert_eq!(waves_of(&card, &back, turns), Some(turns + ahead as f32 / RATE));
    }
}
