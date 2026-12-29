//! Test files that few programs make, and what reading and converting makes of them.

use crate::convert;
use crate::icons::Room;
#[cfg(windows)]
use crate::playback::tests::from_card;
use crate::playback::{Output, View};
use crate::mf;
use crate::replay::tests::until;
use crate::testvideos::*;
use crate::vidtools;
use std::path::{Path, PathBuf};

/// The pictures of a file as B,G,R,X, each way they are read.
fn seen(file: &Path) -> Vec<(&'static str, Vec<Seen>)> {
    let mut all = Vec::new();
    let mut way = |name: &'static str, run: &dyn Fn(&mut dyn FnMut(f64, Output) -> bool) -> Result<(), String>| {
        let mut pictures = Vec::new();
        let done = run(&mut |t, out| {
            match out {
                Output::Picture { width, height, bgra, .. } => pictures.push((t, width, height, bgra)),
                #[cfg(windows)]
                Output::Card(p) => {
                    let (w, px) = from_card(&p);
                    pictures.push((t, w, px.len() as u32 / 4 / w, px));
                }
                _ => {}
            }
            true
        });
        assert_eq!(done, Ok(()), "{name}");
        all.push((name, pictures));
    };
    way("played", &|e| crate::playback::play_for(&View::default(), file, 0., e));
    way("by Windows", &|e| mf::play_for(&View::default(), file, 0., e));
    way("on the card", &|e| mf::play_for(&View::new(mf::shared_device().and_then(crate::sys::card::shared), Room::default()), file, 0., e));
    way("without a card", &|e| mf::play_soft(file, e));
    way("for tools", &|e| {
        mf::decode_from(file, 0, |mut px, w, h, t| {
            px.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
            e(t as f64 / 1e7, Output::Picture { width: w, height: h, bgra: px, whole: (w, h) })
        })
    });
    all
}

fn made(file: &Path, format: convert::Format, width: u32) -> PathBuf {
    let to = file.with_extension(format!("made.{}", format.ext()));
    let said = convert::convert(file, &to, &convert::Options { format, quality: 3, width, start: 0., end: 0., fps: 10., sound: true, ffmpeg: None, plain_colours: false }, &Default::default());
    println!("{format:?}: {said:?}");
    to
}

/// When the sound of a file is loud, in seconds, by the place each piece is given.
fn loud(file: &Path) -> Vec<(f64, f64)> {
    let mut found: Vec<(f64, f64)> = Vec::new();
    let _s = mf::Session::start().unwrap();
    mf::every_sound(file, &Default::default(), |_| {}, |_, start, pcm| {
        for (n, part) in pcm.chunks(960).enumerate() {
            let t = (start as f64 + n as f64 * 480.) / 48_000.;
            if part.iter().any(|v| v.unsigned_abs() > 4000) {
                match found.last_mut().filter(|f| t - f.1 < 0.05) {
                    Some(last) => last.1 = t,
                    None => found.push((t, t)),
                }
            }
        }
    })
    .unwrap();
    found
}

/// What an MP4 is made with here.
const MP4: convert::Format = if mf::WEBM_ONLY { convert::Format::Av1 } else { convert::Format::H264 };

/// Three seconds of a grey picture with a tone on each of `sounds` tracks, in an MP4.
fn with_a_tone(name: &str, sounds: usize) -> PathBuf {
    let file = temp(name);
    let mut setup = mf::OURS;
    if mf::WEBM_ONLY {
        setup.codec = mf::Codec::Av1;
    }
    let wr = mf::Writer::set_up(&file, 320, 240, 30, 2000, sounds, setup).unwrap();
    for i in 0..90u64 {
        wr.write(&vec![128u8; 320 * 240 * 4], i as i64 * 333_333, 333_333).unwrap();
        let tone: Vec<i16> = (i * 1600..(i + 1) * 1600).flat_map(|k| [((k as f64 * 0.06).sin() * 12_000.) as i16; 2]).collect();
        (0..sounds).for_each(|n| wr.write_audio(n, i * 1600, &tone).unwrap());
    }
    wr.finish().unwrap();
    file
}

/// The editor has a row only for a sound track that can be read: the numbers of the others would be wrong.
#[test]
#[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
fn a_sound_track_of_an_unknown_kind_has_no_row() {
    let _s = mf::Session::start().unwrap();
    let file = with_a_tone("odd", 2);
    let mut tracks = stored(&file, &[]);
    let (plain, odd) = (file.with_extension("mkv"), file.with_extension("odd.mkv"));
    mkv(&plain, &tracks);
    let head = tracks.iter_mut().rev().find_map(|t| Some((t.head.windows(5).position(|w| w == b"A_AAC")?, &mut t.head)));
    let (at, head) = head.unwrap();
    head[at..at + 5].copy_from_slice(b"A_AC3");
    mkv(&odd, &tracks);
    let rows = |file: &Path| mf::facts(file).unwrap().1;
    assert!(rows(&plain) > 1 && rows(&odd) == rows(&plain) - 1);
    [file, plain, odd].iter().for_each(|f| std::fs::remove_file(f).unwrap());
}

/// A second without sound in the middle: what comes after it stays with its pictures.
#[test]
#[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
fn sound_after_a_gap_keeps_its_time() {
    let _s = mf::Session::start().unwrap();
    let file = with_a_tone("gap", 1);
    let mut tracks = stored(&file, &[]);
    let sound = tracks.iter_mut().find(|t| t.packets.len() > 100).unwrap();
    sound.packets.retain(|p| !(1000..2000).contains(&p.0));
    let gap = file.with_extension("mkv");
    mkv(&gap, &tracks);
    let files: Vec<PathBuf> = convert::Format::ALL.iter().copied().filter(|f| f.transcoder(0).is_some() && ![convert::Format::H265, convert::Format::Av1].contains(f)).filter(|f| f.possible(|| {})).map(|f| made(&gap, f, 0)).collect();
    for f in [&gap].into_iter().chain(&files) {
        let heard = loud(f);
        let near = |t: f64, at: f64| (t - at).abs() < 0.07;
        assert!(heard.len() == 2 && near(heard[0].1, 1.) && near(heard[1].0, 2.) && near(heard[1].1, 3.), "{}: {heard:?}", f.display());
    }
    [&file, &gap].into_iter().chain(&files).for_each(|f| std::fs::remove_file(f).unwrap());
}

/// An MKV without an index, as browsers record, which may not say its length either: Windows can't jump in
/// it, but a part of it can be converted and trimmed, and any picture of it can be shown.
#[test]
fn a_part_of_a_file_without_an_index_is_found() {
    const SECONDS: [[[u8; 3]; 1]; 3] = [[[200, 80, 60]], [[60, 160, 80]], [[60, 80, 200]]];
    let _s = mf::Session::start().unwrap();
    let (file, tone) = (temp("part"), with_a_tone("tone", 1));
    let looks: Vec<Look> = (0..90).map(|n| Look { colours: &SECONDS[n / 30], ..HD }).collect();
    for before in [0, 4] {
        exact_pictures(&file, 320, 240, Kind { before, starts: 15, ..PLAIN }, &looks);
        let mut tracks = stored(&file, &[]);
        tracks[0].keys = 15;
        let mut sound = stored(&tone, &[]).into_iter().find(|t| t.packets.len() > 100).unwrap();
        sound.packets.retain(|p| p.0 >= 1250);
        tracks.push(sound);
        for long in [3000., 0.] {
            let mkv = file.with_extension("mkv");
            mkv_with(&mkv, &tracks, long, false);
            let near = |p: &[u8], n: usize| (0..3).all(|i| p[i].abs_diff(SECONDS[n][0][i]) < 25);
            // From 1.2 s: a conversion begins with that picture, a trim with the key picture at 1 s.
            let mut parts: Vec<(PathBuf, f64)> = [MP4, convert::Format::Vp9].into_iter().map(|f| {
                let to = file.with_extension(format!("part.{}", f.ext()));
                convert::convert(&mkv, &to, &convert::Options { format: f, quality: 3, width: 0, start: 1.2, end: 2.5, fps: 10., sound: true, ffmpeg: None, plain_colours: false }, &Default::default()).unwrap();
                (to, 1.2)
            }).collect();
            let to = file.with_extension("trim.mp4");
            vidtools::trim(&mkv, &to, 1.2, 2.5).unwrap();
            parts.push((to, 1.));
            for (f, start) in &parts {
                let what = format!("{before} {long} {}", f.display());
                let pictures = &seen(f)[3].1;
                assert!(pictures.len().abs_diff(((2.5 - start) * 30.) as usize) < 3, "{what}: {}", pictures.len());
                for p in pictures {
                    let n = p.0 + start;
                    assert!((n - 2.).abs() < 0.05 || near(&at(p, 500, 500), n as usize), "{what}: {n} {:?}", at(p, 500, 500));
                }
                let heard = loud(f);
                assert!(heard.len() == 1 && (heard[0].0 + start - 1.25).abs() < 0.07, "{what}: {heard:?}");
                std::fs::remove_file(f).unwrap();
            }
            // Nothing is made of a part after its end when the length is known.
            let to = file.with_extension("after.mp4");
            if long > 0. {
                vidtools::trim(&mkv, &to, 60., 0.).unwrap_err();
                drop(std::fs::remove_file(&to));
            }
            // Cancelled at the look for the largest picture, no way to convert it goes on.
            let look = mf::Look::default();
            look.stop();
            for format in [convert::Format::H264, convert::Format::H265, convert::Format::Av1, convert::Format::Vp9, convert::Format::Gif] {
                let o = convert::Options { format, quality: 3, width: 0, start: 0., end: 0., fps: 10., sound: true, ffmpeg: Some("no ffmpeg".into()), plain_colours: false };
                // (AV1 without an encoder of Windows' goes to ffmpeg without a look.)
                if format != convert::Format::Av1 || mf::AV1.name().is_some() {
                    assert_eq!(convert::convert(&mkv, &to, &o, &look), Err("Cancelled.".into()), "{format:?}");
                }
            }
            assert!(!to.exists());
            for card in [false, true] {
                let mut frames = if card { crate::frames::Frames::open(&mkv, &Room::default()) } else { crate::frames::Frames::plain(&mkv) }.unwrap();
                for at in [0.1, 2.5, 0.5, 2.9, 1.5] {
                    let p = frames.at(at).unwrap();
                    let c = [p.bgra[2], p.bgra[1], p.bgra[0]];
                    assert!((p.time - at).abs() < 0.04 && near(&c, at as usize), "{before} {long} {card} {at}: {} {c:?}", p.time);
                }
            }
            // Cut off in its last second, it ends there. Windows leaves out the last part when that isn't whole, unless
            // the parts don't say how long they are.
            let whole = std::fs::read(&mkv).unwrap();
            std::fs::write(&mkv, &whole[..whole.len() * 9 / 10]).unwrap();
            let to = file.with_extension("cut.mp4");
            let more = if cfg!(windows) && long > 0. { 0 } else { 21 };
            // (Nothing is made of what's missing.)
            let o = convert::Options { format: convert::Format::Gif, quality: 3, width: 0, start: 2.9, end: 0., fps: 10., sound: true, ffmpeg: None, plain_colours: false };
            if cfg!(target_os = "linux") {
                convert::convert(&mkv, &to, &o, &Default::default()).unwrap_err();
            }
            let mut played = 0;
            crate::playback::play(&mkv, 0., |_, out| {
                played += usize::from(matches!(out, Output::Picture { .. }));
                true
            })
            .unwrap();
            assert!(played.abs_diff(81) < 3, "{before} {long}: {played}");
            let o = convert::Options { format: MP4, quality: 3, width: 0, start: 1.2, end: 0., fps: 10., sound: true, ffmpeg: None, plain_colours: false };
            convert::convert(&mkv, &to, &o, &Default::default()).unwrap();
            assert!(seen(&to)[3].1.len().abs_diff(24 + more) < 3, "{before} {long}: {}", seen(&to)[3].1.len());
            vidtools::trim(&mkv, &to, 1.2, 0.).unwrap();
            assert!(seen(&to)[3].1.len().abs_diff(30 + more) < 3, "{before} {long}: {}", seen(&to)[3].1.len());
            std::fs::remove_file(to).unwrap();
            std::fs::remove_file(mkv).unwrap();
        }
    }
    // The same of VP9.
    exact_pictures(&file, 320, 240, PLAIN, &looks);
    let webm = made(&file, convert::Format::Vp9, 0);
    mkv_with(&webm, &stored(&webm, &[]), 0., false);
    let to = file.with_extension("part.mp4");
    convert::convert(&webm, &to, &convert::Options { format: MP4, quality: 3, width: 0, start: 1.2, end: 2.5, fps: 10., sound: true, ffmpeg: None, plain_colours: false }, &Default::default()).unwrap();
    let pictures = &seen(&to)[3].1;
    assert!(pictures.len().abs_diff(39) < 3, "{}", pictures.len());
    assert!((0..3).all(|i| at(&pictures[0], 500, 500)[i].abs_diff(SECONDS[1][0][i]) < 25));
    [webm, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    [file, tone].iter().for_each(|f| std::fs::remove_file(f).unwrap());
}

/// A part of a video with VP9 is copied into a file of the same kind, with an index or without, and with AAC
/// or Opus. What doesn't say its length can be edited, too.
#[test]
fn a_part_with_vp9_is_copied() {
    const COLOURS: [[[u8; 3]; 1]; 3] = [[[200, 80, 60]], [[60, 160, 80]], [[60, 80, 200]]];
    let _s = mf::Session::start().unwrap();
    let (file, tone) = (temp("vp9part"), with_a_tone("vp9tone", 1));
    let looks: Vec<Look> = (0..150).map(|n| Look { colours: &COLOURS[n / 50], ..HD }).collect();
    exact_pictures(&file, 320, 240, PLAIN, &looks);
    let webm = made(&file, convert::Format::Vp9, 0);
    // (The writer here makes each 128th a key picture.)
    let mut tracks = stored(&webm, &[]);
    tracks[0].keys = 128;
    let mut sound = stored(&tone, &[]).into_iter().find(|t| t.packets.len() > 100).unwrap();
    sound.packets.iter_mut().for_each(|p| p.0 += 2000);
    sound.packets.retain(|p| p.0 >= 4500);
    tracks.push(sound);
    let [said, unsaid] = [5000., 0.].map(|long| {
        let mkv = file.with_extension(format!("{long}.mkv"));
        mkv_with(&mkv, &tracks, long, false);
        mkv
    });
    let opus = made(&said, convert::Format::Vp9, 0);
    for (from, sounds, ext) in [(&webm, 0, "webm"), (&said, 1, "mkv"), (&unsaid, 1, "mkv"), (&opus, 1, "webm")] {
        let what = from.display();
        assert_eq!(crate::vidtools::part_ext(from), ext);
        let to = file.with_extension(format!("copy.{ext}"));
        vidtools::trim(from, &to, 4.4, 4.8).unwrap();
        let (long, heard, _) = mf::facts(&to).unwrap();
        assert!((long - 0.533).abs() < 0.04 && heard == sounds, "{what}: {long} {heard}");
        for (way, pictures) in seen(&to) {
            assert_eq!(pictures.len(), 16, "{what} {way}");
            assert!(pictures.iter().all(|p| (0..3).all(|i| at(p, 500, 500)[i].abs_diff(COLOURS[2][0][i]) < 25)), "{what} {way}");
        }
        let heard = loud(&to);
        assert!(heard.len() == sounds && heard.iter().all(|h| (h.0 - 0.233).abs() < 0.07), "{what}: {heard:?}");
        vidtools::trim(from, &to, 60., 0.).unwrap_err();
        std::fs::remove_file(to).unwrap();
    }
    // A sheet of its pictures has one of each colour, below their times.
    let to = file.with_extension("sheet.png");
    for (across, down) in [(3, 1), (10, 6)] {
        vidtools::sheet(&unsaid, &to, across, down).unwrap();
        let sheet = image::open(&to).unwrap().to_rgb8();
        for n in 0..across * down {
            let p = sheet.get_pixel(6 + n % across * 326 + 160, 26 + n / across * 266 + 120);
            let [colour] = COLOURS[(n * 3 / (across * down)) as usize];
            assert!((0..3).all(|i| p[i].abs_diff(colour[i]) < 25), "{n}: {p:?}");
        }
    }
    // One that ends early stays at its last picture.
    let short = file.with_extension("short.mkv");
    for index in [true, false] {
        mkv_with(&short, &tracks, 20_000., index);
        vidtools::sheet(&short, &to, 10, 1).unwrap();
        let sheet = image::open(&to).unwrap().to_rgb8();
        for n in 0..10 {
            let (p, [colour]) = (sheet.get_pixel(6 + n * 326 + 160, 26 + 120), COLOURS[[0, 1].get(n as usize).copied().unwrap_or(2)]);
            assert!((0..3).all(|i| p[i].abs_diff(colour[i]) < 25), "{index} {n}: {p:?}");
        }
    }
    std::fs::remove_file(short).unwrap();
    // Later and later pictures come from one reading, though it has no index.
    let (mut frames, mut read) = (crate::frames::Frames::plain(&unsaid).unwrap(), 0);
    for at in [0.5, 3., 4.9] {
        let count = || { read += 1; true };
        assert!((frames.at_while(at, count).unwrap().time - at).abs() < 0.04);
    }
    assert!((100..150).contains(&read), "{read}");
    std::fs::remove_file(to).unwrap();
    assert!([&said, &unsaid].iter().all(|f| (vidtools::length(f).unwrap() - 5.).abs() < 0.04));
    let (long, sounds, _) = mf::facts(&unsaid).unwrap();
    assert!((long - 5.).abs() < 0.04 && sounds == 1, "{long} {sounds}");
    for format in [MP4, convert::Format::Vp9, convert::Format::Gif] {
        let edit = mf::Edit { parts: vec![(5_000_000, 10_000_000, 0), (42_000_000, 48_000_000, 0)], volumes: vec![1.], ..Default::default() };
        let to = vidtools::export(&unsaid, format, true, &edit).unwrap();
        if format != convert::Format::Gif {
            let pictures = &seen(&to)[3].1;
            assert!(pictures.len().abs_diff(33) < 3, "{format:?}: {}", pictures.len());
            let heard = loud(&to);
            assert!(heard.len() == 1 && (heard[0].0 - 0.8).abs() < 0.07, "{format:?}: {heard:?}");
        }
        std::fs::remove_file(to).unwrap();
    }
    [file, tone, webm, said, unsaid, opus].iter().for_each(|f| std::fs::remove_file(f).unwrap());
}

/// A start after the end of an ordinary file is an error, not its last picture.
#[test]
fn a_start_after_the_end_is_said() {
    let _s = mf::Session::start().unwrap();
    let (short, to) = (temp("short"), temp("after"));
    exact_pictures(&short, 320, 240, PLAIN, &[HD; 30]);
    // (And one that doesn't say how long it is.)
    let unsaid = short.with_extension("mkv");
    mkv_with(&unsaid, &stored(&short, &[]), 0., false);
    for (file, format) in [&short, &unsaid].into_iter().flat_map(|f| [MP4, convert::Format::Vp9, convert::Format::Gif].map(|format| (f, format))) {
        assert_eq!(vidtools::trim(file, &to, 60., 0.).unwrap_err(), crate::movie::ENDS_BEFORE);
        assert_eq!(convert::after_the_end(file, &to), crate::movie::ENDS_BEFORE);
        let why = convert::convert(file, &to, &convert::Options { format, quality: 3, width: 0, start: 60., end: 0., fps: 10., sound: true, ffmpeg: None, plain_colours: false }, &Default::default()).unwrap_err();
        assert_eq!(why, crate::movie::ENDS_BEFORE);
    }
    [short, unsaid, to].iter().for_each(|f| drop(std::fs::remove_file(f)));
}

/// A damaged file gives some of its sound a time months away: nothing of what's made of it, and
/// nothing that is played, is longer than the file.
#[test]
#[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
fn a_damaged_sound_time_adds_no_silence() {
    let _s = mf::Session::start().unwrap();
    // (Several tracks are mixed for a WebM file, one goes there as it is. After 10 s of silence the
    // mixer gives its sound in pieces.)
    for (sounds, long) in [(1, 3_000), (2, 30_000)] {
        let file = with_a_tone("late", sounds);
        let mut tracks = stored(&file, &[]);
        let sound = tracks.iter_mut().rfind(|t| t.packets.len() > 100).unwrap();
        sound.packets.iter_mut().rev().take(5).for_each(|p| p.0 += 10_000_000_000);
        let late = file.with_extension("mkv");
        mkv_with(&late, &tracks, long as f64, false);
        let most = long as f64 / 1000. + 1.2;
        let check = |f: &Path| {
            let heard = loud(f);
            assert!(heard[0].0 < 0.07 && (heard[0].1 - 3.).abs() < 0.12 && heard.last().unwrap().1 < most, "{sounds} {}: {heard:?}", f.display());
        };
        check(&late);
        let made = [convert::Format::H264, convert::Format::Vp9].map(|f| made(&late, f, 0));
        for f in &made {
            check(f);
            let long = mf::duration(f).unwrap() as f64 / 1e7;
            assert!(long < most, "{sounds} {}: {long}", f.display());
        }
        let mut end = 0f64;
        mf::play_for(&View::default(), &late, 0., |t, out| {
            if let Output::Sound(s) = out {
                end = end.max(t + s.samples.len() as f64 / f64::from(s.channels) / f64::from(s.rate));
            }
            true
        })
        .unwrap();
        assert!((2.9..most).contains(&end), "{sounds}: {end}");
        [&file, &late].into_iter().chain(&made).for_each(|f| std::fs::remove_file(f).unwrap());
    }
}

/// What the next test ends in the middle.
#[test]
#[ignore]
fn a_conversion_to_end() {
    let from = PathBuf::from(std::env::var("SHARECRAB_CONVERT").unwrap());
    let o = convert::Options { format: convert::Format::H264, quality: 3, width: 0, start: 0., end: 0., fps: 10., sound: true, ffmpeg: None, plain_colours: false };
    crate::imgtools::make_beside(&from, "converted", "mp4", &Default::default(), |to| convert::convert(&from, to, &o, &Default::default())).unwrap();
}

/// Sharecrab ends during a conversion: no half file is beside the video.
#[test]
#[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
fn no_half_file_stays() {
    let _s = mf::Session::start().unwrap();
    let dir = std::env::temp_dir().join(format!("sharecrab-half-{}", crate::naming::random_u64()));
    let temp = dir.join("temp");
    std::fs::create_dir_all(&temp).unwrap();
    let from = dir.join("video.mp4");
    exact_pictures(&from, 1280, 720, PLAIN, &[Look { colours: &THREE, ..HD }; 300]);
    let mut child = crate::convert::hidden(&mut std::process::Command::new(std::env::current_exe().unwrap()))
        .args(["--ignored", "--exact", "oddvideos::a_conversion_to_end"])
        .envs([("SHARECRAB_CONVERT", &from), ("TEMP", &temp), ("TMP", &temp), ("XDG_CACHE_HOME", &temp)])
        .spawn()
        .unwrap();
    let names = |dir: &Path| {
        let mut all: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|f| f.file_name().into_string().unwrap()).collect();
        all.sort();
        all
    };
    let temp = if cfg!(windows) { temp } else { temp.join("sharecrab/working") };
    // (Not beside the video: an empty file is there for a moment, to see whether the folder can be written to.)
    until("a file to work in", || !names(&temp).is_empty());
    let working = child.try_wait().unwrap().is_none();
    child.kill().unwrap();
    child.wait().unwrap();
    let (beside, half) = (names(&dir), names(&temp));
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(working);
    assert_eq!(beside, ["temp", "video.mp4"]);
    assert!(half.len() == 1 && half[0].starts_with(crate::imgtools::MADE), "{half:?}");
}

/// The saving of an edited video is cancelled in the middle, as each type: no new file is beside the
/// video, and the files that were there are as before.
#[test]
#[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
fn a_cancelled_video_leaves_no_file() {
    let _s = mf::Session::start().unwrap();
    let dir = std::env::temp_dir().join(format!("sharecrab-cancel-{}", crate::naming::random_u64()));
    std::fs::create_dir(&dir).unwrap();
    let from = dir.join("video.mp4");
    exact_pictures(&from, 1280, 720, PLAIN, &[Look { colours: &THREE, ..HD }; 300]);
    let end = mf::duration(&from).unwrap();
    let saved = |look: &mf::Look| look.says().and_then(|s| s.strip_prefix("Saving\u{2026} ")?.strip_suffix(" %")?.parse().ok()).unwrap_or(0);
    let edits = convert::Format::EDITED.map(|f| (f, "edited"));
    for (format, what) in edits.into_iter().chain(convert::Format::ALL.iter().map(|&f| (f, "converted"))) {
        // (Not every PC makes these.)
        if format == convert::Format::H265 && mf::H265.name().is_none() || format == convert::Format::Av1 && mf::AV1.name().is_none() {
            continue;
        }
        let before = dir.join(format!("video ({what}).{}", format.ext()));
        std::fs::write(&before, "saved before").unwrap();
        let edit = mf::Edit { parts: vec![(0, end, 0)], ..Default::default() };
        let look = edit.look.clone();
        let file = from.clone();
        let work = std::thread::spawn(move || {
            if what == "edited" {
                return vidtools::export(&file, format, true, &edit).map(|_| ());
            }
            let o = convert::Options { format, quality: 2, width: 0, start: 0., end: 0., fps: 30., sound: true, ffmpeg: None, plain_colours: false };
            crate::imgtools::make_beside(&file, what, format.ext(), &edit.look, |to| convert::convert(&file, to, &o, &edit.look)).map(|_| ())
        });
        until("the first picture", || saved(&look) > 0 || work.is_finished());
        look.stop();
        assert_eq!(work.join().unwrap(), Err("Cancelled.".into()), "{format:?} {what}");
        assert!((1..100).contains(&saved(&look)), "{format:?} {what}");
        assert_eq!(std::fs::read(&before).unwrap(), b"saved before", "{format:?}");
        std::fs::remove_file(before).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "{format:?}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A full drive is said before the work begins, and nothing is left there.
#[test]
fn a_full_drive_is_said_first() {
    let _s = mf::Session::start().unwrap();
    let file = temp("full");
    exact_pictures(&file, 640, 368, PLAIN, &[HD; 60]);
    let full = std::env::temp_dir().join(format!("sharecrab-full-{}", crate::naming::random_u64()));
    std::fs::create_dir(&full).unwrap();
    std::fs::write(full.join("drive is full"), "").unwrap();
    let to = full.join("made.mp4");
    let there = full.join("video.mp4");
    std::fs::copy(&file, &there).unwrap();
    let why = [vidtools::trim(&file, &to, 0., 0.), vidtools::trim(&there, &file.with_extension("made.mp4"), 0., 0.), convert::convert(&file, &to, &convert::Options { format: convert::Format::H264, quality: 3, width: 0, start: 0., end: 0., fps: 10., sound: true, ffmpeg: None, plain_colours: false }, &Default::default())];
    let left = std::fs::read_dir(&full).unwrap().count();
    std::fs::remove_dir_all(&full).unwrap();
    std::fs::remove_file(file).unwrap();
    for said in why {
        let said = said.unwrap_err();
        assert!(said.contains("has no room for this") && said.ends_with(", and 0 MB is free."), "{said}");
    }
    assert_eq!(left, 2);
}

/// All pictures are there, whole and in their colours: played in their own size, and in what is made of
/// them in the largest one, with black beside one of another shape.
#[test]
#[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
fn a_video_can_change_its_size() {
    const PART: usize = 8;
    // (Two in turn: a picture like the one before it may be left out, as that one just stays.)
    let lighter = THREE.map(|c| c.map(|v| v + 8));
    let looks: [Look; PART] = std::array::from_fn(|n| Look { colours: if n % 2 == 0 { &THREE } else { &lighter }, ..HD });
    let _s = mf::Session::start().unwrap();
    for (sizes, vp9) in [([(640, 368), (1280, 736)], false), ([(1280, 736), (640, 368)], false), ([(640, 368), (368, 640)], false), ([(320, 240), (640, 480)], true), ([(640, 368), (368, 640)], true)] {
        let parts = sizes.map(|(w, h)| {
            let file = temp("part");
            exact_pictures(&file, w, h, PLAIN, &looks);
            if !vp9 {
                return file;
            }
            let webm = made(&file, convert::Format::Vp9, 0);
            std::fs::remove_file(file).unwrap();
            webm
        });
        let file = joined(&parts);
        let largest = sizes[usize::from(sizes[1].0 * sizes[1].1 > sizes[0].0 * sizes[0].1)];
        let check = |what: &str, pictures: &[Seen], all: Option<(u32, u32)>| {
            let what = format!("{sizes:?} {vp9} {what}");
            // (The graphics card's converter learns of a new size late: its first picture is still made
            // in the old one, and up to two are lost. VP9 goes on without the card.)
            let late = if !vp9 && ["by Windows", "played"].iter().any(|w| what.ends_with(w)) { 3 } else { 0 };
            assert!((2 * PART - late.min(2)..=2 * PART).contains(&pictures.len()), "{what}: {}", pictures.len());
            let after = pictures.iter().rev().take(PART - late).rev().zip(PART + late..);
            for (p, n) in pictures.iter().take(PART).zip(0..).chain(after) {
                let is = sizes[n / PART];
                let size = (p.1, p.2);
                assert_eq!(size, all.unwrap_or(is), "{what} {n}");
                // How much of the width is the picture.
                let part = (is.0 * size.1 * 1000 / is.1 / size.0).min(1000);
                let near = |c: [u8; 3], to: [u8; 3]| (0..3).all(|i| c[i].abs_diff(to[i]) < 28);
                let colours = [20, 500, 980].map(|x| at(p, 500 - part / 2 + x * part / 1000, 500));
                assert!((0..3).all(|i| near(colours[i], THREE[i])), "{what} {n}: {colours:?}");
                assert!(part > 990 || [10, 990].iter().all(|&x| near(at(p, x, 500), [0; 3])), "{what} {n}");
            }
        };
        for (way, pictures) in seen(&file) {
            check(way, &pictures, None);
        }
        for f in [convert::Format::H264, convert::Format::Vp9] {
            let to = made(&file, f, 0);
            check(&format!("{f:?}"), &seen(&to).swap_remove(3).1, Some(largest));
            std::fs::remove_file(to).unwrap();
        }
        let gif = made(&file, convert::Format::Gif, 0);
        assert_eq!(image::open(&gif).unwrap().into_rgb8().dimensions(), largest);
        std::fs::remove_file(gif).unwrap();
        std::fs::remove_file(file).unwrap();
    }
}

/// Where the graphics card can't go on in a VP9 video, all of its sound is there once, and any picture can be shown.
#[cfg(windows)]
#[test]
fn a_vp9_video_goes_on_without_the_card() {
    let _s = mf::Session::start().unwrap();
    let lighter = THREE.map(|c| c.map(|v| v + 8));
    let looks: [Look; 8] = std::array::from_fn(|n| Look { colours: if n % 2 == 0 { &THREE } else { &lighter }, ..HD });
    let file = joined(&[(320, 240), (640, 480)].map(|(w, h)| {
        let file = temp("part");
        exact_pictures(&file, w, h, PLAIN, &looks);
        made(&file, convert::Format::Vp9, 0)
    }));
    let tone = with_a_tone("tone", 1);
    let mut tracks = stored(&file, &[]);
    tracks.push(stored(&tone, &[]).into_iter().find(|t| t.packets.len() > 100).unwrap());
    let right = |p: &Seen, n: usize| {
        assert_eq!((p.1, p.2), if n < 8 { (320, 240) } else { (640, 480) }, "{n}");
        let to = if n % 2 == 0 { THREE } else { lighter };
        let is = [20, 500, 980].map(|x| at(p, x, 500));
        assert!((0..3).all(|c| (0..3).all(|i| is[c][i].abs_diff(to[c][i]) < 8)), "{n}: {is:?}");
    };
    let mkv = file.with_extension("tone.mkv");
    // (With slow pictures, there's sound between them that wasn't given with the last one.)
    for slower in [1, 5] {
        tracks[0].packets.iter_mut().for_each(|p| p.0 *= slower);
        mkv_with(&mkv, &tracks, 0., false);
        for card in [None, mf::shared_device().and_then(crate::sys::card::shared)] {
            let (mut pictures, mut sound, mut end) = (0, Vec::new(), 0.);
            mf::play_for(&View::new(card, Room::default()), &mkv, 0., |t, out| {
                let picture = match out {
                    Output::Sound(a) => {
                        assert!((t - end).abs() < 0.001, "{t} after {end}");
                        end = t + a.samples.len() as f64 / 96_000.;
                        sound.extend(a.samples.into_iter().step_by(2));
                        return true;
                    }
                    Output::Picture { width, height, bgra, .. } => (t, width, height, bgra),
                    Output::Card(p) => {
                        let (w, px) = from_card(&p);
                        (t, w, px.len() as u32 / 4 / w, px)
                    }
                    _ => return true,
                };
                right(&picture, pictures);
                pictures += 1;
                true
            })
            .unwrap();
            assert_eq!(pictures, 16);
            // The tone has no hole in it. (One period is 2 ms.)
            assert!(end > 2.9 && sound[4800..138_000].windows(110).all(|w| w.iter().any(|v| *v > 9000)), "{end}");
        }
        let mut stills = mf::Stills::open(&mkv, true, &Room::default()).unwrap();
        for n in 0..16 {
            let (sample, time) = stills.read().unwrap().unwrap();
            assert!((time / 10_000).abs_diff(tracks[0].packets[n].0) < 2, "{n} {time}");
            let (w, h, px) = stills.picture(&sample).unwrap();
            right(&(0., w, h, px), n);
        }
        let mut frames = crate::frames::Frames::open(&mkv, &Room::default()).unwrap();
        for n in [0, 7, 8, 9, 11, 14, 3, 13, 15] {
            let p = frames.at(tracks[0].packets[n].0 as f64 / 1000.).unwrap();
            right(&(p.time, p.width, p.height, p.bgra), n);
        }
    }
    // From a time in its larger part, no picture is missing either.
    tracks.truncate(1);
    tracks[0].keys = 8;
    tracks[0].packets.iter_mut().zip(0..).for_each(|(p, n)| p.0 = n * 125);
    mkv_with(&mkv, &tracks, 2000., true);
    let mut n = 8;
    mf::play_for(&View::default(), &mkv, 1., |t, out| {
        if let Output::Picture { width, height, bgra, .. } = out {
            right(&(t, width, height, bgra), n);
            n += 1;
        }
        true
    })
    .unwrap();
    assert_eq!(n, 16);
    [file, mkv, tone].iter().for_each(|f| std::fs::remove_file(f).unwrap());
}

/// Pictures that grow past the size up to which the old colour standard is taken: each has its colours,
/// whether the file names that standard or leaves it to the size.
#[test]
fn colours_stay_right_when_pictures_grow() {
    let _s = mf::Session::start().unwrap();
    let old = Look { colours: &THREE, matrix: 6, k: (0.299, 0.114), full: false };
    let unsaid = [Look { matrix: 2, ..old }, Look { colours: &THREE, matrix: 2, ..HD }];
    for looks in [[old; 2], unsaid, unsaid.map(|l| Look { full: true, ..l })] {
        let parts = [((640, 368), looks[0]), ((1280, 736), looks[1])].map(|((w, h), look)| {
            let file = temp("part");
            exact_pictures(&file, w, h, PLAIN, &[look; 4]);
            file
        });
        let file = joined(&parts);
        for (way, pictures) in seen(&file) {
            // (See `a_video_can_change_its_size`.)
            assert!(pictures.len() == 8 || way == "by Windows" && pictures.len() >= 6, "{way}: {}", pictures.len());
            for (n, p) in pictures.iter().enumerate() {
                let colours = [100, 500, 900].map(|x| at(p, x, 500));
                assert!(colours.as_flattened().iter().zip(THREE.as_flattened()).all(|(a, b)| a.abs_diff(*b) < 6), "{} {} {way} {n}: {colours:?}", looks[0].matrix, looks[0].full);
            }
        }
        std::fs::remove_file(file).unwrap();
    }
}

/// Blocks are whole, so 1080 rows are stored as 1088: that's no change of the size, which would cost pictures.
#[test]
fn hidden_rows_are_no_other_size() {
    let _s = mf::Session::start().unwrap();
    let file = temp("rows");
    exact_pictures(&file, 1920, 1088, Kind { hidden: 4, ..PLAIN }, &[HD; 8]);
    for (way, pictures) in seen(&file) {
        assert_eq!(pictures.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>(), [(1920, 1080); 8], "{way}");
    }
    std::fs::remove_file(file).unwrap();
}

/// The graphics card makes a picture as large as it's shown: the outermost rows and columns are of
/// the picture, too.
#[test]
fn smaller_pictures_have_no_black_edge() {
    let _s = mf::Session::start().unwrap();
    let file = temp("edges");
    for (w, h, turn) in [(720, 1280, 0), (1280, 720, 0), (1280, 720, 1)] {
        exact_pictures(&file, w, h, PLAIN, &[HD; 4]);
        mark(&file, turn);
        for side in (300..700).step_by(7) {
            mf::play_for(&View::new(None, Room::of(side as f32, side as f32)), &file, 0., |_, out| {
                let Output::Picture { width, height, bgra, .. } = out else { return true };
                let p = (0., width, height, bgra);
                for (x, y) in [(500, 0), (500, 999), (0, 500), (999, 500)] {
                    let c = at(&p, x, y);
                    assert!((0..3).all(|i| c[i].abs_diff(RED[0][i]) < 13), "{width} x {height} turned {turn}: {c:?} at {x}, {y}");
                }
                false
            })
            .unwrap();
        }
    }
    std::fs::remove_file(file).unwrap();
}

/// Two videos in one MP4, the second one marked as turned.
fn two(file: &Path, sizes: [(u32, u32); 2]) {
    let parts: Vec<PathBuf> = sizes.iter().map(|&(w, h)| {
        let part = temp("part");
        exact_pictures(&part, w, h, PLAIN, &[Look { colours: &THREE, ..HD }; 12]);
        part
    }).collect();
    beside(file, &parts);
    parts.iter().for_each(|p| std::fs::remove_file(p).unwrap());
}

/// The pictures of each of these as a track of one MP4.
#[cfg(target_os = "linux")]
fn beside(file: &Path, parts: &[PathBuf]) {
    use crate::mp4file::*;
    use std::os::unix::fs::FileExt;
    let from: Vec<_> = parts.iter().map(|p| {
        let (file, mut tracks) = crate::mp4read::open(p).unwrap();
        (file, tracks.remove(0))
    }).collect();
    let tracks = from.iter().map(|(_, t)| Holds::Copied(Copied { sound: false, clock: t.clock, entries: t.entries.clone(), seen: t.seen.clone(), plain: None })).collect();
    let mut out = Mp4::new(std::fs::File::create(file).unwrap(), tracks).unwrap();
    for n in 0..12 {
        for (i, (part, track)) in from.iter().enumerate() {
            let s = &track.samples[n];
            let mut data = vec![0; s.size as usize];
            part.read_exact_at(&mut data, s.at).unwrap();
            out.add(i, &data, s.stays, true).unwrap();
        }
    }
    out.finish().unwrap();
}

/// The pictures of each of these as a track of one MP4.
#[cfg(windows)]
fn beside(file: &Path, parts: &[PathBuf]) {
    use windows::core::HSTRING;
    use windows::Win32::Media::MediaFoundation::*;
    unsafe {
        let out = MFCreateSinkWriterFromURL(&HSTRING::from(file.as_os_str()), None, None).unwrap();
        let v = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let from: Vec<_> = parts.iter().map(|p| {
            let r = MFCreateSourceReaderFromURL(&HSTRING::from(p.as_os_str()), None).unwrap();
            let t = r.GetNativeMediaType(v, 0).unwrap();
            let stream = out.AddStream(&t).unwrap();
            out.SetInputMediaType(stream, &t, None).unwrap();
            (r, stream)
        }).collect();
        out.BeginWriting().unwrap();
        for _ in 0..12 {
            for (r, stream) in &from {
                let (mut flags, mut time, mut s) = (0, 0, None);
                r.ReadSample(v, 0, None, Some(&mut flags), Some(&mut time), Some(&mut s)).unwrap();
                out.WriteSample(*stream, &s.unwrap()).unwrap();
            }
        }
        out.Finalize().unwrap();
    }
}

/// Marks that say how pictures become upright: mirrored ones, those of the first of two picture tracks
/// and those in MKV files count as well, and a trimmed video keeps them.
#[test]
fn every_mark_makes_pictures_upright() {
    let _s = mf::Session::start().unwrap();
    let file = temp("marks");
    // Colours side by side that become so (from the left or the top).
    let check = |what: &str, file: &Path, across: bool, back: bool| {
        for (way, pictures) in seen(file) {
            let p = &pictures[0];
            let size = if across { (640, 368) } else { (368, 640) };
            let is = [100, 500, 900].map(|v| if across { at(p, v, 500) } else { at(p, 500, v) });
            let mut to = THREE;
            if back {
                to.reverse();
            }
            assert!((p.1, p.2) == size && is.as_flattened().iter().zip(to.as_flattened()).all(|(a, b)| a.abs_diff(*b) < 20), "{what} {way}: {} x {} {is:?}", p.1, p.2);
        }
    };
    let make = |file: &Path| exact_pictures(file, 640, 368, PLAIN, &[Look { colours: &THREE, ..HD }; 4]);
    let to = file.with_extension("trimmed.mp4");
    for (mark, across, back) in [([-1, 0, 0, 1], true, true), ([1, 0, 0, -1], true, false), ([0, 1, 1, 0], false, false), ([0, -1, -1, 0], false, true)] {
        make(&file);
        set_marks(&file, &[mark]);
        check(&format!("{mark:?}"), &file, across, back);
        vidtools::trim(&file, &to, 0., 0.).unwrap();
        check(&format!("{mark:?} trimmed"), &to, across, back);
    }
    for (marks, across) in [([[1, 0, 0, 1], [0, 1, -1, 0]], true), ([[0, 1, -1, 0], [1, 0, 0, 1]], false)] {
        two(&file, [(640, 368), (320, 240)]);
        set_marks(&file, &marks);
        check(&format!("two, {marks:?}"), &file, across, false);
        vidtools::trim(&file, &to, 0., 0.).unwrap();
        check(&format!("two, {marks:?} trimmed"), &to, across, false);
    }
    make(&file);
    for (yaw, roll, across, back) in [(0., 0., true, false), (0., -90., false, false), (0., 90., false, true), (0., 180., true, true), (180., 0., true, true), (180., -90., false, true)] {
        let mkv = as_mkv(&file, &el(0x7670, &[num(0x7671, 0), real(0x7673, yaw), real(0x7674, 0.), real(0x7675, roll)].concat()));
        check(&format!("mkv {yaw} {roll}"), &mkv, across, back);
        vidtools::trim(&mkv, &to, 0., 0.).unwrap();
        check(&format!("mkv {yaw} {roll} trimmed"), &to, across, back);
        std::fs::remove_file(mkv).unwrap();
    }
    [file, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
}

/// Columns on the left and rows at the top that aren't shown: no way to read it shows them or loses
/// others for them, also from a place in the middle.
#[test]
#[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
fn hidden_edges_stay_hidden() {
    let _s = mf::Session::start().unwrap();
    let file = temp("hidden");
    exact_pictures(&file, 640, 368, Kind { before: 4, ..PLAIN }, &[Look { colours: &THREE, ..HD }; 12]);
    let part = file.with_extension("part.mp4");
    convert::convert(&file, &part, &convert::Options { format: convert::Format::H264, quality: 3, width: 0, start: 0.2, end: 0., fps: 10., sound: true, ffmpeg: None, plain_colours: false }, &Default::default()).unwrap();
    let mkv = as_mkv(&file, &[]);
    for (file, count) in [(&file, 12), (&part, 6), (&mkv, 12)] {
        for (way, pictures) in seen(file) {
            assert_eq!(pictures.len(), count, "{way}");
            for p in &pictures {
                assert_eq!((p.1, p.2), (632, 360), "{way}");
                for (x, n) in [(2, 0), (500, 1), (997, 2)] {
                    for y in [3, 996] {
                        let c = at(p, x, y);
                        assert!((0..3).all(|i| c[i].abs_diff(THREE[n][i]) < 25), "{way}: {c:?} at {x}, {y}");
                    }
                }
            }
        }
        std::fs::remove_file(file).unwrap();
    }
}

/// Jumps in a file whose pictures are decoded here: to where the file says that decoding can begin, though
/// it can't, and back to pictures of another size.
#[test]
fn jumps_find_their_picture_with_hidden_edges() {
    let _s = mf::Session::start().unwrap();
    let hidden = Kind { before: 4, one_start: true, ..PLAIN };
    // Two pictures at a time have their own grey.
    let grey = |n: usize| [40 + 2 * (n as u8 & !1); 3];
    let greys: Vec<[[u8; 3]; 1]> = (0..90).map(|n| [grey(n)]).collect();
    let looks: Vec<Look> = greys.iter().map(|c| Look { colours: c, ..HD }).collect();
    let near = |p: &(u32, u32, Vec<u8>), n: usize| {
        let c = at(&(0., p.0, p.1, p.2.clone()), 998, 998);
        assert!((0..3).all(|i| c[i].abs_diff(grey(n)[i]) < 2), "{n}: {c:?}");
    };
    let file = temp("jumps");
    exact_pictures(&file, 320, 240, hidden, &looks);
    let mut video = mf::Stills::open(&file, false, &Default::default()).unwrap();
    for n in [81usize, 10, 0, 71, 88, 89] {
        video.jump(n as i64 * 333_333).unwrap();
        let (sample, time) = std::iter::repeat_with(|| video.read().unwrap().unwrap()).find(|s| s.1 + 10_000 >= n as i64 * 333_333).unwrap();
        assert!(time - (n as i64 * 333_333) < 10_000, "{n}: {time}");
        near(&video.picture(&sample).unwrap(), n);
    }
    drop(video);
    std::fs::remove_file(&file).unwrap();
    let parts = [((320, 240), 0), ((480, 368), 30)].map(|((w, h), from)| {
        let file = temp("part");
        exact_pictures(&file, w, h, hidden, &looks[from..from + 30]);
        file
    });
    let file = joined(&parts);
    let mut video = mf::Stills::open(&file, false, &Default::default()).unwrap();
    for (n, size) in [(41i64, (472, 360)), (0, (312, 232)), (45, (472, 360)), (21, (312, 232))] {
        video.jump(n * 333_333).unwrap();
        // (The times of an MKV are whole milliseconds.)
        let (sample, _) = std::iter::repeat_with(|| video.read().unwrap().unwrap()).find(|s| s.1 + 20_000 >= n * 333_333).unwrap();
        let p = video.picture(&sample).unwrap();
        assert_eq!((p.0, p.1), size, "{n}");
        near(&p, n as usize);
    }
    drop(video);
    std::fs::remove_file(file).unwrap();
}

/// A WebM file says its colour standard in up to three places that can differ: the formula, the colours, and
/// in the pictures. They are stored by the formula.
#[test]
fn webm_colours_go_by_the_right_mark() {
    let _s = mf::Session::start().unwrap();
    let file = temp("colours");
    for (w, h) in [(640, 368), (1280, 736)] {
        exact_pictures(&file, w, h, PLAIN, &[HD; 4]);
        // (Stored as BT.709.)
        let webm = made(&file, convert::Format::Vp9, 0);
        // What the pictures say (0: nothing, 1: BT.601, 2: BT.709), the colours and the formula (0: not there).
        for (inside, colours, formula) in [(2, 1, 1), (2, 6, 1), (2, 2, 1), (2, 1, 6), (2, 6, 6), (2, 2, 6), (2, 0, 0), (2, 6, 0), (2, 6, 2), (1, 0, 0), (1, 1, 0), (0, 0, 0), (0, 1, 0), (0, 6, 0)] {
            let mut said = vec![num(0x55B9, 1)];
            said.extend((formula > 0).then(|| num(0x55B1, formula)));
            said.extend([0x55BA, 0x55BB].into_iter().filter(|_| colours > 0).map(|id| num(id, colours)));
            let mut tracks = stored(&webm, &if said.len() > 1 { el(0x55B0, &said.concat()) } else { Vec::new() });
            let says = &mut tracks[0].packets[0].1[4];
            assert_eq!(*says >> 5, 2);
            *says = *says & 0x1F | inside << 5;
            let marked = file.with_extension("mkv");
            mkv(&marked, &tracks);
            let hd = match (inside, colours, formula) {
                (.., 1) => true,
                (.., 6) => false,
                (0, 0, _) => h > 576,
                (0, ..) => colours == 1,
                _ => inside == 2,
            };
            // (BT.601 makes this of the same values.)
            let to = if hd { RED[0] } else { [190, 68, 61] };
            for (way, pictures) in seen(&marked) {
                let c = at(&pictures[0], 500, 500);
                assert!((0..3).all(|i| c[i].abs_diff(to[i]) < 5), "{h} rows, {inside} {colours} {formula} {way}: {c:?}");
            }
            std::fs::remove_file(marked).unwrap();
        }
        std::fs::remove_file(webm).unwrap();
    }
    std::fs::remove_file(file).unwrap();
}

/// Pixels that aren't square: the picture has the shape that is meant, however the file says it, and
/// none of its colours is cut off or has a bar beside it.
#[test]
#[cfg_attr(all(target_os = "linux", not(feature = "h264")), ignore = "It makes a video with H.264.")]
fn pictures_get_the_shape_that_is_meant() {
    let _s = mf::Session::start().unwrap();
    let file = temp("shape");
    for (w, h, shape, to) in [(720, 576, (4, 3), (960, 576)), (720, 576, (3, 4), (720, 768)), (1440, 736, (4, 3), (1920, 736)), (720, 480, (32, 27), (854, 480))] {
        let check = |what: &str, file: &Path, turn: u8| {
            for (way, pictures) in seen(file) {
                let p = &pictures[0];
                assert_eq!((p.1, p.2), crate::gpu::turned_size(to, turn), "{what} {way}");
                for (x, n) in [(1, 0), (500, 1), (998, 2)] {
                    for y in [1, 998] {
                        let c = if turn == 0 { at(p, x, y) } else { at(p, y, x) };
                        assert!((0..3).all(|i| c[i].abs_diff(THREE[n][i]) < 25), "{shape:?} {what} {way}: {c:?} at {x}, {y}");
                    }
                }
            }
        };
        // A copy without encoding also says it itself.
        let trimmed = |what: &str, from: &Path, turn: u8| {
            let cut = file.with_extension("cut.mp4");
            vidtools::trim(from, &cut, 0., 0.).unwrap();
            check(&format!("{what} trimmed"), &cut, turn);
            let marks = crate::marks::of(&cut);
            assert!(marks.turn == turn && crate::marks::alike(marks.shape.unwrap_or((1, 1)), shape), "other players need it: {what} {marks:?}");
            std::fs::remove_file(cut).unwrap();
        };
        let look = [Look { colours: &THREE, ..HD }; 4];
        // Said by the MP4 and by the pictures, and by the pictures alone.
        for says in [true, false] {
            exact_pictures(&file, w, h, Kind { shape: (shape, says), ..PLAIN }, &look);
            check(&format!("mp4 {says}"), &file, 0);
            trimmed(&format!("mp4 {says}"), &file, 0);
        }
        // Only by the MKV, and by the pictures in it.
        let stored = as_mkv(&file, &[]);
        check("mkv", &stored, 0);
        trimmed("mkv", &stored, 0);
        std::fs::remove_file(stored).unwrap();
        exact_pictures(&file, w, h, PLAIN, &look);
        let said = as_mkv(&file, &[num(0x54B0, (w * shape.0).into()), num(0x54BA, (h * shape.1).into()), num(0x54B2, 3)].concat());
        check("mkv says it", &said, 0);
        trimmed("mkv says it", &said, 0);
        std::fs::remove_file(said).unwrap();
        exact_pictures(&file, w, h, Kind { shape: (shape, true), ..PLAIN }, &look);
        mark(&file, 1);
        check("turned", &file, 1);
        trimmed("turned", &file, 1);
        for f in [convert::Format::H264, convert::Format::Vp9] {
            let to = made(&file, f, 0);
            check(&format!("{f:?}"), &to, 1);
            std::fs::remove_file(to).unwrap();
        }
    }
    std::fs::remove_file(file).unwrap();
}

/// Windows' reader can fail to jump in an MKV after something was read, now and then: it gave an error, or
/// went on from where it was, which took minutes in a long video.
#[test]
fn every_jump_in_an_mkv_is_right() {
    let _s = mf::Session::start().unwrap();
    let file = temp("jumps");
    // Whole pictures only each three seconds; the others say that they are the same.
    exact_pictures(&file, 64, 64, Kind { one_start: true, ..PLAIN }, &[HD; 90]);
    let mut tracks = stored(&file, &[]);
    let one = tracks[0].packets.clone();
    tracks[0].packets = (0..10).flat_map(|k| one.iter().map(move |p| (p.0 + k * 3000, p.1.clone()))).collect();
    tracks[0].keys = 90;
    let mkv = file.with_extension("mkv");
    mkv_with(&mkv, &tracks, 30_000., true);
    for round in 0..15 {
        let mut video = mf::Stills::open(&mkv, false, &Room::default()).unwrap();
        video.read().unwrap();
        for (to, key) in [(56, 30), (169, 150), (281, 270), (33, 30), (222, 210)] {
            video.jump(to * 1_000_000).unwrap();
            let mut times = std::iter::repeat_with(|| video.read().unwrap().unwrap().1);
            let first = times.next().unwrap();
            assert!((first - key * 1_000_000).abs() <= 10_000, "{round}: {first} for {to}");
            times.find(|t| t + 10_000 >= to * 1_000_000);
        }
    }
    [file, mkv].iter().for_each(|f| std::fs::remove_file(f).unwrap());
}

/// Every picture of a sheet is as large as the first, with black beside one of another shape.
#[test]
fn a_sheet_can_have_pictures_of_many_sizes() {
    let _s = mf::Session::start().unwrap();
    let other = [THREE[1], THREE[2], THREE[0]];
    for sizes in [[(640, 368), (1280, 736)], [(1280, 736), (640, 368)], [(640, 368), (368, 640)]] {
        let parts = [(sizes[0], &THREE), (sizes[1], &other)].map(|((w, h), colours)| {
            let file = temp("part");
            exact_pictures(&file, w, h, PLAIN, &[Look { colours, ..HD }; 60]);
            file
        });
        let file = joined(&parts);
        let to = file.with_extension("png");
        vidtools::sheet(&file, &to, 4, 1).unwrap();
        let sheet = image::open(&to).unwrap().to_rgb8();
        let (w, h) = ((sheet.width() - 30) / 4, sheet.height() - 32);
        for n in 0..4u32 {
            let (is, colours) = (sizes[n as usize / 2], if n < 2 { THREE } else { other });
            let part = (is.0 * h * 1000 / is.1 / w).min(1000);
            let at = |x: u32| sheet.get_pixel(6 + n * (w + 6) + w * x / 1000, 26 + h / 2).0;
            for (x, c) in [20, 500, 980].map(|x| 500 - part / 2 + x * part / 1000).into_iter().zip(colours) {
                let p = at(x);
                assert!((0..3).all(|i| p[i].abs_diff(c[i]) < 25), "{sizes:?} {n} {x}: {p:?}");
            }
            assert!(part > 990 || [10, 990].iter().all(|x| at(*x) < [25; 3]), "{sizes:?} {n}");
        }
        [file, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
    }
}

/// A piece of a longer video that keeps its times, from a minute on: its sheet has pictures from all of it, and
/// a GIF of it has its length and tells how far it is from its own beginning.
#[test]
fn a_piece_with_late_times_is_whole() {
    let _s = mf::Session::start().unwrap();
    let other = [THREE[1], THREE[2], THREE[0]];
    let parts = [&THREE, &other].map(|colours| {
        let file = temp("piece");
        exact_pictures(&file, 640, 368, PLAIN, &[Look { colours, ..HD }; 60]);
        file
    });
    let file = joined(&parts);
    let mut tracks = stored(&file, &[]);
    tracks[0].packets.iter_mut().for_each(|p| p.0 += 60_000);
    let mkv = file.with_extension("late.mkv");
    mkv_with(&mkv, &tracks, 64_000., true);
    assert!((crate::matroska::begins(&mkv).unwrap() - 60.).abs() < 0.01);
    let to = file.with_extension("png");
    vidtools::sheet(&mkv, &to, 2, 1).unwrap();
    let sheet = image::open(&to).unwrap().to_rgb8();
    let w = (sheet.width() - 18) / 2;
    for (n, colours) in [&THREE, &other].into_iter().enumerate() {
        let p = sheet.get_pixel(6 + n as u32 * (w + 6) + w / 2, sheet.height() / 2).0;
        assert!((0..3).all(|i| p[i].abs_diff(colours[1][i]) < 25), "{n}: {p:?}");
    }
    let (mut told, look) = (Vec::new(), mf::Look::default());
    let end = vidtools::frames(&mkv, 0., 0., 5., 64, &look, None, &[], |_, _| {
        told.push(look.says().unwrap());
        Ok(())
    });
    assert!((end.unwrap() as f64 / 1e7 - 4.).abs() < 0.1);
    assert!(told[0].ends_with(" 0 %") && told[10].ends_with(" 25 %"), "{told:?}");
    [file, mkv, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
}

/// An MP4 in parts that doesn't say its length, as browsers record, with pictures that stay long after their
/// part has ended, and sound that ends early: everything works from any time, also from between two parts.
#[test]
fn an_mp4_in_parts_can_be_edited_from_anywhere() {
    let _s = mf::Session::start().unwrap();
    let file = temp("parts");
    // Each part of its own colour: from 0 s, from 1.2 s and from 4 s, a second long but the first.
    let starts = [0., 1.2, 4.];
    let looks: Vec<Look> = (0..70).map(|n| Look { colours: &THREE[[n >= 10, n >= 40].iter().filter(|b| **b).count()..][..1], ..HD }).collect();
    let near = |p: [u8; 3], n: usize| p.iter().zip(THREE[n]).all(|(a, b)| a.abs_diff(b) < 25);
    let shown = |t: f64| starts.iter().rposition(|s| *s <= t + 0.001).unwrap();
    for sound in [false, true] {
        exact_pictures(&file, 320, 240, Kind { sound, ..PLAIN }, &looks);
        in_parts(&file, &[(10, 0., true), (30, 1.2, true), (30, 4., false)]);
        assert_eq!(mf::duration(&file), Some(50_000_000));
        let (long, sounds, _) = mf::facts(&file).unwrap();
        assert_eq!((long, sounds), (5., usize::from(sound)));
        for card in [false, true] {
            let mut video = mf::Stills::open(&file, card, &Room::default()).unwrap();
            // (Backwards, so that every one is a jump.)
            for n in (0..100).rev() {
                let t = n as f64 * 0.05;
                video.jump((t * 1e7) as i64).unwrap();
                let first = video.read().unwrap().unwrap().1 as f64 / 1e7;
                assert!(first <= t + 0.001 && first >= starts[shown(t)] - 0.001, "{sound} {card} {t}: {first}");
            }
        }
        // A player begins with the picture that is on the screen.
        for (t, is) in [(0.7, 0), (2.7, 1), (4.5, 2)] {
            let mut first = None;
            mf::play_for(&View::default(), &file, t, |_, out| {
                if let Output::Picture { width, height, bgra, .. } = out {
                    first.get_or_insert(at(&(0., width, height, bgra), 500, 500));
                }
                first.is_none()
            }).unwrap();
            assert!(first.is_some_and(|p| near(p, is)), "{sound} {t}: {first:?}");
        }
        // Two parts as one new video: 0.7 to 1.7 s, where the first picture still stands, and 4.2 to 4.8 s.
        let edit = || mf::Edit { parts: vec![(7_000_000, 17_000_000, 0), (42_000_000, 48_000_000, 0)], ..Default::default() };
        for format in [MP4, convert::Format::Vp9, convert::Format::Gif] {
            let to = vidtools::export(&file, format, true, &edit()).unwrap();
            if format != convert::Format::Gif {
                let mut seen = Vec::new();
                mf::decode_from(&to, 0, |px, w, h, t| {
                    let p = &px[((h / 2 * w + w / 2) * 4) as usize..];
                    seen.push((t as f64 / 1e7, [p[0], p[1], p[2]]));
                    true
                }).unwrap();
                for (t, is) in [(0., 0), (0.6, 1), (0.95, 1), (1.1, 2), (1.5, 2)] {
                    let p = seen.iter().rfind(|p| p.0 <= t + 0.001).unwrap();
                    assert!(near(p.1, is), "{sound} {format:?} {t}: {p:?}");
                }
            }
            std::fs::remove_file(to).unwrap();
        }
        // From the key picture before, also where the sound has ended.
        let to = file.with_extension("trim.mp4");
        for (start, end, long) in [(0.7, 2., 2.), (4.5, 4.8, 0.8)] {
            vidtools::trim(&file, &to, start, end).unwrap();
            let is = mf::duration(&to).unwrap() as f64 / 1e7;
            assert!((is - long).abs() < 0.1, "{sound} {start}: {is}");
        }
        std::fs::remove_file(to).unwrap();
        // Ten pictures of 0.5 s each, from 0.25 s on.
        let to = file.with_extension("png");
        vidtools::sheet(&file, &to, 10, 1).unwrap();
        let sheet = image::open(&to).unwrap().to_rgb8();
        for n in 0..10u32 {
            let p = sheet.get_pixel(6 + n * 326 + 160, 26 + 120).0;
            assert!(near(p, shown(0.25 + n as f64 * 0.5)), "{sound} {n}: {p:?}");
        }
        std::fs::remove_file(to).unwrap();
    }
    std::fs::remove_file(file).unwrap();
}

/// In an MP4 in parts, sound that begins late, has a hole or belongs to a part of a single picture is heard
/// from the right time on, wherever playing begins.
#[test]
fn sound_in_parts_can_have_holes() {
    let _s = mf::Session::start().unwrap();
    let file = temp("holes");
    exact_pictures(&file, 320, 240, Kind { sound: true, ..PLAIN }, &[HD; 70]);
    let whole = std::fs::read(&file).unwrap();
    // The parts, and where playing begins: which picture and which sound come first.
    for (parts, begins) in [
        (vec![(10, 0., false), (30, 1.2, true), (30, 4., false)], [(0.5, 0.5, 1.2), (2.8, 2.8, f64::MAX), (4.5, 4.5, f64::MAX)]),
        (vec![(10, 0., true), (30, 1.2, false), (30, 4., true)], [(0.5, 0.5, 4.), (1.7, 1.7, 4.), (4.5, 4.5, 4.5)]),
        (vec![(10, 0.5, true), (1, 31. / 30., false), (30, 4., true)], [(0.1, 0.5, 0.5), (2., 2., 4.), (4.5, 4.5, 4.5)]),
    ] {
        std::fs::write(&file, &whole).unwrap();
        in_parts(&file, &parts);
        for (start, picture, sound) in begins {
            let (mut first, mut heard) = (f64::MAX, f64::MAX);
            mf::play_for(&View::default(), &file, start, |t, out| {
                match out {
                    Output::Picture { .. } => first = first.min(t),
                    Output::Sound(..) => heard = heard.min(t),
                    _ => {}
                }
                true
            }).unwrap();
            assert!((first - picture).abs() < 0.04 && (heard == sound || (heard - sound).abs() < 0.05), "{parts:?} {start}: {first} {heard}");
            let mut video = mf::Stills::open(&file, false, &Room::default()).unwrap();
            video.jump((start * 1e7) as i64).unwrap();
            let key = video.read().unwrap().unwrap().1 as f64 / 1e7;
            let right = parts.iter().map(|p| p.1).rfind(|s| *s <= start).unwrap_or(parts[0].1);
            assert!((key - right).abs() < 0.001, "{parts:?} {start}: {key}");
            // A trim begins with that picture, wherever the sound is read from.
            let to = file.with_extension("trim.mp4");
            vidtools::trim(&file, &to, start, 4.9).unwrap();
            let long = mf::duration(&to).unwrap() as f64 / 1e7;
            assert!((long - (4.9 - right)).abs() < 0.1, "{parts:?} {start}: {long}");
            std::fs::remove_file(to).unwrap();
        }
    }
    std::fs::remove_file(file).unwrap();
}
