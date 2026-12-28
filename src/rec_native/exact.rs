//! The exact copy of a recording: each picture as it was, in an animated WebP that is written beside the recording.

use super::Frame;
use crate::gifrec::{GifRecorder, Kept};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;

/// An exact copy that's still being written: where it is and how many pictures it lacks, or why there's none.
pub type ExactJob = JoinHandle<Result<(PathBuf, u64), String>>;
pub(super) type ExactSlot = Arc<crate::locks::Mutex<Option<ExactJob>>>;

/// The most an exact copy may need while recording (compressed, on disk).
const EXACT_MOST: u64 = 12 << 30;
/// It leaves so much free on the drive with the temporary files. (Looked at each time so much was stored.) Else the
/// recording itself would have to end for it.
const LEAVES: u64 = 1 << 30;
const LOOKS_AFTER: u64 = 64 << 20;

/// Whether there is still room for a copy. It ends before the recording has to.
#[derive(Default)]
pub(super) struct CopyRoom {
    /// How much is stored when it's looked at next.
    looks: u64,
}

impl CopyRoom {
    pub(super) fn is_there(&mut self, copy: &GifRecorder) -> Result<(), String> {
        if copy.stored() > EXACT_MOST {
            return Err("too much changed to keep every pixel (over 12 GB)".into());
        }
        if copy.stored() >= self.looks {
            self.looks = copy.stored() + LOOKS_AFTER;
            if crate::savefile::room(&crate::os::files::working_folder()).is_some_and(|free| free < LEAVES) {
                return Err("there was no room for it on the drive with the temporary files".into());
            }
        }
        Ok(())
    }
}

/// Pictures on their way into an exact copy.
pub(super) struct Exact {
    pub(super) tx: Option<SyncSender<Frame>>,
    pub(super) free: Receiver<Vec<u8>>,
    pub(super) missed: Arc<AtomicU64>,
    pub(super) made: usize,
}

impl Exact {
    /// The copy's own thread starts right away; its result ends up in `slot`.
    pub(super) fn start(out: PathBuf, w: u32, h: u32, slot: &ExactSlot, discard: Arc<AtomicBool>, kept: Kept) -> Option<Exact> {
        let mut rec = GifRecorder::for_exact_in(w, h, kept).ok()?;
        let (tx, rx) = sync_channel::<Frame>(6);
        let (free_tx, free) = std::sync::mpsc::channel();
        let missed = Arc::new(AtomicU64::new(0));
        let missed2 = missed.clone();
        let job = std::thread::Builder::new()
            .name("exact-copy".into())
            .spawn(move || {
                crate::faults::part_of(crate::faults::Code::RecordCopy);
                crate::gifrec::exact_fits(w as usize, h as usize)?;
                let (mut end, mut room) = (0, CopyRoom::default());
                for f in rx {
                    end = f.time;
                    if f.px.is_empty() {
                        break;
                    }
                    room.is_there(&rec)?;
                    rec.push(&f.px, f.time)?;
                    let _ = free_tx.send(f.px);
                }
                let out = put_exact(&mut rec, &out, end, &discard)?;
                Ok((out, missed2.load(Ordering::SeqCst)))
            })
            .ok()?;
        if let Ok(mut s) = slot.lock() {
            *s = Some(job);
        }
        Some(Exact { tx: Some(tx), free, missed, made: 0 })
    }

    /// A buffer to fill; None when the copy can't keep up right now (that picture is left out of it).
    pub(super) fn buffer(&mut self, len: usize) -> Option<Vec<u8>> {
        let b = match self.free.try_recv() {
            Ok(b) => Some(b),
            Err(_) if self.made < 8 => {
                self.made += 1;
                Some(vec![0u8; len])
            }
            Err(_) => None,
        };
        if b.is_none() && self.tx.is_some() {
            self.missed.fetch_add(1, Ordering::SeqCst);
        }
        b
    }

    pub(super) fn send(&mut self, px: Vec<u8>, time: i64) {
        if let Some(tx) = &self.tx {
            match tx.try_send(Frame { px, time }) {
                Ok(()) => {}
                Err(std::sync::mpsc::TrySendError::Full(_)) => {
                    self.made = self.made.saturating_sub(1);
                    self.missed.fetch_add(1, Ordering::SeqCst);
                }
                // The copy gave up (no room): recording goes on without it.
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => self.tx = None,
            }
        }
    }

    pub(super) fn end(&mut self, time: i64) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Frame { px: Vec::new(), time });
        }
    }
}

/// The exact copy comes to its place only whole, as the GIF does. Where that is: another file can have its name by now.
pub(super) fn put_exact(rec: &mut GifRecorder, out: &Path, end: i64, discard: &AtomicBool) -> Result<PathBuf, String> {
    let made = crate::savefile::half_name(out);
    rec.finish_exact(&made, end, discard)?;
    crate::savefile::on_the_drive(&made).map_err(|e| e.to_string())?;
    let _only = crate::os::files::Placing::start(out);
    let name = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
    let to = crate::naming::free_path(out.parent().unwrap_or(Path::new("")), &name(out.file_stem()), &name(out.extension()));
    crate::savefile::put_kept(&made, &to).map(|_| to).map_err(|e| e.to_string())
}
