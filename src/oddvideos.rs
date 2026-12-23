//! Test files that few programs make, and what reading and converting makes of them.

use crate::convert;
use crate::playback::tests::*;
use crate::rec_native::mf;
use std::path::{Path, PathBuf};

const THREE: [[u8; 3]; 3] = [[200, 80, 60], [60, 160, 80], [50, 70, 190]];

/// What the next test ends in the middle.
#[test]
#[ignore]
fn a_conversion_to_end() {
    let from = PathBuf::from(std::env::var("SHARECRAB_CONVERT").unwrap());
    let o = convert::Options { format: convert::Format::H264, quality: 3, width: 0, start: 0., end: 0., fps: 10., sound: true, ffmpeg: None };
    crate::imgtools::make_beside(&from, "converted", "mp4", |to| convert::convert(&from, to, &o)).unwrap();
}

/// Sharecrab ends during a conversion: no half file is beside the video.
#[test]
fn no_half_file_stays() {
    let _s = mf::Session::start().unwrap();
    let dir = std::env::temp_dir().join(format!("sharecrab-half-{}", crate::naming::random_u64()));
    let temp = dir.join("temp");
    std::fs::create_dir_all(&temp).unwrap();
    let from = dir.join("video.mp4");
    exact_pictures(&from, 1280, 720, PLAIN, &[Look { colours: &THREE, ..HD }; 300]);
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "oddvideos::a_conversion_to_end"])
        .envs([("SHARECRAB_CONVERT", &from), ("TEMP", &temp), ("TMP", &temp)])
        .spawn()
        .unwrap();
    let names = |dir: &Path| std::fs::read_dir(dir).unwrap().flatten().map(|f| f.file_name().into_string().unwrap()).collect::<Vec<_>>();
    let since = std::time::Instant::now();
    while names(&temp).is_empty() && names(&dir).len() < 3 && since.elapsed().as_secs() < 60 {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let working = child.try_wait().unwrap().is_none();
    child.kill().unwrap();
    child.wait().unwrap();
    let (beside, half) = (names(&dir), names(&temp));
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(working);
    assert_eq!(beside, ["temp", "video.mp4"]);
    assert!(half.len() == 1 && half[0].starts_with(crate::imgtools::MADE), "{half:?}");
}
