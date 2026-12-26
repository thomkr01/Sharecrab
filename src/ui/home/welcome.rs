//! The logo over the waves, at the top of the empty gallery. When the page opens, the C turns once and the waves run
//! on until they rest; then nothing is drawn any more.

use super::*;
use crate::icons;
use std::time::Instant;

/// The widest it gets, and how wide the wordmark is on it.
const WIDTH: f32 = 760.0;
const MARK: f32 = 300.0;
/// The waves' height for their width, as in the README banner's drawing.
const WAVES_HIGH: f32 = 220.0 / 1600.0;
/// The parts of the waves' height that are quiet, where the wordmark and the text come closer: above and below.
const QUIET: (f32, f32) = (0.2, 0.15);
/// How far the waves run, in the seconds that the setup card's take for it.
const RUN: f32 = 4.5;
/// How many seconds they are ahead where the shutter opens on them.
const AHEAD: f32 = 0.8;

/// How everything stands `t` seconds after it began: how far the C is round, the waves' time (0 where they rest),
/// and how far the light on them is.
fn pose(t: f32) -> (f32, f32, Option<f32>) {
    let x = (t / WELCOME).clamp(0.0, 1.0);
    let run = x * x * (3.0 - 2.0 * x);
    (icons::turn_at(t), RUN * (run - 1.0), (x < 1.0).then_some(x))
}

pub(super) fn mark_and_waves(room: f32, window: &mut Window, cx: &mut Cx) -> Div {
    let began = window.use_keyed_state("welcome-began", cx, |_, _| (false, None::<(Instant, f32)>));
    let t = if !icons::animations_on() {
        WELCOME
    } else {
        // (Not before its first picture is made. The shutter of an installation opens on waves that already run.)
        let began = began.update(cx, |(drawn, b), _| {
            if b.is_none() && std::mem::replace(drawn, true) && !crate::sys::shutter::covers() {
                *b = Some((Instant::now(), if crate::sys::shutter::behind() { AHEAD } else { 0.0 }));
            }
            *b
        });
        began.map_or(0.0, |(at, ahead)| ahead + at.elapsed().as_secs_f32())
    };
    if crate::sys::shutter::covers() {
        crate::sys::shutter::wait(window);
    } else if t < WELCOME {
        window.request_animation_frame();
    }
    let (turn, waves, light) = pose(t);
    // (White on a light page would be a hole in the line.)
    let light = light.filter(|_| pal().dark);
    let width = room.clamp(100.0, WIDTH);
    let high = width * WAVES_HIGH;
    let waves = icons::wave_pose("welcome-waves", icons::page_colours(), width, high, waves, light, icons::Glow::Soft, window, cx);
    let mark = icons::wordmark("welcome-mark", MARK.min(width), window, cx, |side, window, cx| icons::logo_pose("welcome-c", side, turn, window, cx).into_any_element());
    col().flex_none().items_center().child(mark).child(waves.mt(px(-high * QUIET.0)).mb(px(-high * QUIET.1)))
}

#[test]
fn it_comes_to_rest_without_a_jump() {
    let rest = pose(WELCOME);
    assert_eq!((rest.0, rest.1, rest.2), (1.0, 0.0, None));
    assert_eq!(pose(WELCOME + 9.0), rest);
    let at = |frame: u32| pose(frame as f32 / 60.0);
    let step = |frame: u32| at(frame + 1).1 - at(frame).1;
    let last = (WELCOME * 60.0) as u32;
    // It starts and ends slowly, never runs back, and the light is out of sight at both ends.
    assert!(step(0) < 0.001 && step(last - 1) < 0.001);
    assert!((0..last).all(|frame| step(frame) >= 0.0 && step(frame) < 0.03));
    let drawn = |t: f32, light| icons::wave_rgba(icons::logo_colours(icons::theme()), 380, 52, t, light, icons::Glow::Soft);
    assert_eq!(drawn(at(0).1, at(0).2), drawn(at(0).1, None));
    assert_eq!(drawn(0.0, Some(1.0)), drawn(0.0, None));
}
