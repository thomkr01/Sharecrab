//! Windows' reader of video files, with the decoder here for the H.264 that Windows doesn't decode right.

use crate::playback::Timed;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use windows::core::{Result, HSTRING};
use windows::Win32::Media::MediaFoundation::*;

pub struct Reader {
    reader: IMFSourceReader,
    path: PathBuf,
    own: Option<Own>,
}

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

/// What's between the start codes.
fn units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let starts: Vec<usize> = data.windows(3).enumerate().filter(|w| w.1 == [0, 0, 1]).map(|w| w.0).collect();
    let ends: Vec<usize> = starts.iter().skip(1).copied().chain([data.len()]).collect();
    starts.into_iter().zip(ends).map(|(from, to)| {
        let unit = &data[from + 3..to];
        &unit[..unit.iter().rposition(|b| *b != 0).map_or(0, |n| n + 1)]
    })
}

/// The start of an H.264 file, which says how its pictures are stored.
pub unsafe fn h264_head(stored: &IMFMediaType) -> Option<Vec<u8>> {
    let mut head = vec![0; stored.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ok()? as usize];
    stored.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut head, None).ok()?;
    Some(head)
}

pub fn first_unit(head: &[u8]) -> Option<&[u8]> {
    units(head).find(|u| u.first().is_some_and(|b| b & 0x1F == 7))
}

pub fn h264_says(head: &[u8]) -> Option<rusty_h264_decoder::StreamInfo> {
    rusty_h264_decoder::StreamInfo::parse(first_unit(head)?).ok()
}

/// Whether columns on the left or rows at the top aren't shown.
fn starts_inside(head: &[u8]) -> bool {
    first_unit(head).is_some_and(|u| rusty_h264_decoder::Sps::parse(&crate::marks::unescaped(&u[1..])).is_ok_and(|s| s.frame_crop_left + s.frame_crop_top > 0))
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
        Ok(Reader { reader, path: path.into(), own: None })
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
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(self.path.as_os_str()), None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(stream, true)?;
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

    unsafe fn start(&self, time: i64) -> Result<()> {
        self.reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &crate::rec_native::mf::position(time))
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

    pub unsafe fn jump(&mut self, time: i64) -> Result<()> {
        self.start(time)?;
        let Some(old) = self.own.take() else { return Ok(()) };
        // Windows goes to any key picture, but decoding begins only at one that nothing after it looks
        // back over. So it's looked for further back, at last from the beginning.
        let (mut from, mut back) = (time, 20_000_000);
        while from > 0 {
            let (mut flags, mut sample) = (0, None);
            self.reader.ReadSample(old.stream, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            let data = sample.as_ref().map(|s| bytes(s)).transpose()?.unwrap_or_default();
            if !units(&data).any(|u| u.first().is_some_and(|b| b & 0x1F == 5)) {
                from = (from - back).max(0);
                back *= 4;
                self.start(from)?;
                continue;
            }
            self.start(from)?;
            break;
        }
        let size = old.size;
        let own = Own::new(old.stream, old.head).map_err(|why| windows::core::Error::new(MF_E_INVALID_STREAM_DATA, why))?;
        // (The size that was last read, so that another one is said.)
        self.own = Some(Own { size, ..own });
        Ok(())
    }

    /// The next sample of `stream` (it can be any): its stream, flags and time.
    pub unsafe fn read(&mut self, stream: u32) -> Result<(u32, u32, i64, Option<IMFSample>)> {
        loop {
            if let Some((time, flags, sample)) = self.own.as_mut().and_then(|o| o.ready.pop_front()) {
                return Ok((self.own.as_ref().map_or(0, |o| o.stream), flags, time, Some(sample)));
            }
            let (mut idx, mut flags, mut time, mut sample) = (0, 0, 0, None);
            self.reader.ReadSample(stream, 0, Some(&mut idx), Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            let Some(own) = self.own.as_mut().filter(|o| o.stream == idx) else { return Ok((idx, flags, time, sample)) };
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
