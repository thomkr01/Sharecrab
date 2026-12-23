//! Test files that few programs make, and what reading and converting makes of them.

use crate::convert;
use crate::icons::Room;
use crate::playback::{tests::*, Output, View};
use crate::rec_native::mf;
use crate::vidtools;
use std::path::{Path, PathBuf};
use symphonia::core::codecs::{audio::well_known::CODEC_ID_AAC, video::well_known::CODEC_ID_H264, CodecParameters};

/// An EBML element: what MKV and WebM files are made of.
fn el(id: u32, body: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = id.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
    out.extend((body.len() as u64 | 1 << 56).to_be_bytes());
    out.extend(body);
    out
}

fn num(id: u32, v: u64) -> Vec<u8> {
    el(id, &v.to_be_bytes())
}

fn real(id: u32, v: f64) -> Vec<u8> {
    el(id, &v.to_be_bytes())
}

/// A track for `mkv`: what it is, and its packets with their times in milliseconds.
struct Track {
    head: Vec<u8>,
    /// H.264's description of the pictures, as it's put before a picture.
    first: Vec<u8>,
    packets: Vec<(i64, Vec<u8>)>,
}

/// The tracks of a file as they're stored there, each video track with `more` in its description of the picture.
fn stored(file: &Path, more: &[u8]) -> Vec<Track> {
    use symphonia::core::{formats::probe::Hint, io::MediaSourceStream};
    let source = MediaSourceStream::new(Box::new(std::fs::File::open(file).unwrap()), Default::default());
    let mut reader = symphonia::default::get_probe().probe(&Hint::new(), source, Default::default(), Default::default()).unwrap();
    let mut out = Vec::new();
    for t in reader.tracks() {
        let mut inline = Vec::new();
        let head = match t.codec_params.as_ref().unwrap() {
            CodecParameters::Video(v) => {
                let h264 = v.codec == CODEC_ID_H264;
                let first = v.extra_data.first().map(|e| e.data.to_vec()).filter(|_| h264);
                // (One of each, with lengths of 2 bytes there and of 4 bytes in a packet.)
                if let Some(d) = &first {
                    let long = usize::from(d[6]) << 8 | usize::from(d[7]);
                    for unit in [&d[6..8 + long], &d[9 + long..]] {
                        inline.extend([0, 0]);
                        inline.extend(unit);
                    }
                }
                let (w, h) = (v.width.unwrap(), v.height.unwrap());
                let look = [num(0xB0, w.into()), num(0xBA, h.into()), more.to_vec()].concat();
                [num(0x83, 1), el(0x86, if h264 { b"V_MPEG4/ISO/AVC" } else { b"V_VP9" }), first.map_or(Vec::new(), |f| el(0x63A2, &f)), el(0xE0, &look)].concat()
            }
            CodecParameters::Audio(a) => {
                assert_eq!(a.codec, CODEC_ID_AAC);
                let sound = [real(0xB5, 48_000.), num(0x9F, 2)].concat();
                [num(0x83, 2), el(0x86, b"A_AAC"), el(0x63A2, a.extra_data.as_ref().unwrap()), el(0xE1, &sound)].concat()
            }
            _ => panic!("another kind of track"),
        };
        out.push((t.id, t.time_base.unwrap(), Track { head, first: inline, packets: Vec::new() }));
    }
    while let Ok(Some(p)) = reader.next_packet() {
        let (_, clock, track) = out.iter_mut().find(|t| t.0 == p.track_id).unwrap();
        track.packets.push(((clock.calc_time_saturating(p.pts).as_secs_f64() * 1000.).round() as i64, p.data.to_vec()));
    }
    out.into_iter().map(|t| t.2).collect()
}

/// An MKV file of these tracks, with 30 pictures a second. (Every packet is marked as a key picture.)
fn mkv(file: &Path, tracks: &[Track]) {
    let mut all: Vec<(i64, usize, &[u8])> = tracks.iter().enumerate().flat_map(|(n, t)| t.packets.iter().map(move |p| (p.0, n, &p.1[..]))).collect();
    all.sort_by_key(|p| p.0);
    let long = all.last().unwrap().0 as f64 + 33.;
    let head: Vec<u8> = tracks.iter().enumerate().flat_map(|(n, t)| el(0xAE, &[num(0xD7, n as u64 + 1), num(0x73C5, n as u64 + 1), num(0x9C, 0), num(0x23_E383, 33_333_333), t.head.clone()].concat())).collect();
    let mut body = [el(0x1549_A966, &[num(0x2A_D7B1, 1_000_000), real(0x4489, long), el(0x4D80, b"test"), el(0x5741, b"test")].concat()), el(0x1654_AE6B, &head)].concat();
    for part in all.chunk_by(|a, b| a.0 / 1000 == b.0 / 1000) {
        let start = part[0].0;
        let blocks: Vec<u8> = part.iter().flat_map(|(t, n, data)| el(0xA3, &[&[0x81 + *n as u8][..], &((t - start) as i16).to_be_bytes(), &[0x80], data].concat())).collect();
        body.extend(el(0x1F43_B675, &[num(0xE7, start as u64), blocks].concat()));
    }
    let first = [num(0x4286, 1), num(0x42F7, 1), num(0x42F2, 4), num(0x42F3, 8), el(0x4282, b"matroska"), num(0x4287, 4), num(0x4285, 2)].concat();
    std::fs::write(file, [el(0x1A45_DFA3, &first), el(0x1853_8067, &body)].concat()).unwrap();
}

fn as_mkv(file: &Path, more: &[u8]) -> PathBuf {
    let to = file.with_extension("mkv");
    mkv(&to, &stored(file, more));
    to
}

/// The pictures of a file as B,G,R,X, each way they are read.
fn seen(file: &Path) -> Vec<(&'static str, Vec<(f64, u32, u32, Vec<u8>)>)> {
    let mut all = Vec::new();
    let mut way = |name: &'static str, run: &dyn Fn(&mut dyn FnMut(f64, Output) -> bool) -> Result<(), String>| {
        let mut pictures = Vec::new();
        let done = run(&mut |t, out| {
            match out {
                Output::Picture { width, height, bgra, .. } => pictures.push((t, width, height, bgra)),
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
    let said = convert::convert(file, &to, &convert::Options { format, quality: 3, width, start: 0., end: 0., fps: 10., sound: true, ffmpeg: None });
    println!("{format:?}: {said:?}");
    to
}

/// The colour at a place given in thousandths of the sides.
fn at((_, w, h, px): &(f64, u32, u32, Vec<u8>), x: u32, y: u32) -> [u8; 3] {
    let p = &px[((h * y / 1000 * w + w * x / 1000) * 4) as usize..][..3];
    [p[2], p[1], p[0]]
}

const THREE: [[u8; 3]; 3] = [[200, 80, 60], [60, 160, 80], [50, 70, 190]];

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

/// A second without sound in the middle: what comes after it stays with its pictures.
#[test]
fn sound_after_a_gap_keeps_its_time() {
    let _s = mf::Session::start().unwrap();
    let file = temp("gap");
    let wr = mf::Writer::new(&file, 320, 240, 30, 2000, 1).unwrap();
    for i in 0..90u64 {
        wr.write(&vec![128u8; 320 * 240 * 4], i as i64 * 333_333, 333_333).unwrap();
        wr.write_audio(0, i * 1600, &(i * 1600..(i + 1) * 1600).flat_map(|k| [((k as f64 * 0.06).sin() * 12_000.) as i16; 2]).collect::<Vec<_>>()).unwrap();
    }
    wr.finish().unwrap();
    let mut tracks = stored(&file, &[]);
    let sound = tracks.iter_mut().find(|t| t.packets.len() > 100).unwrap();
    sound.packets.retain(|p| !(1000..2000).contains(&p.0));
    let gap = file.with_extension("mkv");
    mkv(&gap, &tracks);
    let files: Vec<PathBuf> = [convert::Format::H264, convert::Format::Vp9, convert::Format::Wmv].into_iter().filter(|f| f.possible(|| {})).map(|f| made(&gap, f, 0)).collect();
    for f in [&gap].into_iter().chain(&files) {
        let heard = loud(f);
        let near = |t: f64, at: f64| (t - at).abs() < 0.07;
        assert!(heard.len() == 2 && near(heard[0].1, 1.) && near(heard[1].0, 2.) && near(heard[1].1, 3.), "{}: {heard:?}", f.display());
    }
    [&file, &gap].into_iter().chain(&files).for_each(|f| std::fs::remove_file(f).unwrap());
}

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
        .envs([("SHARECRAB_CONVERT", &from), ("TEMP", &temp), ("TMP", &temp), ("XDG_CACHE_HOME", &temp)])
        .spawn()
        .unwrap();
    let names = |dir: &Path| {
        let mut all: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|f| f.file_name().into_string().unwrap()).collect();
        all.sort();
        all
    };
    let temp = if cfg!(windows) { temp } else { temp.join("sharecrab/working") };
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

/// The pictures of these files one after the other in one file.
fn joined(files: &[PathBuf]) -> PathBuf {
    let mut all: Vec<Track> = Vec::new();
    for file in files {
        for mut t in stored(file, &[]) {
            let after = all.first().map_or(0, |a| a.packets.last().unwrap().0 + 33);
            for p in &mut t.packets {
                p.0 += after;
                p.1.splice(..0, t.first.clone());
            }
            if after == 0 { all.push(t) } else { all[0].packets.extend(t.packets) }
        }
        std::fs::remove_file(file).unwrap();
    }
    let to = temp("joined").with_extension("mkv");
    mkv(&to, &all);
    to
}

/// All pictures are there, whole and in their colours. Where they stay the first size, one of
/// another shape has black beside it.
#[test]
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
        let check = |what: &str, pictures: &[(f64, u32, u32, Vec<u8>)]| {
            let what = format!("{sizes:?} {vp9} {what}");
            assert_eq!(pictures.len(), 2 * PART, "{what}");
            for (n, p) in pictures.iter().enumerate() {
                let is = sizes[n / PART];
                let size = (p.1, p.2);
                assert!(size == is || size == sizes[0], "{what} {n}: {size:?}");
                // How much of the width is the picture.
                let part = (is.0 * size.1 * 1000 / is.1 / size.0).min(1000);
                let near = |c: [u8; 3], to: [u8; 3]| (0..3).all(|i| c[i].abs_diff(to[i]) < 28);
                let colours = [20, 500, 980].map(|x| at(p, 500 - part / 2 + x * part / 1000, 500));
                assert!((0..3).all(|i| near(colours[i], THREE[i])), "{what} {n}: {colours:?}");
                assert!(part > 990 || [10, 990].iter().all(|&x| near(at(p, x, 500), [0; 3])), "{what} {n}");
            }
        };
        for (way, pictures) in seen(&file) {
            check(way, &pictures);
        }
        for f in [convert::Format::H264, convert::Format::Vp9] {
            let to = made(&file, f, 0);
            check(&format!("{f:?}"), &seen(&to).swap_remove(3).1);
            std::fs::remove_file(to).unwrap();
        }
        let gif = made(&file, convert::Format::Gif, 0);
        assert_eq!(image::open(&gif).unwrap().into_rgb8().dimensions(), sizes[0]);
        std::fs::remove_file(gif).unwrap();
        std::fs::remove_file(file).unwrap();
    }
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

/// Every track's marks, in the file's order.
fn set_marks(file: &Path, marks: &[[i32; 4]]) {
    let mut d = std::fs::read(file).unwrap();
    let places: Vec<usize> = (0..d.len() - 4).filter(|&i| &d[i..i + 4] == b"tkhd").collect();
    for (at, m) in places.iter().zip(marks) {
        let at = at + 4 + if d[at + 4] == 1 { 52 } else { 40 };
        for (n, v) in [m[0], m[1], 0, m[2], m[3]].into_iter().enumerate() {
            d[at + n * 4..][..4].copy_from_slice(&(v << 16).to_be_bytes());
        }
    }
    std::fs::write(file, d).unwrap();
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
fn hidden_edges_stay_hidden() {
    let _s = mf::Session::start().unwrap();
    let file = temp("hidden");
    exact_pictures(&file, 640, 368, Kind { before: 4, ..PLAIN }, &[Look { colours: &THREE, ..HD }; 12]);
    let part = file.with_extension("part.mp4");
    convert::convert(&file, &part, &convert::Options { format: convert::Format::H264, quality: 3, width: 0, start: 0.2, end: 0., fps: 10., sound: true, ffmpeg: None }).unwrap();
    for (file, count) in [(&file, 12), (&part, 6)] {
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

/// A WebM file says its colour standard in two parts that can differ. The pictures are stored by one of them.
#[test]
fn webm_colours_go_by_the_right_mark() {
    let _s = mf::Session::start().unwrap();
    let file = temp("colours");
    exact_pictures(&file, 640, 368, PLAIN, &[HD; 4]);
    // (Stored as BT.709.)
    let webm = made(&file, convert::Format::Vp9, 0);
    let colour = |primaries, matrix| {
        let marked = as_mkv(&webm, &el(0x55B0, &[num(0x55B1, matrix), num(0x55B9, 1), num(0x55BA, primaries), num(0x55BB, primaries)].concat()));
        let all: Vec<_> = seen(&marked).iter().map(|(way, p)| (*way, at(&p[0], 500, 500))).collect();
        std::fs::remove_file(marked).unwrap();
        all
    };
    let near = |c: [u8; 3], to: [u8; 3]| (0..3).all(|i| c[i].abs_diff(to[i]) < 5);
    for (primaries, matrix) in [(1, 1), (6, 1), (2, 1), (1, 6), (6, 6), (2, 6)] {
        // (BT.601 makes this of the same values.)
        let to = if matrix == 1 { RED[0] } else { [190, 68, 61] };
        for (way, c) in colour(primaries, matrix) {
            assert!(near(c, to), "{primaries} {matrix} {way}: {c:?}");
        }
    }
    [file, webm].iter().for_each(|f| std::fs::remove_file(f).unwrap());
}

/// Pixels that aren't square: the picture has the shape that is meant, however the file says it, and
/// none of its colours is cut off or has a bar beside it.
#[test]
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
        let look = [Look { colours: &THREE, ..HD }; 4];
        // Said by the MP4 and by the pictures, and by the pictures alone.
        for says in [true, false] {
            exact_pictures(&file, w, h, Kind { shape: (shape, says), ..PLAIN }, &look);
            check(&format!("mp4 {says}"), &file, 0);
            let cut = file.with_extension("cut.mp4");
            vidtools::trim(&file, &cut, 0., 0.).unwrap();
            check(&format!("mp4 {says} trimmed"), &cut, 0);
            assert!(crate::marks::alike(crate::marks::of(&cut).shape.unwrap_or((1, 1)), shape), "other players need it");
            std::fs::remove_file(cut).unwrap();
        }
        // Only by the MKV, and by the pictures in it.
        let stored = as_mkv(&file, &[]);
        check("mkv", &stored, 0);
        std::fs::remove_file(stored).unwrap();
        exact_pictures(&file, w, h, PLAIN, &look);
        let said = as_mkv(&file, &[num(0x54B0, (w * shape.0).into()), num(0x54BA, (h * shape.1).into()), num(0x54B2, 3)].concat());
        check("mkv says it", &said, 0);
        let cut = file.with_extension("cut.mp4");
        vidtools::trim(&said, &cut, 0., 0.).unwrap();
        check("mkv trimmed", &cut, 0);
        [said, cut].iter().for_each(|f| std::fs::remove_file(f).unwrap());
        exact_pictures(&file, w, h, Kind { shape: (shape, true), ..PLAIN }, &look);
        mark(&file, 1);
        check("turned", &file, 1);
        for f in [convert::Format::H264, convert::Format::Vp9] {
            let to = made(&file, f, 0);
            check(&format!("{f:?}"), &to, 1);
            std::fs::remove_file(to).unwrap();
        }
    }
    std::fs::remove_file(file).unwrap();
}
