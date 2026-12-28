//! The webcam in recordings: on Windows through its own video system (Media Foundation), on Linux
//! through sys/linux/webcam.rs. One thread reads the camera and shrinks its newest picture to the
//! size it's shown at (averaging all the pixels that fall together, so nothing is thrown away); the
//! recorder lays it over each frame.

use crate::area::Rect;
use crate::faults::{self, Code};
use crate::locks::Mutex;
use crate::settings::{Corner, Settings};
use fast_image_resize::{images::{CroppedImage, Image, ImageRef}, FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// How a recording shows the camera.
#[derive(Clone, Debug, PartialEq)]
pub struct CamPlan {
    /// "" = the first camera.
    pub device: String,
    pub corner: Corner,
    pub round: bool,
    /// Width in percent of the recording's, and the distance to the edges in pixels.
    pub width: u32,
    pub margin: u32,
    pub mirror: bool,
}

impl CamPlan {
    /// How recordings show the webcam, when they do.
    pub fn of(s: &Settings) -> Option<CamPlan> {
        s.webcam.then(|| CamPlan {
            device: s.webcam_device.clone(),
            corner: s.webcam_corner,
            round: s.webcam_round,
            width: s.webcam_width,
            margin: s.webcam_margin,
            mirror: s.webcam_mirror,
        })
    }
}

/// A picture ready to be laid over a frame: premultiplied B,G,R,A.
pub struct Picture {
    pub px: Vec<u8>,
    pub w: u32,
    pub h: u32,
}

/// The size a camera picture of `cam` is shown at in a recording of `rec`.
pub fn shown_size(plan: &CamPlan, cam: (u32, u32), rec: (u32, u32)) -> (u32, u32) {
    let m = plan.margin * 2;
    // (A recording can be 2 pixels high.)
    let room = |side: u32| side.saturating_sub(m).max(8).min(side);
    let (room_w, room_h) = (room(rec.0), room(rec.1));
    let w = (rec.0 * plan.width.clamp(5, 100) / 100).max(8).min(room_w);
    if plan.round {
        let d = w.min(room_h);
        return (d, d);
    }
    let h = (w as u64 * cam.1.max(1) as u64 / cam.0.max(1) as u64).max(1) as u32;
    if h > room_h {
        (((room_h as u64 * cam.0 as u64 / cam.1.max(1) as u64) as u32).max(1), room_h)
    } else {
        (w, h)
    }
}

/// Where it goes.
pub fn place(plan: &CamPlan, size: (u32, u32), rec: (u32, u32)) -> (u32, u32) {
    let far = |rec: u32, s: u32| rec.saturating_sub(s).saturating_sub(plan.margin);
    let near = |rec: u32, s: u32| plan.margin.min(rec.saturating_sub(s));
    let x = if matches!(plan.corner, Corner::TopLeft | Corner::BottomLeft) { near(rec.0, size.0) } else { far(rec.0, size.0) };
    let y = if matches!(plan.corner, Corner::TopLeft | Corner::TopRight) { near(rec.1, size.1) } else { far(rec.1, size.1) };
    (x, y)
}

/// Which of a camera's modes (width, height, pictures a second) is used for a recording of `area`:
/// fluid first (24 a second or more), then the smallest that's at least as big as it's shown, or the
/// biggest there is. Of equal ones the first.
pub fn best_mode(plan: &CamPlan, area: Rect, modes: impl IntoIterator<Item = (u32, u32, f64)>) -> Option<usize> {
    let want = shown_size(plan, (16, 9), (area.w as u32, area.h as u32)).0;
    let rank = |(w, h, fps): (u32, u32, f64)| {
        let (big, pixels) = (w >= want, w as i64 * h as i64);
        (fps >= 23.9, big, if big { -pixels } else { pixels })
    };
    let ranks = modes.into_iter().map(rank).enumerate();
    ranks.reduce(|best, next| if next.1 > best.1 { next } else { best }).map(|(at, _)| at)
}

/// The camera's picture (top-down B,G,R,X) as it's shown.
pub fn prepare(plan: &CamPlan, cam: &[u8], cw: u32, ch: u32, rec: (u32, u32)) -> Picture {
    let (w, h) = shown_size(plan, (cw, ch), rec);
    // The part of the camera picture that's shown: all of it, or the middle square.
    let (sx, sy, sw, sh) = if plan.round {
        let d = cw.min(ch);
        ((cw - d) / 2, (ch - d) / 2, d, d)
    } else {
        (0, 0, cw, ch)
    };
    let mut px = vec![0u8; (w * h * 4) as usize];
    // Averages when shrinking, smooth when enlarging.
    let how = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear)).use_alpha(false);
    if let (Ok(from), Ok(mut to)) = (ImageRef::new(cw, ch, cam, PixelType::U8x4), Image::from_slice_u8(w, h, &mut px, PixelType::U8x4)) {
        // Cut out first, so that the pixels beside the square don't count.
        if let Ok(from) = CroppedImage::new(&from, sx, sy, sw, sh) {
            let _ = Resizer::new().resize(&from, &mut to, &how);
        }
    }
    let r = w as f32 / 2.0;
    for (y, row) in px.chunks_exact_mut(w as usize * 4).enumerate() {
        let row = row.as_chunks_mut::<4>().0;
        if plan.mirror {
            row.reverse();
        }
        row.iter_mut().for_each(|p| p[3] = 255);
        if plan.round {
            // (All between these two is whole.)
            let whole = ((r - 1.0).powi(2) - (y as f32 + 0.5 - r).powi(2)).max(0.0).sqrt();
            for x in (0..(r - whole) as usize).chain((r + whole) as usize..row.len()) {
                let p = &mut row[x];
                let d = ((x as f32 + 0.5 - r).powi(2) + (y as f32 + 0.5 - r).powi(2)).sqrt();
                let solid = (r - d + 0.5).max(0.0);
                if solid < 1.0 {
                    *p = p.map(|c| (c as f32 * solid + 0.5) as u8);
                }
            }
        }
    }
    Picture { px, w, h }
}

/// Lay a picture over a frame in memory (top-down B,G,R,X rows).
pub fn blend(frame: &mut [u8], fw: usize, p: &Picture, at: (u32, u32)) {
    for y in 0..p.h as usize {
        let d = &mut frame[((y + at.1 as usize) * fw + at.0 as usize) * 4..][..p.w as usize * 4];
        let s = &p.px[y * p.w as usize * 4..][..p.w as usize * 4];
        for (d, s) in d.chunks_exact_mut(4).zip(s.chunks_exact(4)) {
            // (Nearly all of a camera's picture is.)
            if s[3] == 255 {
                d[..3].copy_from_slice(&s[..3]);
                continue;
            }
            let rest = 255 - s[3] as u32;
            for c in 0..3 {
                d[c] = (s[c] as u32 + (d[c] as u32 * rest + 127) / 255).min(255) as u8;
            }
        }
    }
}

/// The ring around the mouse pointer in a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ring {
    /// Where the pointer is in the frame.
    pub at: (i32, i32),
    pub look: RingLook,
}

/// Whether a mouse button is held, and the scale of the screen that the pointer is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RingLook {
    pub held: bool,
    pub scale: f32,
}

impl Ring {
    /// Where the corner of its picture goes, which has this width.
    pub fn corner(&self, side: u32) -> (i32, i32) {
        (self.at.0 - side as i32 / 2, self.at.1 - side as i32 / 2)
    }

    /// Lays it over a frame. `drawn` keeps its picture for the next one.
    pub fn lay(&self, frame: &mut [u8], w: usize, h: usize, drawn: &mut Option<(RingLook, Picture)>) {
        let (_, picture) = match drawn.take().filter(|(look, _)| *look == self.look) {
            Some(same) => drawn.insert(same),
            None => drawn.insert((self.look, ring_at(self.look.held, self.look.scale))),
        };
        blend_clipped(frame, w, h, picture, self.corner(picture.w));
    }
}

/// The ring drawn around the mouse pointer (premultiplied B,G,R,A) on a screen with this scale;
/// brighter and orange while a button is held.
pub fn ring_at(pressed: bool, scale: f32) -> Picture {
    let r = 22.0 * scale;
    let n = (24.0 * scale).round() as u32 * 2;
    let c = n as f32 / 2.0;
    let (col, fill): ([f32; 3], f32) = if pressed { ([0.0, 140.0, 255.0], 0.38) } else { ([0.0, 215.0, 255.0], 0.22) };
    let mut px = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
            let inside = (r - d + 0.5).clamp(0.0, 1.0);
            let edge = (1.5 * scale + 0.1 - (d - (r - 1.5 * scale)).abs()).clamp(0.0, 1.0);
            let a = (fill * inside).max(0.9 * edge);
            let o = &mut px[((y * n + x) * 4) as usize..][..4];
            for k in 0..3 {
                o[k] = (col[k] * a).round() as u8;
            }
            o[3] = (a * 255.0).round() as u8;
        }
    }
    Picture { px, w: n, h: n }
}

#[cfg(target_os = "linux")]
pub use crate::sys::webcam::cameras;

/// Where the pointer is on the screen and whether a mouse button is held.
#[cfg(windows)]
pub fn pointer() -> Option<((i32, i32), bool)> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
    unsafe {
        let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
        if windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) == 0 {
            return None;
        }
        let held = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|k| GetAsyncKeyState(*k as i32) as u16 & 0x8000 != 0);
        Some(((p.x, p.y), held))
    }
}

/// Lay a picture over a frame (top-down B,G,R,X rows) at a place that may be partly outside it.
pub fn blend_clipped(frame: &mut [u8], fw: usize, fh: usize, p: &Picture, at: (i32, i32)) {
    for y in 0..p.h as i32 {
        let fy = at.1 + y;
        if fy < 0 || fy >= fh as i32 {
            continue;
        }
        for x in 0..p.w as i32 {
            let fx = at.0 + x;
            if fx < 0 || fx >= fw as i32 {
                continue;
            }
            let s = &p.px[((y * p.w as i32 + x) * 4) as usize..][..4];
            if s[3] == 0 {
                continue;
            }
            let d = &mut frame[((fy as usize) * fw + fx as usize) * 4..][..4];
            let rest = 255 - s[3] as u32;
            for c in 0..3 {
                d[c] = (s[c] as u32 + (d[c] as u32 * rest + 127) / 255).min(255) as u8;
            }
        }
    }
}

/// A running camera.
pub struct Camera {
    pub plan: CamPlan,
    stop: Arc<AtomicBool>,
    seq: Arc<AtomicU64>,
    latest: Arc<Mutex<Option<Arc<Picture>>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Camera {
    /// How many pictures came so far (a new one means the frame changed).
    pub fn seq(&self) -> u64 {
        self.seq.load(Ordering::SeqCst)
    }

    pub fn latest(&self) -> Option<Arc<Picture>> {
        self.latest.lock().ok()?.clone()
    }

    /// A camera whose pictures come from the test itself.
    #[cfg(all(test, windows))]
    pub fn made_up(plan: CamPlan, rec: (u32, u32), mut next: impl FnMut(u64) -> (Vec<u8>, u32, u32) + Send + 'static) -> Camera {
        let stop = Arc::new(AtomicBool::new(false));
        let seq = Arc::new(AtomicU64::new(0));
        let latest = Arc::new(Mutex::new(None));
        let (s, q, l, p) = (stop.clone(), seq.clone(), latest.clone(), plan.clone());
        let thread = std::thread::spawn(move || {
            let mut i = 0;
            while !s.load(Ordering::SeqCst) {
                let (px, w, h) = next(i);
                *l.lock().unwrap() = Some(Arc::new(prepare(&p, &px, w, h, rec)));
                i = q.fetch_add(1, Ordering::SeqCst) + 1;
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        Camera { plan, stop, seq, latest, thread: Some(thread) }
    }

    /// Start the camera for a recording of `area`; its first picture may come a moment later.
    pub fn start(plan: CamPlan, area: Rect) -> Result<Camera, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let seq = Arc::new(AtomicU64::new(0));
        let latest = Arc::new(Mutex::new(None));
        let (ready_tx, ready) = std::sync::mpsc::channel();
        let (s, q, l, p) = (stop.clone(), seq.clone(), latest.clone(), plan.clone());
        let thread = std::thread::Builder::new()
            .name("webcam".into())
            .spawn(move || {
                let mut told = false;
                let filmed = || read(
                    &p,
                    area,
                    &s,
                    || {
                        told = true;
                        let _ = ready_tx.send(Ok(()));
                    },
                    |px, w, h| {
                        let pic = Arc::new(prepare(&p, px, w, h, (area.w as u32, area.h as u32)));
                        if let Ok(mut l) = l.lock() {
                            *l = Some(pic);
                        }
                        q.fetch_add(1, Ordering::SeqCst);
                    },
                );
                let r = faults::run(Code::RecordCamera, filmed);
                let broke = r.is_none();
                let r = r.unwrap_or_else(|| Err("it broke off".into()));
                match r {
                    Err(e) if !told => {
                        let _ = ready_tx.send(Err(e));
                    }
                    // It was unplugged, for example. Its last picture would stand still until the end.
                    _ if !s.load(Ordering::SeqCst) => {
                        if let Ok(mut l) = l.lock() {
                            *l = None;
                        }
                        q.fetch_add(1, Ordering::SeqCst);
                        // (One that was unplugged is no fault. One that broke off is told already.)
                        if !broke {
                            let why = r.err().map(|e| format!(" ({e})")).unwrap_or_default();
                            crate::faults::say(format!("The webcam stopped{why}. The recording goes on without it."));
                        }
                    }
                    _ => {}
                }
            })
            .map_err(|e| e.to_string())?;
        let mut cam = Camera { plan, stop, seq, latest, thread: Some(thread) };
        match ready.recv_timeout(std::time::Duration::from_secs(8)) {
            Ok(Ok(())) => Ok(cam),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                // Stuck in the camera's driver: don't wait for it.
                cam.stop.store(true, Ordering::SeqCst);
                cam.thread = None;
                Err("the camera didn't start".into())
            }
        }
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The cameras Windows knows, by name (none is switched on for this).
#[cfg(windows)]
pub fn cameras() -> Vec<String> {
    win::list().map(|l| l.into_iter().map(|(n, _)| n).collect()).unwrap_or_default()
}

#[cfg(target_os = "linux")]
use crate::sys::webcam::read;
#[cfg(windows)]
use win::read;

#[cfg(windows)]
mod win {
    use super::*;
    use windows::core::PWSTR;
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::CoTaskMemFree;

    struct Session;

    impl Session {
        fn start() -> Result<Session, String> {
            use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| e.to_string())?;
            }
            Ok(Session)
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            unsafe {
                let _ = MFShutdown();
            }
        }
    }

    pub fn list() -> Result<Vec<(String, IMFActivate)>, String> {
        let _s = Session::start()?;
        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 1).map_err(|e| e.to_string())?;
            let attrs = attrs.ok_or("no attributes")?;
            attrs.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID).map_err(|e| e.to_string())?;
            let mut p: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut n = 0u32;
            MFEnumDeviceSources(&attrs, &mut p, &mut n).map_err(|e| e.to_string())?;
            let mut v = Vec::new();
            for i in 0..n as usize {
                if let Some(a) = std::ptr::read(p.add(i)) {
                    let mut s = PWSTR::null();
                    let mut len = 0u32;
                    if a.GetAllocatedString(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &mut s, &mut len).is_ok() {
                        v.push((s.to_string().unwrap_or_default(), a));
                        CoTaskMemFree(Some(s.0 as _));
                    }
                }
            }
            CoTaskMemFree(Some(p as _));
            Ok(v)
        }
    }

    /// Read the camera until `stop`: `ready` once it runs, then every picture (top-down B,G,R,X).
    pub fn read(plan: &CamPlan, area: Rect, stop: &AtomicBool, ready: impl FnOnce(), mut each: impl FnMut(&[u8], u32, u32)) -> Result<(), String> {
        let _s = Session::start()?;
        let e = |e: windows::core::Error| e.to_string();
        let all = list()?;
        let dev = all
            .iter()
            .find(|(n, _)| *n == plan.device)
            .or_else(|| all.first())
            .map(|(_, a)| a.clone())
            .ok_or("no camera is connected")?;
        unsafe {
            let source: IMFMediaSource = dev.ActivateObject().map_err(|_| "the camera can't be opened (another program may be using it, or Windows' privacy settings block it)".to_string())?;
            let r = run(&source, plan, area, stop, ready, &mut each).map_err(e);
            let _ = source.Shutdown();
            let _ = dev.ShutdownObject();
            r
        }
    }

    unsafe fn run(source: &IMFMediaSource, plan: &CamPlan, area: Rect, stop: &AtomicBool, ready: impl FnOnce(), each: &mut impl FnMut(&[u8], u32, u32)) -> windows::core::Result<()> {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 1)?;
        if let Some(a) = &attrs {
            a.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        }
        let reader = MFCreateSourceReaderFromMediaSource(source, attrs.as_ref())?;
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let (mut modes, mut types) = (Vec::new(), Vec::new());
        let mut i = 0;
        while let Ok(t) = reader.GetNativeMediaType(stream, i) {
            i += 1;
            let (Ok(size), Ok(rate)) = (t.GetUINT64(&MF_MT_FRAME_SIZE), t.GetUINT64(&MF_MT_FRAME_RATE)) else { continue };
            modes.push(((size >> 32) as u32, size as u32, (rate >> 32) as f64 / (rate as u32 as f64).max(1.0)));
            types.push(t);
        }
        if let Some(at) = best_mode(plan, area, modes) {
            let _ = reader.SetCurrentMediaType(stream, None, &types[at]);
        }
        let out = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(stream, None, &out)?;
        ready();
        while !stop.load(Ordering::SeqCst) {
            let mut flags = 0u32;
            let mut sample: Option<IMFSample> = None;
            reader.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0 {
                break;
            }
            let Some(sample) = sample else { continue };
            let cur = reader.GetCurrentMediaType(stream)?;
            let size = cur.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (w, h) = ((size >> 32) as u32, (size & 0xFFFF_FFFF) as u32);
            let stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(w as i32 * 4);
            if let Ok(px) = crate::mf::pixels(&sample, w, h, stride) {
                each(&px, w, h);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> CamPlan {
        CamPlan { device: String::new(), corner: Corner::BottomRight, round: false, width: 20, margin: 20, mirror: false }
    }

    #[test]
    fn a_small_recording_has_room_for_its_camera() {
        for (rec, round) in [(2, 2), (400, 6), (300, 4), (6, 400)].into_iter().flat_map(|r| [(r, false), (r, true)]) {
            let plan = CamPlan { round, ..plan() };
            let (w, h) = shown_size(&plan, (640, 480), rec);
            assert!(w <= rec.0 && h <= rec.1, "{w} x {h} in {rec:?}");
            let p = Picture { px: vec![255; (w * h * 4) as usize], w, h };
            blend(&mut vec![0; (rec.0 * rec.1 * 4) as usize], rec.0 as usize, &p, place(&plan, (w, h), rec));
        }
    }

    #[test]
    fn the_ring_grows_with_the_screen() {
        for (scale, side) in [(1.0, 48), (1.25, 60), (2.0, 96)] {
            let ring = ring_at(false, scale);
            assert_eq!((ring.w, ring.h, ring.px.len()), (side, side, (side * side * 4) as usize));
            let solid = |x: u32| ring.px[((side / 2 * side + x) * 4 + 3) as usize];
            assert!(solid(0) == 0 && solid((3.4 * scale) as u32) > 200 && (50..60).contains(&solid(side / 2)));
        }
    }

    #[test]
    fn sizes_and_places() {
        let p = plan();
        let size = shown_size(&p, (1280, 720), (1920, 1080));
        assert_eq!(size, (384, 216));
        assert_eq!(place(&p, size, (1920, 1080)), (1516, 844));
        let p = CamPlan { corner: Corner::TopLeft, round: true, ..plan() };
        assert_eq!(shown_size(&p, (1280, 720), (1920, 1080)), (384, 384));
        assert_eq!(place(&p, (384, 384), (1920, 1080)), (20, 20));
        // Never bigger than the recording.
        for rec in [(64, 48), (200, 30), (10, 400)] {
            for round in [false, true] {
                let p = CamPlan { width: 100, round, ..plan() };
                let s = shown_size(&p, (640, 480), rec);
                let a = place(&p, s, rec);
                assert!(s.0 + a.0 <= rec.0 && s.1 + a.1 <= rec.1, "{s:?} at {a:?} in {rec:?}");
            }
        }
    }

    #[test]
    fn camera_modes() {
        let area = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        let best = |width: u32, modes: &[(u32, u32, f64)]| best_mode(&CamPlan { width, ..plan() }, area, modes.iter().copied());
        // Shown 384 pixels wide: the smallest that's enough, and fluid before sharp.
        let modes = [(1920, 1080, 30.0), (640, 480, 30.0), (640, 360, 30.0), (320, 240, 30.0), (480, 270, 10.0)];
        assert_eq!(best(20, &modes), Some(2));
        assert_eq!(best(100, &modes), Some(0));
        // None is enough: the biggest. Equal ones: the first.
        assert_eq!(best(100, &modes[1..]), Some(0));
        assert_eq!(best(20, &[(640, 480, 5.0), (640, 480, 30.0), (640, 480, 60.0)]), Some(1));
        assert_eq!(best(20, &[]), None);
    }

    #[test]
    fn pointer_ring() {
        let r = ring_at(false, 1.0);
        assert_eq!((r.w, r.h), (48, 48));
        let at = |p: &Picture, x: u32, y: u32| p.px[((y * p.w + x) * 4) as usize..][..4].to_vec();
        assert_eq!(at(&r, 0, 0)[3], 0, "corners see-through");
        assert!(at(&r, 24, 24)[3] > 30 && at(&r, 24, 24)[3] < 90, "a light fill in the middle");
        assert!(at(&r, 24, 3)[3] > 200, "a solid edge");
        assert!(at(&ring_at(true, 1.0), 24, 24)[3] > at(&r, 24, 24)[3], "stronger while held");
        // Partly outside the frame: only the part inside is drawn.
        let mut f = vec![0u8; 20 * 10 * 4];
        blend_clipped(&mut f, 20, 10, &r, (-30, -30));
        assert!(f.iter().any(|v| *v > 0));
        blend_clipped(&mut f, 20, 10, &r, (500, 500));
    }

    #[test]
    fn a_recorded_ring_has_the_scale_of_its_screen() {
        let (w, h) = (200usize, 160usize);
        let mut drawn = None;
        for (scale, held) in [(1.0, false), (2.0, false), (2.0, true), (1.25, true)] {
            let mut frame = vec![0u8; w * h * 4];
            Ring { at: (100, 80), look: RingLook { held, scale } }.lay(&mut frame, w, h, &mut drawn);
            let row = &frame[80 * w * 4..][..w * 4];
            let seen: Vec<usize> = (0..w).filter(|x| row[x * 4 + 2] > 0).collect();
            let (from, to) = (100.0 - 22.0 * scale, 100.0 + 22.0 * scale);
            assert!((seen[0] as f32 - from).abs() <= 1.0 && (seen[seen.len() - 1] as f32 - to).abs() <= 1.0, "at {scale}: {} to {}", seen[0], seen[seen.len() - 1]);
        }
    }

    #[test]
    fn prepared_pictures() {
        // A grey checkerboard averages to middle grey, not to one of its colours.
        let cam: Vec<u8> = (0..480).flat_map(|y| (0..640).flat_map(move |x| if (x + y) % 2 == 0 { [0u8, 0, 0, 255] } else { [200, 200, 200, 255] })).collect();
        let p = prepare(&plan(), &cam, 640, 480, (1000, 1000));
        assert_eq!((p.w, p.h), (200, 150));
        assert!(p.px.chunks_exact(4).all(|c| (95..=105).contains(&c[0]) && c[3] == 255));
        // Round: corners see-through, middle solid; mirrored: left is right.
        let cam: Vec<u8> = (0..480).flat_map(|_| (0..640).flat_map(|x| if x < 320 { [0u8, 0, 255, 255] } else { [255, 0, 0, 255] })).collect();
        let r = prepare(&CamPlan { round: true, ..plan() }, &cam, 640, 480, (1000, 1000));
        assert_eq!((r.w, r.h, r.px[3]), (200, 200, 0));
        let at = |p: &Picture, x: u32, y: u32| p.px[((y * p.w + x) * 4) as usize..][..4].to_vec();
        assert_eq!(at(&r, 50, 100), vec![0, 0, 255, 255]);
        let m = prepare(&CamPlan { round: true, mirror: true, ..plan() }, &cam, 640, 480, (1000, 1000));
        assert_eq!(at(&m, 50, 100), vec![255, 0, 0, 255]);
        // Over a frame in memory.
        let mut f = vec![100u8; 300 * 300 * 4];
        blend(&mut f, 300, &r, (80, 80));
        assert_eq!(&f[(80 * 300 + 80) * 4..][..3], [100, 100, 100]);
        assert_eq!(&f[(180 * 300 + 130) * 4..][..3], [0, 0, 255]);
    }
}
