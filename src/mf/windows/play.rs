//! Which way a video is played on Windows: on the graphics card that shows it, on another or without one. And
//! what stays open of it between two places.

use super::jump::can_get_stuck;
use super::{gpu_manager, manager_for, open, play_with, CardFrames, Open, Session, Trim};
use crate::playback::{Card, Output, View};
use std::cell::Cell;
use std::path::Path;
use windows::Win32::Media::MediaFoundation::IMFDXGIDeviceManager;

/// Play a video with Windows' decoders, from `start` seconds, as `playback::play_for` does: on the
/// graphics card when possible, without it otherwise. The pictures stay on `view`'s card when they can.
#[cfg(test)]
pub fn play_for(view: &View, path: &Path, start: f64, emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
    play_on(view, path, start, &mut None, emit)
}

/// What stays open of a video between two places that are played, see `playback::play_on`.
pub struct Kept {
    open: Open,
    _rest: Option<Rest>,
    // (Last, so that it ends after what it serves.)
    _session: Session,
}

/// Once the decoder has ended, the driver's spare memory goes too, when no other pictures are wanted soon.
struct Rest(View, Card);

impl Drop for Rest {
    fn drop(&mut self) {
        if self.0.rests() {
            drop(Trim(self.1.clone()));
        }
    }
}

impl Kept {
    /// Opens the video and plays it. Gives what `play_with` says, too.
    fn begin(view: &View, path: &Path, start: f64, gpu: Option<(Card, IMFDXGIDeviceManager)>, card: Option<CardFrames>, emit: &mut dyn FnMut(f64, Output) -> bool) -> Result<(bool, Kept), String> {
        let _session = Session::start()?;
        let (device, gpu) = gpu.unzip();
        let _rest = device.map(|device| Rest(view.clone(), device));
        let mut kept = Kept { open: open(path, gpu, card)?, _rest, _session };
        let done = play_with(&mut kept.open, view, path, start, false, emit).inspect_err(|_| kept.leaves_rest());
        Ok((done?, kept))
    }

    /// A decoder that doesn't answer can hold its device: nobody waits for that.
    fn leaves_rest(&mut self) {
        if self.open.reader.stuck {
            let rest = self._rest.take();
            std::thread::spawn(move || drop(rest));
        }
    }

    /// For the next place. In an MKV only the first jump of a reader is sure to be right, see `Stills::read`,
    /// and a decoder that can get stuck isn't sent elsewhere.
    fn stays(self, path: &Path) -> Option<Kept> {
        let Open { reader, stream, .. } = &self.open;
        let stuck = unsafe { can_get_stuck(reader, *stream) };
        (crate::mp4meta::is_mp4(path) && !stuck).then_some(self)
    }
}

/// `play_for`, with what was `kept` open of the same video.
pub fn play_on(view: &View, path: &Path, start: f64, kept: &mut Option<Kept>, mut emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
    let _s = Session::start()?;
    // The last picture that was given, and where the sound ends that was.
    let (shown, heard) = (Cell::new(None::<f64>), Cell::new(None::<f64>));
    let mut emit = |t: f64, mut out: Output| {
        match &mut out {
            Output::Picture { .. } | Output::Card(_) => shown.set(Some(t)),
            Output::Sound(a) => heard.set(Some(t + a.long())),
            _ => {}
        }
        emit(t, out)
    };
    let (mut outgrown, mut stuck) = (false, false);
    // (One that could be kept can be one too many by now.)
    if let Some(mut open) = kept.take().filter(|k| !unsafe { can_get_stuck(&k.open.reader, k.open.stream) }) {
        match play_with(&mut open.open, view, path, start, true, &mut emit) {
            Ok(true) => {
                *kept = Some(open);
                return Ok(());
            }
            Ok(false) => outgrown = true,
            Err(e) => {
                stuck = open.open.reader.stuck;
                open.leaves_rest();
                // (It's opened once more, on another device.)
                if !stuck || shown.get().is_some() {
                    return Err(e);
                }
            }
        }
    }
    if let Some(frames) = view.card.as_ref().filter(|_| !outgrown && !stuck).and_then(CardFrames::new) {
        let device = frames.device.clone();
        match manager_for(&device).and_then(|gpu| Kept::begin(view, path, start, Some((device, gpu)), Some(frames), &mut emit)) {
            Ok((true, open)) => {
                *kept = open.stays(path);
                return Ok(());
            }
            Ok((false, _)) => outgrown = true,
            Err(e) if shown.get().is_some() => return Err(e),
            Err(e) => crate::applog::line(&format!("Video not kept on the graphics card: {e}")),
        }
    }
    if let Some(gpu) = if outgrown { None } else { gpu_manager() } {
        match Kept::begin(view, path, start, Some(gpu), None, &mut emit) {
            Ok((true, open)) => {
                *kept = open.stays(path);
                return Ok(());
            }
            Err(e) if shown.get().is_some() => return Err(e),
            Ok((false, _)) | Err(_) => {}
        }
    }
    // Without the card it goes on after what was given already. It begins a little before the end of that,
    // since a block of sound is only taken whole, and leaves out what's known. (Sound can end long before the
    // pictures.)
    let (last, heard) = (shown.get(), heard.get());
    let from = last.map_or(start, |t| heard.map_or(t - 1., |h| h.clamp(t - 1., t)) - 0.2).max(start);
    let (_, open) = Kept::begin(view, path, from, None, None, &mut |mut t, mut out| {
        match (&mut out, last, heard) {
            (Output::Picture { .. }, Some(last), _) if t < last + 0.002 => return true,
            (Output::SilentTrack, Some(_), _) => return true,
            (Output::Sound(a), _, Some(heard)) if t < heard => {
                let known = ((heard - t) * f64::from(a.rate)).round() as usize * usize::from(a.channels);
                a.samples.drain(..known.min(a.samples.len()));
                if a.samples.is_empty() {
                    return true;
                }
                t = heard;
            }
            _ => {}
        }
        emit(t, out)
    })?;
    *kept = open.stays(path);
    Ok(())
}

/// `play` as it is on a PC without a usable graphics card.
#[cfg(test)]
pub fn play_soft(path: &Path, mut emit: impl FnMut(f64, Output) -> bool) -> Result<(), String> {
    Kept::begin(&Default::default(), path, 0., None, None, &mut emit).map(|_| ())
}

/// Without the graphics card, what played isn't kept for the next place: its decoder could wait for ever.
#[test]
fn a_decoder_that_can_get_stuck_is_not_kept() {
    let _s = Session::start().unwrap();
    let file = super::jump::short_clip();
    let (done, open) = Kept::begin(&Default::default(), &file, 0., None, None, &mut |_, _| true).unwrap();
    assert!(done && open.stays(&file).is_none());
    std::fs::remove_file(&file).unwrap();
}

/// A kept decoder that doesn't answer at the next place is left behind, and the video is opened once more there.
#[test]
fn a_kept_decoder_that_never_answers_is_opened_again() {
    use crate::{reading::*, testvideos::*};
    let _s = Session::start().unwrap();
    let file = temp("silent");
    exact_pictures(&file, 320, 240, PLAIN, &[HD; 70]);
    let (view, mut kept) = (View::default(), None);
    let first = |start: f64, kept: &mut Option<Kept>| {
        let mut at = None;
        play_on(&view, &file, start, kept, |t, out| {
            at = Some(t).filter(|_| matches!(out, Output::Picture { .. })).or(at);
            at.is_none()
        })
        .unwrap();
        at.unwrap()
    };
    let right = first(1., &mut None);
    first(0., &mut kept);
    if kept.is_some() {
        let silent = SILENT.lock().unwrap_or_else(|e| e.into_inner());
        DEAF.set(1);
        assert_eq!(first(1., &mut kept), right);
        assert!(DEAF.get() == 0 && kept.is_some());
        drop(silent);
        all_answer();
    }
    std::fs::remove_file(&file).unwrap();
}
