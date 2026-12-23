//! Copies videos into a new MP4 without encoding anything again, so nothing is lost.

use super::mf::Voice;
use super::reader::{key_place, stored, time_of, Kind};
use crate::audio::RATE;
use crate::mp4file::{aac_entry, upright, video_entry, Copied, Holds, Mp4, Piece, CLOCK};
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
/// the end). With `own`, all of it from its key picture at that time, with this 48 kHz stereo sound. How
/// long the new file is.
pub fn copy(from: &Path, to: &Path, start: i64, end: i64, own: Option<(i64, &[i16])>) -> Answer<i64> {
    let mut mp4 = crate::mp4read::open(from);
    let mkv = if mp4.is_none() { indexed(from)? } else { Vec::new() };
    let (mut file, tracks) = match &mut mp4 {
        Some((file, tracks)) => (Some(file), &*tracks),
        None => (None, &mkv),
    };
    let pictures = tracks.iter().find(|t| !t.sound && !t.samples.is_empty()).ok_or("no picture found in that file")?;
    let whole = start <= 0 && own.is_none();
    let first = match own {
        _ if whole => 0,
        Some((key, _)) => key_place(file.as_deref_mut(), pictures, key),
        None => key_place(file.as_deref_mut(), pictures, start),
    };
    // Everything starts with the first picture.
    let base = if whole { 0 } else { pictures.shown(&pictures.samples[first]) };
    let end = if end > start { end } else { i64::MAX };
    let mut parts = Vec::new();
    for t in tracks.iter().filter(|t| std::ptr::eq(*t, pictures) || t.sound) {
        // Sound begins a little earlier: a decoder needs that to be right from the first moment on.
        let from = if t.sound && !whole { t.samples.partition_point(|s| t.shown(s) <= base).saturating_sub(2) } else if t.sound { 0 } else { first };
        // Pictures shown before the first one are built on some that aren't there.
        let kept = |s: &Sample| t.decoded(s) <= end && (whole || t.sound || t.shown(s) >= base - 1000);
        let kept: VecDeque<_> = t.samples.iter().copied().enumerate().skip(from).filter(|s| kept(&s.1)).collect();
        if !kept.is_empty() {
            parts.push(Part::new(t, kept, base));
        }
    }
    let mut holds: Vec<Holds> = parts.iter().map(Part::holds).collect();
    let mut sound = own.filter(|o| !o.1.is_empty()).map(|o| (Voice::new(), o.1.chunks(9600), 0i64));
    holds.extend(sound.as_ref().map(|s| s.0.holds()));
    let voice = holds.len() - usize::from(sound.is_some());
    let e = |e: std::io::Error| e.to_string();
    let mut out = Mp4::new(File::create(to).map_err(|e| format!("Couldn't create the file: {e}"))?, holds).map_err(e)?;
    for (i, p) in parts.iter().enumerate() {
        out.begins(i, p.begins as u64, p.waits);
    }
    let mut put = |out: &mut Mp4<File>, track: usize, time: i64, data: &[u8], piece: Piece| -> Answer<()> {
        // Its own sound goes along with it, a little ahead.
        if let Some((encoder, rest, at)) = &mut sound {
            while *at <= time {
                let Some(samples) = rest.next() else { break };
                encoder.put(samples)?;
                encoder.give(voice, out)?;
                *at += samples.len() as i64 / 2 * 10_000_000 / i64::from(RATE);
            }
        }
        out.take(track, data, piece).map_err(e)
    };
    if let Some(file) = file {
        while let Some((i, _)) = parts.iter().enumerate().filter_map(|(i, p)| Some((i, p.due()?))).min_by_key(|p| p.1) {
            let time = parts[i].due().unwrap_or(0) - base;
            let Some((_, sample, piece)) = parts[i].next() else { break };
            // (A file that breaks off ends there.)
            let Some(data) = stored(file, &sample) else { break };
            put(&mut out, i, time, &data, piece)?;
        }
    } else {
        let mut reader = playback::reader(from)?;
        let mut count = vec![0; parts.len()];
        while let Ok(Some(p)) = reader.next_packet() {
            let Some(i) = parts.iter().position(|part| part.from.id == p.track_id) else { continue };
            count[i] += 1;
            if parts[i].kept.front().is_some_and(|k| k.0 + 1 == count[i]) {
                let time = parts[i].due().unwrap_or(0) - base;
                let Some((.., piece)) = parts[i].next() else { continue };
                put(&mut out, i, time, &p.data, piece)?;
            }
        }
    }
    if let Some((encoder, rest, _)) = &mut sound {
        rest.try_for_each(|samples| encoder.put(samples))?;
        encoder.end(voice, &mut out)?;
    }
    let length = out.length();
    let (_, short) = out.finish().map_err(|e| format!("Couldn't finish the file: {e}"))?;
    short.map_or(Ok(()), |e| Err(format!("Couldn't finish the file: {e}")))?;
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
        let mut track = Track { id: t.id, sound: false, clock: CLOCK, entries: Vec::new(), samples: Vec::new(), begins: 0, waits: 0, seen: upright((0, 0)) };
        if let Some(v) = says.video().filter(|_| kinds.iter().all(|k| k.0.is_none())) {
            let size = (v.width.unwrap_or(0), v.height.unwrap_or(0));
            let config = v.extra_data.first().filter(|_| v.codec == CODEC_ID_H264).ok_or(NOT_SO)?;
            track.entries.push(video_entry(b"avc1", &crate::mp4file::sized(b"avcC", &[&config.data]), size, crate::marks::of(path).matrix));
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
    while let Ok(Some(p)) = reader.next_packet() {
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
