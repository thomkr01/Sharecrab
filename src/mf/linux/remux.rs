//! Copies videos into a new MP4 without encoding anything again, so nothing is lost.

use super::reader::{key_place, next_packet, stored, time_of, Kind};
use crate::mp4file::{aac_entry, upright, video_entry, Copied, Holds, Mp4, Piece, CLOCK};
use crate::mixfirst::Layout;
use crate::mp4meta::Heard;
use crate::mp4read::{Sample, Track};
use crate::playback;
use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;
use symphonia::core::codecs::{audio::well_known::CODEC_ID_AAC, video::well_known::CODEC_ID_H264};
use symphonia::core::units::{TimeBase, Timestamp};

type Answer<T> = Result<T, String>;

const NOT_SO: &str = "this video can't be copied as it is";

/// A track of the new file, from the source's track `from`.
struct Part<'a> {
    from: &'a Track,
    /// The samples that are kept, and which each is in the source.
    kept: VecDeque<(usize, Sample)>,
    begins: i64,
    waits: i64,
}

impl Part<'_> {
    /// `base` is what's 0 in the new file (100 ns).
    fn new(from: &Track, kept: VecDeque<(usize, Sample)>, base: i64) -> Part<'_> {
        let zero = kept.front().map_or(0, |s| s.1.decoded);
        let (begins, waits) = if base < from.waits {
            (from.begins - zero, from.waits - base)
        } else {
            let begins = from.begins + from.to_clock(base - from.waits) - zero;
            (begins.max(0), from.from_clock((-begins).max(0)))
        };
        Part { from, kept, begins: begins.max(0), waits }
    }

    fn due(&self) -> Option<i64> {
        self.kept.front().map(|s| self.from.decoded(&s.1))
    }

    fn holds(&self) -> Holds {
        let t = self.from;
        Holds::Copied(Copied { sound: t.sound, clock: t.clock, entries: t.entries.clone(), seen: t.seen.clone(), plain: t.plain() })
    }

    /// The next sample, and how it's written.
    fn next(&mut self) -> Option<(usize, Sample, Piece)> {
        let (n, s) = self.kept.pop_front()?;
        // (Until the next one: some between them may have been left out.)
        let stays = self.kept.front().map_or(s.stays, |next| (next.1.decoded - s.decoded).clamp(0, u32::MAX.into()) as u32);
        Some((n, s, Piece { stays, key: s.key, moved: (s.shown - s.decoded) as i32, kind: s.kind.into() }))
    }
}

/// Copies a video from the key picture at or before `start` to `end` (100 ns; no later than `start`: to
/// the end). How long the new file is.
pub fn copy(from: &Path, to: &Path, start: i64, end: i64) -> Answer<i64> {
    let mut mp4 = crate::mp4read::open(from);
    let mkv = if mp4.is_none() { indexed(from)? } else { Vec::new() };
    let (mut file, tracks) = match &mut mp4 {
        Some((file, tracks)) => (Some(file), &*tracks),
        None => (None, &mkv),
    };
    let pictures = tracks.iter().find(|t| !t.sound && !t.samples.is_empty()).ok_or("no picture found in that file")?;
    let whole = start <= 0;
    if !whole && tracks.iter().all(|t| t.length() <= start) {
        return Err(crate::movie::ENDS_BEFORE.into());
    }
    let first = if whole { 0 } else { key_place(file.as_deref_mut(), pictures, start) };
    // Everything starts with the first picture. (Where that one comes later than the start, the sound before it isn't lost.)
    let heard = tracks.iter().filter(|t| t.sound).filter_map(|t| t.samples.iter().map(|s| t.shown(s)).find(|at| *at >= start)).min();
    let base = if whole { 0 } else { pictures.shown(&pictures.samples[first]).min(heard.unwrap_or(i64::MAX)) };
    let end = if end > start { end } else { i64::MAX };
    let mut parts = Vec::new();
    for t in tracks.iter().filter(|t| std::ptr::eq(*t, pictures) || t.sound) {
        // Sound begins a little earlier: a decoder needs that to be right from the first moment on.
        let from = if t.sound && !whole { t.samples.partition_point(|s| t.shown(s) <= base).saturating_sub(2) } else if t.sound { 0 } else { first };
        // Pictures shown before the first one are built on some that aren't there.
        let kept = |s: &Sample| t.decoded(s) <= end && (whole || t.sound || t.shown(s) >= base - 1000);
        let mut kept: VecDeque<_> = t.samples.iter().copied().enumerate().skip(from).filter(|s| kept(&s.1)).collect();
        // None is built on the last ones that are shown after the end. A picture that stands longer stays only until then.
        while !t.sound && kept.len() > 1 && kept.back().is_some_and(|s| t.shown(&s.1) >= end) {
            kept.pop_back();
        }
        if let Some((_, last)) = kept.back_mut().filter(|s| !t.sound && t.shown(&s.1) < end && end < i64::MAX) {
            last.stays = i64::from(last.stays).min(t.to_clock(end - t.shown(last)).max(1)) as u32;
        }
        if !kept.is_empty() {
            parts.push(Part::new(t, kept, base));
        }
    }
    if parts.iter().all(|p| p.from.sound) {
        return Err("There is no picture in that part.".into());
    }
    let first_sound = tracks.iter().find(|t| t.sound).is_some_and(|first| parts.iter().any(|p| std::ptr::eq(p.from, first)));
    let holds = parts.iter().map(Part::holds).collect();
    let e = |e: std::io::Error| e.to_string();
    let mut out = Mp4::new(File::create(to).map_err(|e| format!("Couldn't create the file: {e}"))?, holds).map_err(e)?;
    for (i, p) in parts.iter().enumerate() {
        out.begins(i, p.begins as u64, p.waits);
    }
    if let Some(file) = file {
        while let Some((i, _)) = parts.iter().enumerate().filter_map(|(i, p)| Some((i, p.due()?))).min_by_key(|p| p.1) {
            let Some((_, sample, piece)) = parts[i].next() else { break };
            // (A file that breaks off ends there.)
            let Some(data) = stored(file, &sample)? else { break };
            out.take(i, &data, piece).map_err(e)?;
        }
    } else {
        let mut reader = playback::reader(from)?;
        let mut count = vec![0; parts.len()];
        // (Nothing after the last one that is kept is read.)
        while parts.iter().any(|p| !p.kept.is_empty()) {
            let Some(p) = next_packet(reader.as_mut())? else { break };
            let Some(i) = parts.iter().position(|part| part.from.id == p.track_id) else { continue };
            count[i] += 1;
            if parts[i].kept.front().is_some_and(|k| k.0 + 1 == count[i]) {
                let Some((.., piece)) = parts[i].next() else { continue };
                out.take(i, &p.data, piece).map_err(e)?;
            }
        }
    }
    let length = out.length();
    let (_, short) = out.finish().map_err(|e| format!("Couldn't finish the file: {e}"))?;
    short.map_or(Ok(()), |e| Err(format!("Couldn't finish the file: {e}")))?;
    // (A sound that has nothing in this part isn't in it. Without the first, the others are for themselves.)
    if first_sound {
        Layout::of(from).mark(to)?;
    }
    // (Other players don't look for the shape of pixels in the pictures themselves.)
    let (marks, kept) = (crate::marks::of(from), crate::marks::of(to));
    let shape = marks.shape.or_else(|| said_shape(pictures.entries.first()?)).unwrap_or((1, 1));
    if kept.turn != marks.turn || !crate::marks::alike(kept.shape.unwrap_or((1, 1)), shape) {
        crate::mp4meta::set_marks(to, marks.turn, shape)?;
    }
    Ok(length)
}

/// The shape of pixels that H.264's own description says, in a video track's entry.
fn said_shape(entry: &[u8]) -> Option<(u32, u32)> {
    let config = crate::mp4meta::inside(entry.get(86..)?, b"avcC")?;
    let long = usize::from(u16::from_be_bytes(config.get(6..8)?.try_into().ok()?));
    crate::marks::h264_shape(config.get(8..8 + long)?)
}

/// The tracks of an MKV file as an MP4 has them. It has only the times pictures are shown at.
fn indexed(path: &Path) -> Answer<Vec<Track>> {
    let mut reader = playback::reader(path)?;
    let mut tracks = Vec::new();
    let mut kinds: Vec<(Option<Kind>, TimeBase)> = Vec::new();
    for t in reader.tracks() {
        let (Some(says), Some(base)) = (&t.codec_params, t.time_base) else { continue };
        let mut track = Track { id: t.id, sound: false, clock: CLOCK, entries: Vec::new(), samples: Vec::new(), begins: 0, waits: 0, heard: Heard::ALWAYS, seen: upright((0, 0)) };
        if let Some(v) = says.video().filter(|_| kinds.iter().all(|k| k.0.is_none())) {
            let size = (v.width.unwrap_or(0), v.height.unwrap_or(0));
            let marks = crate::marks::of(path);
            let config = v.extra_data.first().filter(|_| v.codec == CODEC_ID_H264).ok_or(NOT_SO)?;
            track.entries.push(video_entry(b"avc1", &crate::mp4file::sized(b"avcC", &[&config.data]), size, marks.matrix, marks.transfer));
            track.seen = upright(size);
            kinds.push((Some(Kind::of_other(v)?), base));
        } else if let Some(a) = says.audio() {
            let config = a.extra_data.as_deref().filter(|_| a.codec == CODEC_ID_AAC).ok_or(NOT_SO)?;
            let core = rusty_aac::parse_audio_specific_config(config).map_err(|_| NOT_SO)?;
            (track.sound, track.clock) = (true, core.sample_rate);
            track.entries.push(aac_entry(config, core.sample_rate, core.channels, 0));
            kinds.push((None, base));
        } else {
            continue;
        }
        tracks.push(track);
    }
    while let Some(p) = next_packet(reader.as_mut())? {
        let Some(i) = tracks.iter().position(|t| t.id == p.track_id) else { continue };
        let ((kind, base), t) = (&kinds[i], &mut tracks[i]);
        let time = |at| t.to_clock(time_of(*base, at));
        let (shown, stays) = (time(p.pts), time(Timestamp::new(p.dur.get() as i64)));
        let key = kind.as_ref().is_none_or(|k| k.is_key(&p.data));
        t.samples.push(Sample { at: 0, size: p.data.len() as u32, decoded: shown, shown, stays: stays.max(1) as u32, key, kind: 0 });
    }
    for t in &mut tracks {
        if t.sound {
            in_a_row(t);
        } else {
            in_decoding_order(t);
        }
    }
    Ok(tracks)
}

/// AAC packets have 1024 samples each, one after the other. (The file's times are whole milliseconds.)
fn in_a_row(t: &mut Track) {
    let mut next = t.samples.first().map_or(0, |s| s.shown);
    t.waits = t.from_clock(next.max(0));
    t.begins = next;
    for s in &mut t.samples {
        // (After a gap it goes on at its own time.)
        if s.shown > next + i64::from(t.clock) / 20 {
            next = s.shown;
        }
        (s.decoded, s.shown, s.stays) = (next, next, 1024);
        next += 1024;
    }
}

/// Each picture is decoded in time for the earliest one that is shown after it.
fn in_decoding_order(t: &mut Track) {
    let mut times: Vec<i64> = t.samples.iter().map(|s| s.shown).collect();
    times.sort_unstable();
    let ahead = times.iter().zip(&t.samples).map(|(time, s)| time - s.shown).max().unwrap_or(0);
    let last = times.windows(2).last().map_or(1, |w| w[1] - w[0]);
    for (i, s) in t.samples.iter_mut().enumerate() {
        s.decoded = times[i];
        s.shown += ahead;
        s.stays = times.get(i + 1).map_or(last, |n| n - times[i]).clamp(0, u32::MAX.into()) as u32;
    }
    t.begins = ahead;
}

#[cfg(test)]
mod tests {
    use crate::testvideos::*;
    use crate::vidtools;

    /// What isn't copied into an MP4 here stays in an MKV, with all its tracks.
    #[test]
    fn a_part_of_every_mkv_is_copied() {
        let file = temp("kinds");
        exact_pictures(&file, 64, 64, PLAIN, &[HD; 90]);
        let h265 = [num(0x83, 1), el(0x86, b"V_MPEGH/ISO/HEVC"), el(0xE0, &[num(0xB0, 64), num(0xBA, 64)].concat())].concat();
        // Silence: 128 kbps, 44.1 kHz.
        let mut silence = vec![0; 417];
        silence[..3].copy_from_slice(&[0xFF, 0xFB, 0x90]);
        let mp3 = || Track {
            head: [num(0x83, 2), el(0x86, b"A_MPEG/L3"), el(0xE1, &[real(0xB5, 44_100.), num(0x9F, 2)].concat())].concat(),
            first: Vec::new(),
            packets: (0..115).map(|n| (n * 1152 * 1000 / 44_100, silence.clone())).collect(),
            keys: 1,
        };
        for (other, sounds, ext) in [(None, 0, "mp4"), (None, 1, "mkv"), (Some(h265), 0, "mkv")] {
            let mut tracks = stored(&file, &[]);
            tracks[0].head = other.unwrap_or(std::mem::take(&mut tracks[0].head));
            tracks.extend((0..sounds).map(|_| mp3()));
            let from = file.with_extension("mkv");
            mkv(&from, &tracks);
            assert_eq!(vidtools::part_ext(&from), ext, "{sounds}");
            let to = file.with_extension(format!("part.{ext}"));
            vidtools::trim(&from, &to, 1., 2.).unwrap();
            let (long, heard, _) = super::super::facts(&to).unwrap();
            assert!((long - 1.).abs() < 0.05 && heard == sounds, "{ext}: {long} {heard}");
            [from, to].iter().for_each(|f| std::fs::remove_file(f).unwrap());
        }
        std::fs::remove_file(file).unwrap();
    }
}
