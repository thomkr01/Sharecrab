//! Test files that few programs make, and what reading and converting makes of them.

use crate::convert;
use crate::playback::tests::*;
use crate::rec_native::mf;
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
    packets: Vec<(i64, Vec<u8>)>,
}

/// The tracks of a file as they're stored there, each video track with `more` in its description of the picture.
fn stored(file: &Path, more: &[u8]) -> Vec<Track> {
    use symphonia::core::{formats::probe::Hint, io::MediaSourceStream};
    let source = MediaSourceStream::new(Box::new(std::fs::File::open(file).unwrap()), Default::default());
    let mut reader = symphonia::default::get_probe().probe(&Hint::new(), source, Default::default(), Default::default()).unwrap();
    let mut out = Vec::new();
    for t in reader.tracks() {
        let head = match t.codec_params.as_ref().unwrap() {
            CodecParameters::Video(v) => {
                let h264 = v.codec == CODEC_ID_H264;
                let first = v.extra_data.first().map(|e| e.data.to_vec()).filter(|_| h264);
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
        out.push((t.id, t.time_base.unwrap(), Track { head, packets: Vec::new() }));
    }
    while let Ok(Some(p)) = reader.next_packet() {
        let (_, clock, track) = out.iter_mut().find(|t| t.0 == p.track_id).unwrap();
        track.packets.push(((clock.calc_time_saturating(p.pts).as_secs_f64() * 1000.).round() as i64, p.data.to_vec()));
    }
    out.into_iter().map(|t| t.2).collect()
}

/// An MKV file of these tracks. (Every packet is marked as a key picture.)
fn mkv(file: &Path, tracks: &[Track]) {
    let mut all: Vec<(i64, usize, &[u8])> = tracks.iter().enumerate().flat_map(|(n, t)| t.packets.iter().map(move |p| (p.0, n, &p.1[..]))).collect();
    all.sort_by_key(|p| p.0);
    let long = all.last().unwrap().0 as f64 + 33.;
    let head: Vec<u8> = tracks.iter().enumerate().flat_map(|(n, t)| el(0xAE, &[num(0xD7, n as u64 + 1), num(0x73C5, n as u64 + 1), num(0x9C, 0), t.head.clone()].concat())).collect();
    let mut body = [el(0x1549_A966, &[num(0x2A_D7B1, 1_000_000), real(0x4489, long), el(0x4D80, b"test"), el(0x5741, b"test")].concat()), el(0x1654_AE6B, &head)].concat();
    for part in all.chunk_by(|a, b| a.0 / 1000 == b.0 / 1000) {
        let start = part[0].0;
        let blocks: Vec<u8> = part.iter().flat_map(|(t, n, data)| el(0xA3, &[&[0x81 + *n as u8][..], &((t - start) as i16).to_be_bytes(), &[0x80], data].concat())).collect();
        body.extend(el(0x1F43_B675, &[num(0xE7, start as u64), blocks].concat()));
    }
    let first = [num(0x4286, 1), num(0x42F7, 1), num(0x42F2, 4), num(0x42F3, 8), el(0x4282, b"matroska"), num(0x4287, 4), num(0x4285, 2)].concat();
    std::fs::write(file, [el(0x1A45_DFA3, &first), el(0x1853_8067, &body)].concat()).unwrap();
}

fn made(file: &Path, format: convert::Format, width: u32) -> PathBuf {
    let to = file.with_extension(format!("made.{}", format.ext()));
    let said = convert::convert(file, &to, &convert::Options { format, quality: 3, width, start: 0., end: 0., fps: 10., sound: true, ffmpeg: None });
    println!("{format:?}: {said:?}");
    to
}

const THREE: [[u8; 3]; 3] = [[200, 80, 60], [60, 160, 80], [50, 70, 190]];

/// When the sound of a file is loud, in seconds, by the place each piece is given.
fn loud(file: &Path) -> Vec<(f64, f64)> {
    let mut found: Vec<(f64, f64)> = Vec::new();
    let _s = mf::Session::start().unwrap();
    crate::soundtracks::every_sound(file, &Default::default(), |_| {}, |_, start, pcm| {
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
    let files = [convert::Format::H264, convert::Format::Vp9, convert::Format::Wmv].map(|f| made(&gap, f, 0));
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
