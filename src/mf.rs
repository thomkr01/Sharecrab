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

#[cfg(test)]
mod tests {
    use super::*;

    /// Another page or program in a recording is sharp at once, not after a few pictures.
    #[test]
    #[cfg_attr(windows, ignore = "each maker's encoder does it in its own way: tried by hand")]
    fn a_new_screen_is_sharp_at_once() {
        const SIZE: (u32, u32) = (1920, 1080);
        const EACH: i64 = 333_333;
        // Something like text: marks of three pixels in lines, with room between the lines.
        let page = |n: u32, paper: u8| -> Vec<u8> {
            let dot = |x: u32, y: u32| y % 30 < 14 && ((x / 3 * 0x9E37) ^ (y / 3 * 0x79B1) ^ (n * 0x5BD1)).wrapping_mul(0x9E37_79B1) >> 16 & 7 == 0;
            (0..SIZE.0 * SIZE.1).flat_map(|i| [if dot(i % SIZE.0, i / SIZE.0) { 255 - paper } else { paper }; 4]).collect()
        };
        // A page, another one like it, and one with other colours.
        let pages = [page(1, 235), page(2, 235), page(3, 40)];
        let file = std::env::temp_dir().join(format!("sharecrab-sharp-{}.mp4", crate::naming::random_u64()));
        let _started = Session::start().unwrap();
        let writer = Writer::set_up(&file, SIZE.0, SIZE.1, 30, 10_000, 0, RECORDING).unwrap();
        for i in 0..60 {
            writer.write(&pages[i / 20], i as i64 * EACH, EACH).unwrap();
        }
        writer.finish().unwrap();
        let mut close = Vec::new();
        decode(&file, |px, _, _, _| {
            let apart = |(a, b): (&u8, &u8)| f64::from(a.abs_diff(*b)).powi(2);
            let page = &pages[(close.len() / 20).min(2)];
            let error = px.iter().zip(page).step_by(4).map(apart).sum::<f64>() / f64::from(SIZE.0 * SIZE.1);
            close.push((10. * (255. * 255. / error.max(0.01)).log10()).round());
        })
        .unwrap();
        std::fs::remove_file(&file).unwrap();
        eprintln!("how close each picture is, in dB: {close:?}");
        assert!(close.len() == 60 && close.iter().all(|close| *close > 38.), "{close:?}");
    }
}
