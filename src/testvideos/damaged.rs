//! What reads video files here is given small ones that are cut off or changed at every place. It may find
//! nothing in them, but it has to come to an end, without an error of the program.

use super::{boxed, el, exact_pictures, in_parts, mkv_with, num, stored, temp, Kind, Look, HD, PLAIN};
use std::path::Path;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

/// Longer than one of these small files takes on any computer.
const HANGS: Duration = Duration::from_secs(20);

/// Gives `read` the file `whole`, then what is left of it when it was cut off or changed, at every so many bytes.
/// (These are many thousands, so on several cores.)
fn damaged(whole: &[u8], ending: &str, every: usize, read: fn(&Path)) {
    let of = crate::cores::usable(crate::cores::MOST);
    crate::cores::jobs(of, of, || (), |_, n| damaged_part(whole, ending, every, read, (n, of)));
}

/// The `n`-th of so many parts of that.
fn damaged_part(whole: &[u8], ending: &str, every: usize, read: fn(&Path), (n, of): (usize, usize)) {
    let (tell, told) = channel();
    let (file, whole) = (temp("damaged").with_extension(ending), whole.to_vec());
    let work = std::thread::spawn({
        let file = file.clone();
        move || {
            let mut count = 0;
            let mut give = |what: String, data: &[u8]| {
                count += 1;
                if count % of != n {
                    return;
                }
                std::fs::write(&file, data).unwrap();
                tell.send(what).unwrap();
                read(&file);
            };
            give("as it is".into(), &whole);
            (0..whole.len()).step_by(every).for_each(|end| give(format!("cut off at {end}"), &whole[..end]));
            for at in (0..whole.len()).step_by(every) {
                // (The last three: the largest number of 4 bytes, of 8, and of 8 with a sign.)
                for new in [vec![0], vec![0xFF], vec![whole[at] ^ 1], vec![whole[at] ^ 0x80], vec![0xFF; 4], vec![0xFF; 8], (i64::MAX).to_be_bytes().to_vec()] {
                    let mut bad = whole.clone();
                    let end = whole.len().min(at + new.len());
                    bad[at..end].copy_from_slice(&new[..end - at]);
                    give(format!("{new:x?} at {at}"), &bad);
                }
            }
        }
    });
    let mut last = String::new();
    loop {
        match told.recv_timeout(HANGS) {
            Ok(what) => last = what,
            Err(RecvTimeoutError::Timeout) => panic!("{ending}, {last}: it doesn't come to an end"),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let done = work.join();
    std::fs::remove_file(file).unwrap();
    assert!(done.is_ok(), "{ending}, {last}: see the error above");
}

fn read_mp4(file: &Path) {
    use crate::mp4meta::*;
    let (pictures, sound) = starts_at(file);
    assert!([pictures, sound].iter().all(|at| *at <= i64::MAX / 4));
    let _ = (marks(file), sizes(file), holds_back(file), picture_times(file), waits(file), is_mp4(file), length(file));
    if let Some(parts) = parts(file) {
        parts.filled(5_000_000, &[true, true]);
        parts.ended(5_000_000).for_each(drop);
    }
    #[cfg(target_os = "linux")]
    for t in crate::mp4read::open(file).map(|f| f.1).unwrap_or_default() {
        assert!((0..=i64::MAX / 4).contains(&t.waits));
        t.samples.iter().for_each(|s| assert!(t.shown(s) != i64::MAX && t.decoded(s) != i64::MAX));
        let _ = (t.matrix(), t.plain(), t.key_before(5_000_000), t.length());
    }
    // (The last, as they write into it.)
    let _ = (set_marks(file, 1, (4, 3)), clean_file(file));
    // (As a recording that broke off is finished.)
    let _ = crate::mp4file::mend(&mut std::fs::File::options().read(true).write(true).open(file).unwrap());
}

fn read_mkv(file: &Path) {
    use crate::matroska::*;
    let _ = (length(file), begins(file), picture_times(file, 1.), crate::mkvcues::was_cut(file));
    #[cfg(target_os = "linux")]
    crate::mkvcues::lacks_index(file);
    let part = file.with_extension("part");
    let _ = copy(file, &part, 0.03, 0.);
    let _ = std::fs::remove_file(part);
    // (All of it through `mkvcues::Source`.)
    if let Ok(mut source) = crate::mkvcues::Source::open(file) {
        std::io::copy(&mut source, &mut std::io::sink()).unwrap();
    }
}

/// An MP4 with every list and number that is read, which few files have all of.
fn full(in_parts: bool) -> Vec<u8> {
    let be = |n: &[u32]| n.iter().flat_map(|n| n.to_be_bytes()).collect::<Vec<u8>>();
    let wide = |n: &[u64]| n.iter().flat_map(|n| n.to_be_bytes()).collect::<Vec<u8>>();
    let upright = be(&[1 << 16, 0, 0, 0, 1 << 16, 0, 0, 0, 1 << 30, 64 << 16, 64 << 16]);
    let vp9 = [vec![0; 24], be(&[64 << 16 | 64]), vec![0; 50], boxed(b"vpcC", &[1, 0, 0, 0, 0, 10, 0x80, 2, 2, 2, 0, 0]), boxed(b"pasp", &be(&[4, 3])), boxed(b"colr", b"nclx\0\x01\0\x01\0\x01\0")].concat();
    let plain = [&[0; 16][..], &[0, 2, 0, 16], &[0; 8]].concat();
    let track = |id: u32, kind: &[u8; 4], name: Vec<u8>, places: Vec<u8>| {
        let table = boxed(b"stbl", &[
            boxed(b"stsd", &[be(&[0, 1]), name].concat()),
            boxed(b"stts", &be(&[0, 2, 2, 1000, 1, 1000])),
            boxed(b"ctts", &be(&[0, 2, 1, 2000, 2, (-500i32).cast_unsigned()])),
            boxed(b"stss", &be(&[0, 2, 1, 3])),
            boxed(b"stsc", &be(&[0, 2, 1, 2, 1, 2, 1, 1])),
            boxed(b"stsz", &be(&[0, 0, 3, 4, 5, 6])),
            places,
        ].concat());
        let times = [be(&[1 << 24]), wide(&[0, 0]), be(&[30_000]), wide(&[3000]), be(&[0])].concat();
        let media = [boxed(b"mdhd", &times), boxed(b"hdlr", &[&[0; 8], &kind[..], &[0; 13]].concat()), boxed(b"minf", &table)].concat();
        let edits = [be(&[1 << 24, 2]), wide(&[100, u64::MAX]), be(&[1 << 16]), wide(&[1000, 500]), be(&[1 << 16])].concat();
        let head = [be(&[1 << 24]), wide(&[0, 0]), be(&[id, 0]), wide(&[1000]), be(&[0, 0, 0, 0]), upright.clone()].concat();
        boxed(b"trak", &[boxed(b"tkhd", &head), boxed(b"edts", &boxed(b"elst", &edits)), boxed(b"mdia", &media)].concat())
    };
    let tracks = [
        track(1, b"vide", boxed(b"vp09", &vp9), boxed(b"stco", &be(&[0, 2, 40, 49]))),
        track(2, b"soun", boxed(b"sowt", &plain), boxed(b"co64", &[be(&[0, 2]), wide(&[40, 49])].concat())),
    ].concat();
    let usual = boxed(b"mvex", &[boxed(b"trex", &be(&[0, 1, 1, 1000, 4, 0])), boxed(b"trex", &be(&[0, 2, 1, 1, 4, 0]))].concat());
    let moov = boxed(b"moov", &[boxed(b"mvhd", &be(&[0, 0, 0, 1000, 1000])), tracks, if in_parts { usual } else { Vec::new() }].concat());
    // (A size of 8 bytes, as very long files have.)
    let data = [&be(&[1])[..], b"mdat", &wide(&[36]), &[7; 20]].concat();
    let part = |id: u32, run: Vec<u8>| {
        let head = [be(&[0x3B, id]), wide(&[40]), be(&[1, 1000, 4, 0])].concat();
        boxed(b"traf", &[boxed(b"tfhd", &head), boxed(b"tfdt", &[be(&[1 << 24]), wide(&[3000])].concat()), boxed(b"trun", &run)].concat())
    };
    let parts = boxed(b"moof", &[part(1, be(&[0xF05, 2, 0, 0, 1000, 4, 0, 500, 1000, 4, 0x1_0000, (-500i32).cast_unsigned()])), part(2, be(&[1, 2, 0]))].concat());
    // (With a size that one change makes shorter than its own head.)
    let own = [&be(&[1])[..], b"uuid", &wide(&[0x88]), &[1; 120]].concat();
    [data, boxed(b"ftyp", b"isom"), own, boxed(b"uuid", &[1; 20]), moov, if in_parts { parts } else { Vec::new() }].concat()
}

#[test]
fn damaged_mp4_files_only_give_nothing() {
    for in_parts in [false, true] {
        damaged(&full(in_parts), "mp4", 1, read_mp4);
    }
}

/// Such as Sharecrab itself and browsers write. (Not at every byte: most of them are pictures.)
#[test]
fn damaged_real_mp4_files_only_give_nothing() {
    let file = temp("small");
    let looks = [Look { ..HD }; 2];
    exact_pictures(&file, 16, 16, Kind { sound: true, ..PLAIN }, &looks);
    let whole = std::fs::read(&file).unwrap();
    in_parts(&file, &[(1, 0., true), (1, 0.03, false)]);
    let parts = std::fs::read(&file).unwrap();
    std::fs::remove_file(file).unwrap();
    std::thread::scope(|s| [whole, parts].map(|data| s.spawn(move || damaged(&data, "mp4", 7, read_mp4))).map(|t| t.join().unwrap()));
}

#[test]
fn damaged_mkv_files_only_give_nothing() {
    let file = temp("small");
    exact_pictures(&file, 16, 16, Kind { sound: true, ..PLAIN }, &[Look { ..HD }; 3]);
    let mut tracks = stored(&file, &[]);
    // (The readers don't look into the pictures.)
    tracks.iter_mut().flat_map(|t| &mut t.packets).for_each(|p| p.1.truncate(6));
    for (long, index) in [(100., true), (0., false)] {
        mkv_with(&file, &tracks, long, index);
        let mut whole = std::fs::read(&file).unwrap();
        // The list of its parts, which names the index, and a group.
        if !index {
            whole.extend(el(0xA0, &[el(0xA1, &[0x81, 0, 99, 0, 7]), num(0xFB, 1)].concat()));
        }
        damaged(&whole, "mkv", 1, read_mkv);
    }
    std::fs::remove_file(file).unwrap();
}
