//! Reading and writing videos: with Windows' own video system there, and with Sharecrab's own code on
//! Linux. Both have the same names.

use std::path::Path;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use self::linux::*;

/// Says it before the work begins when a video made of `from` has no room: where it's made (`to`), or
/// beside `from`, where it goes then. `part` is how much of `from` it's made of (1 = all), and `most` how many
/// bytes it can take when that's known.
pub fn has_room(from: &Path, to: &Path, part: f64, most: Option<u64>) -> Result<(), String> {
    // (An encoder needs its whole rate only where a lot moves, and then `from` is large as well. One that
    // needs more after all still says it when the drive is full: better than to refuse what would fit.)
    let own = (std::fs::metadata(from).map_or(0, |m| m.len()) as f64 * part.clamp(0., 1.)) as u64;
    let bytes = most.map_or(own, |most| most.min(own));
    [to, from].iter().filter_map(|f| f.parent()).try_for_each(|folder| crate::savefile::has_room(folder, bytes))
}
