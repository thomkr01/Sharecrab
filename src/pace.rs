//! How long the pictures of an animation stay, so that every program plays it at the right speed.

use image::Frame;
use std::time::Duration;

/// How long a picture of an animation is shown. Many old files say no time or 10 ms by mistake, so it's as in browsers.
pub fn stays(frame: &Frame) -> Duration {
    let time = Duration::from(frame.delay());
    if time <= Duration::from_millis(10) { Duration::from_millis(100) } else { time }
}

/// The shortest time that every program plays as it's said, in ms: `stays` is what they make of a shorter one.
pub const LEAST_MS: i64 = 11;

/// The most pictures a second in a GIF: programs play a time below two hundredths far too slowly.
pub const MOST_RATE: u32 = 50;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_by_mistake_is_as_in_browsers() {
        let stays = |ms| stays(&Frame::from_parts(image::RgbaImage::new(1, 1), 0, 0, image::Delay::from_numer_denom_ms(ms, 1))).as_millis();
        assert_eq!([0, 10, 11, 20, 400].map(stays), [100, 100, 11, 20, 400]);
    }
}
