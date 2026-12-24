//! Windows' reader of video files, with the decoder here for the H.264 that Windows doesn't decode right.

use crate::marks::{h264_says, starts_inside, units};
use crate::playback::Timed;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use windows::core::{Result, HSTRING};
use windows::Win32::Media::MediaFoundation::*;

pub struct Reader {
    reader: IMFSourceReader,
    path: PathBuf,
    own: Option<Own>,
    /// Something was read from it.
    begun: bool,
    attrs: IMFAttributes,
    given: Vec<Given>,
    /// How many readers took over, see `goes_on`.
    more: u32,
    /// The parts of an MP4 in parts, once they were looked for.
    parts: std::cell::OnceCell<Option<crate::mp4meta::Parts>>,
}

/// How far a stream was read.
struct Given {
    stream: u32,
    time: i64,
    /// The last picture was the first of another size.
    resized: bool,
    /// What was said with samples that were left out.
    flags: u32,
}

#[cfg(test)]
thread_local! {
    /// How many times a change of the size ends the video, as Windows does now and then.
    pub static ENDS_EARLY: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

const RESIZED: u32 = MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32;
const ENDED: u32 = MF_SOURCE_READERF_ENDOFSTREAM.0 as u32;

/// The stream that is decoded here.
struct Own {
    stream: u32,
    head: Vec<u8>,
    pictures: Timed,
    size: (u32, u32),
    ready: VecDeque<(i64, u32, IMFSample)>,
}

impl std::ops::Deref for Reader {
    type Target = IMFSourceReader;

    fn deref(&self) -> &IMFSourceReader {
        &self.reader
    }
}

/// The bytes of a sample.
unsafe fn bytes(sample: &IMFSample) -> Result<Vec<u8>> {
    let buffer = sample.ConvertToContiguousBuffer()?;
    let (mut data, mut len) = (std::ptr::null_mut(), 0);
    buffer.Lock(&mut data, None, Some(&mut len))?;
    let data = std::slice::from_raw_parts(data, len as usize).to_vec();
    buffer.Unlock()?;
    Ok(data)
}

/// Goes to the key picture at or before `time`. In an MP4 in `parts` Windows says so as well where a stream has
/// nothing, between two parts or after its last one, but then it reads nothing of any. So it's sent to where
/// all have something, without the sound that has ended. (Sound that is only left out for the jump can miss
/// some of what comes.) Gives the time it asked Windows for.
pub unsafe fn go(reader: &IMFSourceReader, path: &Path, parts: Option<&crate::mp4meta::Parts>, time: i64) -> Result<i64> {
    let to = |time| reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &crate::rec_native::mf::position(time)).map(|_| time);
    let Some(parts) = parts else { return to(time) };
    let sounds = crate::soundtracks::in_file_order(reader, path, MFMediaType_Audio);
    let heard: Vec<bool> = sounds.iter().map(|i| reader.GetStreamSelection(*i).is_ok_and(|s| s.as_bool())).collect();
    let time = parts.filled(time, &heard);
    let without: Vec<u32> = sounds.into_iter().zip(heard).zip(parts.ended(time)).filter(|((_, heard), ended)| *heard && *ended).map(|s| s.0.0).collect();
    without.iter().try_for_each(|i| reader.SetStreamSelection(*i, false))?;
    let went = to(time);
    without.iter().try_for_each(|i| reader.SetStreamSelection(*i, true))?;
    went
}

/// The start of an H.264 file, which says how its pictures are stored.
pub unsafe fn h264_head(stored: &IMFMediaType) -> Option<Vec<u8>> {
    let mut head = vec![0; stored.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ok()? as usize];
    stored.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut head, None).ok()?;
    Some(head)
}

impl Own {
    fn new(stream: u32, head: Vec<u8>) -> std::result::Result<Own, String> {
        let says = h264_says(&head).ok_or("Missing AVC configuration")?;
        let mut pictures = Timed::new(&says);
        pictures.head(units(&head).filter(|u| !u.is_empty()))?;
        Ok(Own { stream, head, pictures, size: (says.width as u32, says.height as u32), ready: VecDeque::new() })
    }

    /// The pictures that are ready, as Windows' decoder gives them (NV12).
    unsafe fn give(&mut self, made: Vec<(f64, rusty_h264_decoder::YuvFrame)>, long: i64) -> Result<()> {
        for (time, f) in made {
            let mut px = f.y.clone();
            px.extend(f.u.iter().zip(&f.v).flat_map(|(u, v)| [*u, *v]));
            let buffer = MFCreateMemoryBuffer(px.len() as u32)?;
            let mut to = std::ptr::null_mut();
            buffer.Lock(&mut to, None, None)?;
            std::ptr::copy_nonoverlapping(px.as_ptr(), to, px.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(px.len() as u32)?;
            let (sample, time) = (MFCreateSample()?, (time * 1e7).round() as i64);
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(long)?;
            let size = (f.width as u32, f.height as u32);
            let flags = if size == self.size { 0 } else { MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 };
            self.size = size;
            self.ready.push_back((time, flags, sample));
            self.pictures.recycle(f);
        }
        Ok(())
    }
}

impl Reader {
    /// Opens the video at `path`.
    pub unsafe fn open(path: &Path, attrs: &IMFAttributes) -> Result<Reader> {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), attrs)?;
        Ok(Reader { reader, path: path.into(), own: None, begun: false, attrs: attrs.clone(), given: Vec::new(), more: 0, parts: Default::default() })
    }

    /// Without the graphics card, Windows' decoder leaves columns on the right and rows at the bottom
    /// empty when as many on the left or at the top aren't shown. Such a stream is decoded here from now
    /// on, and this gives the size of its pictures.
    pub unsafe fn decodes_here(&mut self, stream: u32) -> Result<Option<(u32, u32)>> {
        let stored = self.reader.GetNativeMediaType(stream, 0)?;
        if ![MFVideoFormat_H264, MFVideoFormat_H264_ES].contains(&stored.GetGUID(&MF_MT_SUBTYPE)?) {
            return Ok(None);
        }
        let Some(head) = h264_head(&stored).filter(|head| starts_inside(head)) else { return Ok(None) };
        // (What can't be decoded here is left to Windows.)
        if self.starts(stream, &head)? {
            self.reader.SetCurrentMediaType(stream, None, &stored)?;
            self.own = Own::new(stream, head).ok();
        }
        Ok(self.size_here())
    }

    /// Whether the first picture can be decoded here.
    unsafe fn starts(&self, stream: u32, head: &[u8]) -> Result<bool> {
        let Ok(mut own) = Own::new(stream, head.to_vec()) else { return Ok(false) };
        // (Windows can't go back to the beginning of an MKV without an index, so another one reads it.)
        let reader = self.another(stream)?;
        loop {
            let (mut flags, mut sample) = (0, None);
            reader.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            let data = sample.as_ref().map(|s| bytes(s)).transpose()?.unwrap_or_default();
            let over = flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0;
            let made = if over { own.pictures.end() } else { own.pictures.take(units(&data).filter(|u| !u.is_empty()), 0.) };
            match made {
                Ok(made) if made.is_empty() && !over => {}
                made => return Ok(made.is_ok_and(|m| !m.is_empty())),
            }
        }
    }

    /// Another reader of the same file, for `stream` as it's stored.
    unsafe fn another(&self, stream: u32) -> Result<IMFSourceReader> {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(self.path.as_os_str()), None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(stream, true)?;
        Ok(reader)
    }

    unsafe fn go(&self, reader: &IMFSourceReader, time: i64) -> Result<i64> {
        go(reader, &self.path, self.parts.get_or_init(|| crate::mp4meta::parts(&self.path)).as_ref(), time)
    }

    /// The stored picture a jump to `time` leads to, with its time. (Another reader looks: one that was
    /// read from doesn't always jump right, see `Stills`.)
    pub unsafe fn lands(&self, stream: u32, time: i64) -> Result<(i64, Option<IMFSample>)> {
        let reader = self.another(stream)?;
        self.go(&reader, time)?;
        let (mut flags, mut at, mut sample) = (0, 0, None);
        reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample))?;
        Ok((at, sample))
    }

    /// No more of `stream` is read.
    pub unsafe fn leave(&mut self, stream: u32) {
        let _ = self.reader.SetStreamSelection(stream, false);
        self.own.take_if(|o| o.stream == stream);
    }

    /// The size of the pictures that are decoded here. (Reading says when it changes.)
    pub fn size_here(&self) -> Option<(u32, u32)> {
        self.own.as_ref().map(|o| o.size)
    }

    /// To the key picture at or before `time`. (Windows can't go anywhere in an MKV without an index, such
    /// as a recording from a browser or one that was cut off. A new reader then stays at the beginning, so
    /// what's before `time` is read, too.) Gives the time it asked Windows for.
    pub unsafe fn jump(&mut self, time: i64) -> Result<i64> {
        let mut from = time;
        self.given.clear();
        self.more = 0;
        if let Some(own) = &self.own {
            // Windows goes to any key picture, but decoding begins only at one that nothing after it looks
            // back over. So it's looked for further back, at last from the beginning.
            let mut back = 20_000_000;
            while from > 0 {
                let Ok((_, sample)) = self.lands(own.stream, from) else { break };
                let data = sample.as_ref().map(|s| bytes(s)).transpose()?.unwrap_or_default();
                if units(&data).any(|u| u.first().is_some_and(|b| b & 0x1F == 5)) {
                    break;
                }
                from = (from - back).max(0);
                back *= 4;
            }
        }
        if let Err(why) = self.go(&self.reader, from) {
            return if !self.begun && crate::rec_native::mf::cannot_jump(&self.reader, time) { Ok(0) } else { Err(why) };
        }
        let Some(old) = self.own.take() else { return Ok(from) };
        let size = old.size;
        let own = Own::new(old.stream, old.head).map_err(|why| windows::core::Error::new(MF_E_INVALID_STREAM_DATA, why))?;
        // (The size that was last read, so that another one is said.)
        self.own = Some(Own { size, ..own });
        Ok(from)
    }

    /// Whether `stream` has pictures after `time`. On the graphics card, Windows now and then says that a
    /// VP9 video is over right after the first picture of another size.
    unsafe fn goes_on(&self, stream: u32, time: i64) -> Result<bool> {
        let reader = self.another(stream)?;
        // (Without an index it's read from its beginning.)
        let _ = self.go(&reader, time);
        loop {
            let (mut flags, mut at, mut sample) = (0, 0, None);
            reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut at), Some(&mut sample))?;
            if sample.is_none() && flags & (ENDED | MF_SOURCE_READERF_ERROR.0 as u32) != 0 {
                return Ok(false);
            }
            if sample.is_some() && at > time + 20_000 {
                return Ok(true);
            }
        }
    }

    /// Another reader takes over where this one is. What was given already is left out.
    unsafe fn take_over(&mut self) -> Result<()> {
        let new = MFCreateSourceReaderFromURL(&HSTRING::from(self.path.as_os_str()), &self.attrs)?;
        for i in 0.. {
            let Ok(chosen) = self.reader.GetStreamSelection(i) else { break };
            new.SetStreamSelection(i, chosen.as_bool())?;
            if !chosen.as_bool() {
                continue;
            }
            let now = self.reader.GetCurrentMediaType(i)?;
            // (The size of decoded pictures is that of the last ones. Only a converter is asked for one.)
            if now.GetGUID(&MF_MT_MAJOR_TYPE)? == MFMediaType_Video && now.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_RGB32 {
                let kind = MFCreateMediaType()?;
                kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                kind.SetGUID(&MF_MT_SUBTYPE, &now.GetGUID(&MF_MT_SUBTYPE)?)?;
                new.SetCurrentMediaType(i, None, &kind)?;
            } else {
                new.SetCurrentMediaType(i, None, &now)?;
            }
            crate::rec_native::mf::every_picture(&new, i);
        }
        let from = self.given.iter().filter(|g| new.GetStreamSelection(g.stream).is_ok_and(|s| s.as_bool())).map(|g| g.time).min().unwrap_or(0);
        let _ = self.go(&new, from);
        self.reader = new;
        self.more += 1;
        Ok(())
    }

    /// The next sample of `stream` (it can be any): its stream, flags and time.
    pub unsafe fn read(&mut self, stream: u32) -> Result<(u32, u32, i64, Option<IMFSample>)> {
        self.begun = true;
        loop {
            if let Some((time, flags, sample)) = self.own.as_mut().and_then(|o| o.ready.pop_front()) {
                return Ok((self.own.as_ref().map_or(0, |o| o.stream), flags, time, Some(sample)));
            }
            let (mut idx, mut flags, mut time, mut sample) = (0, 0, 0, None);
            self.reader.ReadSample(stream, 0, Some(&mut idx), Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            let Some(own) = self.own.as_mut().filter(|o| o.stream == idx) else {
                let n = self.given.iter().position(|g| g.stream == idx).unwrap_or_else(|| {
                    self.given.push(Given { stream: idx, time: i64::MIN, resized: false, flags: 0 });
                    self.given.len() - 1
                });
                let last = &mut self.given[n];
                #[cfg(test)]
                if last.resized && ENDS_EARLY.get() > 0 {
                    ENDS_EARLY.set(ENDS_EARLY.get() - 1);
                    (flags, sample) = (ENDED, None);
                }
                if flags & ENDED != 0 && std::mem::take(&mut last.resized) {
                    let at = last.time;
                    if self.more < 5 && self.goes_on(idx, at).unwrap_or(false) {
                        self.take_over()?;
                        continue;
                    }
                }
                let last = &mut self.given[n];
                if sample.is_some() {
                    last.flags |= flags & RESIZED;
                    last.resized = last.flags != 0;
                    // (Times are rounded.)
                    if self.more > 0 && time < last.time.saturating_add(20_000) {
                        continue;
                    }
                    flags |= std::mem::take(&mut last.flags);
                    last.time = time;
                }
                return Ok((idx, flags, time, sample));
            };
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                let made = own.pictures.end().unwrap_or_default();
                own.give(made, 0)?;
                if own.ready.is_empty() {
                    return Ok((idx, flags, time, None));
                }
                // (The reader says again that it's at the end.)
                continue;
            }
            let Some(sample) = sample else { return Ok((idx, flags, time, None)) };
            let data = bytes(&sample)?;
            // (Damaged pictures are left out.)
            let made = own.pictures.take(units(&data).filter(|u| !u.is_empty()), time as f64 / 1e7).unwrap_or_default();
            own.give(made, sample.GetSampleDuration().unwrap_or(0))?;
        }
    }
}
