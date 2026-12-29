//! Windows' reader of video files, with the decoder here for the H.264 that Windows doesn't decode right.

use crate::marks::{h264_says, starts_inside, units};
use crate::playback::Timed;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use windows::core::{Result, HSTRING};
use windows::Win32::Media::MediaFoundation::*;

pub struct Reader {
    reader: IMFSourceReader,
    pub path: PathBuf,
    own: Option<Own>,
    /// How often it was read from.
    reads: u32,
    /// The VP9 streams when there's a graphics card to decode them, with the time of the picture that
    /// was read last since a jump.
    vp9: Vec<(u32, Option<i64>)>,
    /// The next picture is a VP9 one of another size, which the graphics card can't go on with: once the
    /// pictures grow, NVIDIA's can decode those after that as if what they build on still had the old size.
    /// And now and then Windows ends the video there. Nothing more is read, and another reader has to go on
    /// from this time without the card.
    pub outgrown: Option<i64>,
    /// The H.264 streams that the graphics card decodes, with where the last jump went until they give something.
    h264: Vec<(u32, Option<i64>)>,
    /// Windows' decoder doesn't answer any more. Whatever else this one is asked could wait for ever, too.
    pub stuck: bool,
    /// The parts of an MP4 in parts, once they were looked for.
    parts: std::cell::OnceCell<Option<crate::mp4meta::Parts>>,
}

const RESIZED: u32 = MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32;

/// How long a decoder may take for a picture after a jump. Then the file is read once more without decoding, so
/// that a slow drive has its time, and it gets as long again, or four times what that took.
const LONG: std::time::Duration = std::time::Duration::from_secs(5);

/// The decoders that never answered and were left behind.
static LEFT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// So many were left behind that no more may be. (Tests that leave some behind run beside others.)
pub fn many_left() -> bool {
    LEFT.load(std::sync::atomic::Ordering::SeqCst) >= if cfg!(test) { 100 } else { 4 }
}

/// What reading gives: the stream, its flags, the time and the sample.
type Read = (u32, u32, i64, Option<IMFSample>);

/// For another thread. (Windows' readers and samples can be used from any.)
struct Sent<T>(T);
unsafe impl<T> Send for Sent<T> {}

impl<T> Sent<T> {
    fn get(self) -> T {
        self.0
    }
}

// How many of this thread's next reads after a jump aren't answered while `SILENT` is held.
#[cfg(test)]
thread_local!(pub static DEAF: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
// So many times, a reader of this thread finds after this many reads that Windows' video system has ended.
#[cfg(test)]
thread_local!(pub static ENDED: std::cell::Cell<(u32, u32)> = const { std::cell::Cell::new((0, 1)) });
#[cfg(test)]
pub static SILENT: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Until those that were left behind have all answered.
#[cfg(test)]
pub fn all_answer() {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while LEFT.load(std::sync::atomic::Ordering::SeqCst) > 0 {
        assert!(std::time::Instant::now() < end, "a decoder that was left behind doesn't end");
        std::thread::yield_now();
    }
}

fn silent() -> windows::core::Error {
    windows::core::Error::new(MF_E_INVALIDREQUEST, "Windows' decoder doesn't answer.")
}

unsafe fn sample(reader: &IMFSourceReader, stream: u32) -> Result<Read> {
    let (mut idx, mut flags, mut time, mut sample) = (0, 0, 0, None);
    reader.ReadSample(stream, 0, Some(&mut idx), Some(&mut flags), Some(&mut time), Some(&mut sample))?;
    Ok((idx, flags, time, sample))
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

/// Goes to the key picture at or before `time`. In an MP4 in `parts` Windows says so as well where a stream has
/// nothing, between two parts or after its last one, but then it reads nothing of any. So it's sent to where
/// all have something, without the sound that has ended. (Sound that is only left out for the jump can miss
/// some of what comes.) Gives the time it asked Windows for.
pub unsafe fn go(reader: &IMFSourceReader, path: &Path, parts: Option<&crate::mp4meta::Parts>, time: i64) -> Result<i64> {
    let to = |time| reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &crate::mf::position(time)).map(|_| time);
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

/// Whether the graphics card decodes H.264 of this size. When it doesn't, Windows' decoder says nothing and does it
/// on the processor, but it still sets the card up for it: NVIDIA's driver ended the program there, once in some
/// hundred videos.
pub unsafe fn takes(card: &IMFDXGIDeviceManager, size: u64) -> bool {
    use windows::core::Interface;
    use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_NV12};
    let blocks = |n: u32| n.next_multiple_of(16);
    let how = D3D11_VIDEO_DECODER_DESC { Guid: D3D11_DECODER_PROFILE_H264_VLD_NOFGT, SampleWidth: blocks((size >> 32) as u32), SampleHeight: blocks(size as u32), OutputFormat: DXGI_FORMAT_NV12 };
    let ask = || -> Result<u32> {
        let (handle, mut device) = (card.OpenDeviceHandle()?, None::<ID3D11VideoDevice>);
        let got = card.GetVideoService(handle, &ID3D11VideoDevice::IID, &mut device as *mut _ as *mut *mut std::ffi::c_void);
        card.CloseDeviceHandle(handle)?;
        got?;
        device.ok_or(MF_E_UNSUPPORTED_D3D_TYPE)?.GetVideoDecoderConfigCount(&how)
    };
    ask().is_ok_and(|ways| ways > 0)
}

impl Reader {
    /// Opens the video at `path`. Not with a graphics card that doesn't take its H.264.
    pub unsafe fn open(path: &Path, attrs: &IMFAttributes) -> Result<Reader> {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), attrs)?;
        let (mut vp9, mut h264) = (Vec::new(), Vec::new());
        if let Ok(card) = attrs.GetUnknown::<IMFDXGIDeviceManager>(&MF_SOURCE_READER_D3D_MANAGER) {
            for (i, stored) in (0..).map_while(|i| reader.GetNativeMediaType(i, 0).ok().map(|t| (i, t))) {
                let is = |kinds: &[windows::core::GUID]| stored.GetGUID(&MF_MT_SUBTYPE).is_ok_and(|kind| kinds.contains(&kind));
                if is(&[MFVideoFormat_VP90]) {
                    vp9.push((i, None));
                } else if is(&[MFVideoFormat_H264, MFVideoFormat_H264_ES]) {
                    if stored.GetUINT64(&MF_MT_FRAME_SIZE).is_ok_and(|size| !takes(&card, size)) {
                        return Err(MF_E_UNSUPPORTED_D3D_TYPE.into());
                    }
                    h264.push((i, None));
                }
            }
        }
        Ok(Reader { reader, path: path.into(), own: None, reads: 0, vp9, outgrown: None, h264, stuck: false, parts: Default::default() })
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
        self.vp9.iter_mut().for_each(|v| v.1 = None);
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
            return if self.reads == 0 && crate::mf::cannot_jump(&self.reader, time) { Ok(0) } else { Err(why) };
        }
        for (stream, jumped) in &mut self.h264 {
            *jumped = Some(from).filter(|_| self.reader.GetStreamSelection(*stream).is_ok_and(|s| s.as_bool()));
        }
        let Some(old) = self.own.take() else { return Ok(from) };
        let size = old.size;
        let own = Own::new(old.stream, old.head).map_err(|why| windows::core::Error::new(MF_E_INVALID_STREAM_DATA, why))?;
        // (The size that was last read, so that another one is said.)
        self.own = Some(Own { size, ..own });
        Ok(from)
    }

    /// `sample`, but not for ever. Once in some thousand jumps Windows' decoder of H.264 waits for itself on the
    /// graphics card. Then it's left behind, with the thread that waits for it.
    unsafe fn sample(&mut self, stream: u32) -> Result<Read> {
        let Some((video, to)) = self.h264.iter().find_map(|(i, to)| Some((*i, (*to)?))) else {
            return sample(&self.reader, stream);
        };
        // (Without room in it: what is sent was taken, or nobody waits any more.)
        let (tell, told) = std::sync::mpsc::sync_channel(0);
        let (reader, long) = (Sent(self.reader.clone()), LONG);
        #[cfg(test)]
        let (deaf, long) = if DEAF.get() > 0 { (DEAF.replace(DEAF.get() - 1) > 0, long / 20) } else { (false, long) };
        std::thread::spawn(move || {
            let (reader, _session) = (reader.get(), crate::mf::Session::start());
            #[cfg(test)]
            if deaf {
                drop(SILENT.lock());
            }
            let read = Sent(sample(&reader, stream));
            drop(reader);
            // (It can still answer when it was left behind.)
            if let Err(late) = tell.send(read) {
                drop(late);
                LEFT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }
        });
        let read = told.recv_timeout(long).or_else(|_| {
            let looking = std::time::Instant::now();
            let _ = self.lands(video, to);
            told.recv_timeout(long.max(looking.elapsed() * 4))
        });
        let Ok(read) = read else {
            self.stuck = true;
            LEFT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            crate::applog::line("A video's decoder didn't answer and was left behind.");
            return Err(silent());
        };
        let read = read.get()?;
        self.h264.iter_mut().filter(|(i, _)| *i == read.0).for_each(|(_, to)| *to = None);
        Ok(read)
    }

    /// The next sample of `stream` (it can be any): its stream, flags and time.
    pub unsafe fn read(&mut self, stream: u32) -> Result<Read> {
        #[cfg(test)]
        {
            let (left, after) = ENDED.get();
            if left > 0 && self.reads >= after {
                ENDED.set((left - 1, after));
                return Err(MF_E_SHUTDOWN.into());
            }
        }
        self.reads = self.reads.saturating_add(1);
        if self.stuck {
            return Err(silent());
        }
        loop {
            if let Some((time, flags, sample)) = self.own.as_mut().and_then(|o| o.ready.pop_front()) {
                return Ok((self.own.as_ref().map_or(0, |o| o.stream), flags, time, Some(sample)));
            }
            let (idx, flags, time, sample) = self.sample(stream)?;
            let Some(own) = self.own.as_mut().filter(|o| o.stream == idx) else {
                if let Some((_, last)) = self.vp9.iter_mut().find(|v| v.0 == idx) {
                    // (It's also said with the first picture of any video.)
                    if flags & RESIZED != 0 && (last.is_some() || crate::mf::other_size(&self.reader, idx).unwrap_or(false)) {
                        // (One or two can be lost before this one. Times are rounded.)
                        self.outgrown = Some(last.map_or(time, |t| t + 20_000));
                        return Err(MF_E_TRANSFORM_STREAM_CHANGE.into());
                    }
                    if sample.is_some() {
                        *last = Some(time);
                    }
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
