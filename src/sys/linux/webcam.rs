//! Cameras, for recordings. There are none here yet.

use crate::capture::Rect;
use crate::webcam::CamPlan;
use sharecrab_linux::windows;
use std::sync::atomic::AtomicBool;

pub fn cameras() -> Vec<String> {
    Vec::new()
}

/// Gives each picture of the camera to `each`, until `stop`.
pub fn read(_: &CamPlan, _: Rect, _stop: &AtomicBool, _started: impl FnOnce(), _each: impl FnMut(&[u8], u32, u32)) -> Result<(), String> {
    Err("cameras don't work on Linux yet".into())
}

/// Where the pointer is on the screen and whether a mouse button is held. Only X11 tells.
pub fn pointer() -> Option<((i32, i32), bool)> {
    windows::pointer().ok().map(|at| (at, false))
}
