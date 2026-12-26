//! What Windows' encoders of sound take and make, and how a video gets its sound.

use super::{buffer, Codec, Writer};
use windows::core::GUID;
use windows::Win32::Media::MediaFoundation::*;

/// Interleaved 48 kHz stereo 16-bit samples starting at frame `start`.
pub unsafe fn sound_sample(start: u64, samples: &[i16]) -> windows::core::Result<IMFSample> {
    let rate = crate::sound::RATE as u64;
    let s = MFCreateSample()?;
    s.AddBuffer(&buffer(samples.as_ptr() as *const u8, samples.len() * 2)?)?;
    s.SetSampleTime((start * 10_000_000 / rate) as i64)?;
    s.SetSampleDuration((samples.len() as u64 / 2 * 10_000_000 / rate) as i64)?;
    Ok(s)
}

/// 48 kHz stereo sound, with so many bytes a second.
unsafe fn sound_type(kind: &GUID, bytes: u32) -> Result<IMFMediaType, String> {
    let make = || -> windows::core::Result<IMFMediaType> {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, kind)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, crate::sound::RATE)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
        Ok(t)
    };
    make().map_err(|e| e.to_string())
}

/// A sound track's AAC, at 192 kbps.
pub unsafe fn aac_type() -> Result<IMFMediaType, String> {
    sound_type(&MFAudioFormat_AAC, 24_000)
}

/// A sound track: AAC (or the best WMA) from 48 kHz stereo 16-bit.
pub unsafe fn add_sound(writer: &IMFSinkWriter, codec: Codec) -> Result<u32, String> {
    let out = if codec == Codec::Wmv { wma_type(crate::sound::RATE)? } else { aac_type()? };
    let idx = writer.AddStream(&out).map_err(|e| format!("The sound encoder isn't available: {e}"))?;
    take_sound(writer, idx)?;
    Ok(idx)
}

pub unsafe fn take_sound(writer: &IMFSinkWriter, stream: u32) -> Result<(), String> {
    let input = sound_type(&MFAudioFormat_PCM, crate::sound::RATE * 4)?;
    input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4).map_err(|e| e.to_string())?;
    input.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1).map_err(|e| e.to_string())?;
    writer.SetInputMediaType(stream, &input, None).map_err(|e| format!("The sound encoder doesn't accept the sound: {e}"))
}

impl Writer {
    /// A piece of sound number `n`: interleaved 48 kHz stereo 16-bit samples starting at frame `start` of the
    /// recording.
    pub fn write_audio(&self, n: usize, start: u64, samples: &[i16]) -> Result<(), String> {
        self.first.borrow_mut().put(n, start, samples, |track, start, samples| self.into_track(track, start, samples))
    }

    /// The next samples of a sound track of the file.
    fn into_track(&self, track: usize, start: u64, samples: &[i16]) -> Result<(), String> {
        if let Some(live) = &self.live {
            return live.sound(track, start, samples);
        }
        let Some(&stream) = self.audio.get(track) else { return Ok(()) };
        if samples.is_empty() {
            return Ok(());
        }
        unsafe { sound_sample(start, samples).and_then(|s| self.put(stream, &s)).map_err(|e| e.to_string()) }
    }

    /// No more of sound number `n` comes: the pictures after it don't wait for any.
    pub fn sound_ends(&self, n: usize) -> Result<(), String> {
        let track = self.first.borrow().track(n);
        self.track_ends(track)?;
        self.ended.set(self.ended.get() + 1);
        // (The mix ends with the last of them.)
        if track > n && self.ended.get() + 1 == self.audio.len() {
            self.end_mix()?;
            self.track_ends(0)?;
        }
        Ok(())
    }

    fn track_ends(&self, track: usize) -> Result<(), String> {
        self.audio.get(track).map_or(Ok(()), |&stream| unsafe { self.writer.NotifyEndOfSegment(stream) }).map_err(|e| e.to_string())
    }

    /// What's left of the mix.
    pub(super) fn end_mix(&self) -> Result<(), String> {
        self.first.borrow_mut().end(|track, start, samples| self.into_track(track, start, samples))
    }
}

/// The best Windows Media Audio type the encoder offers for 48 kHz stereo.
fn wma_type(rate: u32) -> Result<IMFMediaType, String> {
    use windows::core::Interface;
    unsafe {
        let list = MFTranscodeGetAudioOutputAvailableTypes(&MFAudioFormat_WMAudioV8, MFT_ENUM_FLAG_ALL.0 as u32, None).map_err(|e| format!("The Windows Media Audio encoder isn't available: {e}"))?;
        let mut best: Option<(u32, IMFMediaType)> = None;
        for i in 0..list.GetElementCount().unwrap_or(0) {
            let Some(t) = list.GetElement(i).ok().and_then(|u| u.cast::<IMFMediaType>().ok()) else { continue };
            let ok = t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) == Ok(rate) && t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) == Ok(2);
            let bytes = t.GetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND).unwrap_or(0);
            if ok && best.as_ref().is_none_or(|b| bytes > b.0) {
                best = Some((bytes, t));
            }
        }
        best.map(|b| b.1).ok_or_else(|| "Windows Media Audio has no 48 kHz stereo setting here".into())
    }
}
