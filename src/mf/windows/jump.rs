//! Going elsewhere in a video that is open.

use super::*;

/// On the processor, a jump while Windows' decoder of H.264 works can make it wait for itself for ever: one in
/// a few thousand did. One that wasn't read from never did.
pub(super) unsafe fn can_get_stuck(reader: &Reader, stream: u32) -> bool {
    let kind = reader.GetNativeMediaType(stream, 0).and_then(|t| t.GetGUID(&MF_MT_SUBTYPE));
    reader.size_here().is_none() && kind.is_ok_and(|k| [MFVideoFormat_H264, MFVideoFormat_H264_ES].contains(&k)) && !decodes_on_card(reader, stream)
}

/// Whether the graphics card decodes. It doesn't take every video, and then Windows' decoder does it on the
/// processor without a word: only then its pictures aren't its own.
unsafe fn decodes_on_card(reader: &IMFSourceReader, stream: u32) -> bool {
    super::decoder(reader, stream).and_then(|d| d.GetOutputStreamInfo(0)).is_ok_and(|i| i.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0)
}

impl Stills {
    /// Read on from the key picture at or before `time` (100 ns).
    pub fn jump(&mut self, time: i64) -> Result<(), String> {
        let to = (time.max(0) + self.late).min(self.length.saturating_sub(10_000).max(0));
        unsafe {
            let used = std::mem::replace(&mut self.used, true);
            self.jumped = None;
            if used && can_get_stuck(&self.reader, self.stream) {
                // (When it's there: the card doesn't take this video.)
                self.opened.1 = None;
                let mut new = self.another()?;
                // (Without an index it stays at the beginning. Then this one goes on.)
                if new.reader.jump(to).map_err(|e| e.to_string())? == 0 && to > 0 && cannot_jump(&new.reader, to) {
                    return Err("The file has no index.".into());
                }
                self.becomes(new);
                return Ok(());
            }
            match self.reader.jump(to) {
                // (No reader can jump in a file without an index.)
                Err(_) if used && self.reader.lands(self.stream, to).is_ok() => self.anew(to),
                done => done.map(|to| self.jumped = Some(to).filter(|_| used)).map_err(|e| e.to_string()),
            }
        }
    }

    /// The same video, opened once more.
    fn another(&self) -> Result<Stills, String> {
        let (path, gpu, room) = &self.opened;
        Stills::with(path, gpu.as_ref(), room, Session::start()?)
    }

    fn becomes(&mut self, new: Stills) {
        *self = Stills { used: true, _trim: self._trim.take(), ..new };
    }

    /// Another reader takes over, from the key picture at or before `to`.
    pub(super) unsafe fn anew(&mut self, to: i64) -> Result<(), String> {
        self.becomes(self.another()?);
        self.reader.jump(to).map(|_| ()).map_err(|e| e.to_string())
    }
}

/// Three seconds of H.264, small enough that nothing else decodes it.
#[cfg(test)]
pub(super) fn short_clip() -> std::path::PathBuf {
    let file = std::env::temp_dir().join(format!("sharecrab-jumps-{}.mp4", crate::naming::random_u64()));
    let writer = Writer::new(&file, 64, 64, 30, 500, 0).unwrap();
    for n in 0..90i64 {
        writer.write(&[n as u8, 0, 0, 255].repeat(64 * 64), n * 333_333, 333_333).unwrap();
    }
    writer.finish().unwrap();
    file
}

/// Without the graphics card, a decoder that was read from isn't sent elsewhere: it can wait for ever then.
#[test]
fn a_jump_without_the_graphics_card_takes_a_new_decoder() {
    use windows::core::Interface;
    let _s = Session::start().unwrap();
    let file = short_clip();
    let mut video = Stills::open(&file, false, &Default::default()).unwrap();
    let mut first = video.reader.as_raw();
    video.jump(0).unwrap();
    assert_eq!(video.reader.as_raw(), first, "nothing was read yet");
    for to in [20_000_000, 5_000_000] {
        assert!(video.read().unwrap().is_some());
        video.jump(to).unwrap();
        assert_ne!(video.reader.as_raw(), first);
        first = video.reader.as_raw();
        let at = video.read().unwrap().unwrap().1;
        assert!(at <= to + 10_000, "{at} for {to}");
    }
    drop(video);
    std::fs::remove_file(&file).unwrap();
}

/// A card that doesn't take a video this wide isn't used for it. Then it's the same as without one.
#[test]
fn a_video_that_the_card_refuses_is_opened_without_it() {
    use crate::testvideos::*;
    use windows::core::Interface;
    let _s = Session::start().unwrap();
    let Some((_, card)) = gpu_manager() else { return };
    for (w, h) in [(320u32, 240u32), (4112, 64)] {
        let file = temp("wide");
        exact_pictures(&file, w, h, PLAIN, &[HD; 12]);
        let taken = unsafe { crate::reading::takes(&card, u64::from(w) << 32 | u64::from(h)) };
        let mut video = Stills::open(&file, true, &Default::default()).unwrap();
        assert_eq!(video.opened.1.is_some(), taken, "{w} x {h}");
        assert!(video.read().unwrap().is_some());
        assert_eq!(unsafe { decodes_on_card(&video.reader, video.stream) }, taken, "{w} x {h}");
        let first = video.reader.as_raw();
        video.jump(0).unwrap();
        assert_eq!(video.reader.as_raw() == first, taken, "{w} x {h}");
        assert!(video.read().unwrap().is_some());
        drop(video);
        std::fs::remove_file(&file).unwrap();
    }
}

/// Whether what plays `path` can stay open for its next place.
#[cfg(test)]
pub fn can_stay(path: &std::path::Path) -> bool {
    let video = Stills::open(path, true, &Default::default()).unwrap();
    unsafe { !can_get_stuck(&video.reader, video.stream) }
}
