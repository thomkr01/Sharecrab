//! Replay's pictures and video on Windows. Windows' writer for MP4 files in parts writes into a
//! stream of ours instead of a file. On a screen that is too big for H.264, the encoder's pictures come one by one.

use crate::sound::Chunk;
use crate::capture::Rect;
use crate::clock::RecClock;
use crate::locks::Mutex;
use crate::mf;
use crate::mp4file::{Holds, Mp4};
use crate::rec_native::{Direct, Extras};
use crate::replay::parts::{self, Endless};
use crate::replay::{open, Clip, Eyes, Part, Plan, Shelf, World};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::sync::{Arc, MutexGuard};
use std::time::Instant;
use windows::core::{implement, Ref, Result as WinResult, BOOL};
use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;

/// A picture on the graphics card.
pub type Picture = ID3D11Texture2D;

/// Makes video of the pictures: the graphics card's encoder, through Windows' writer.
pub struct Press {
    writer: mf::Writer,
    /// None: the writer puts the pictures into the memory itself.
    file: Option<Arc<Mutex<Endless>>>,
}

impl Press {
    pub fn new(device: &ID3D11Device, shelf: &Arc<Mutex<Shelf>>, fps: u32, kbps: u32) -> Result<Press, String> {
        let (w, h) = open(shelf).size;
        let manager = mf::manager_for(device)?;
        if mf::too_big_for_h264(w, h) {
            // (Windows' writer for files in parts refuses H.265, so each picture is a part here.)
            let shelf = shelf.clone();
            let each = move |begin, end, data, described: Option<Vec<u8>>| {
                let mut shelf = open(&shelf);
                let key = described.is_some().then_some(begin);
                shelf.head = described.unwrap_or(std::mem::take(&mut shelf.head));
                shelf.add(data, begin, end, key);
            };
            return Ok(Press { writer: mf::Writer::each(Box::new(each), (w, h), fps, kbps, (device.clone(), manager))?, file: None });
        }
        let file = Arc::new(Mutex::new(Endless::new(shelf.clone())));
        let writer = mf::Writer::with_device(mf::Target::Parts(&stream(file.clone())), w, h, fps, kbps, device.clone(), manager, 0)?;
        Ok(Press { writer, file: Some(file) })
    }

    /// (Never needed: Windows shows a lock on a desktop of its own, which is never read.)
    pub fn hide(&mut self, _: i64, _: i64) -> Result<(), String> {
        Ok(())
    }

    /// The next picture becomes a key picture.
    pub fn key_picture(&mut self) {
        self.writer.key_picture();
    }

    /// A picture that's there from `time` on, for so long (100 ns).
    pub fn write(&mut self, picture: Picture, time: i64, lasts: i64) -> Result<(), String> {
        let sample = mf::texture_sample(&picture, time)?;
        if let Some(file) = &self.file {
            open(file).picture(time);
        }
        self.writer.write_sample(&sample, lasts)
    }
}

/// Write a clip as an MP4. `beside` is for its parts meanwhile.
pub fn write(clip: Clip, beside: &Path, to: &Path) -> Result<(), String> {
    let begins = clip.begins();
    let file = std::fs::File::create(beside).map_err(|e| e.to_string())?;
    if mf::too_big_for_h264(clip.size.0, clip.size.1) {
        one_by_one(clip.head, clip.size, clip.key, clip.parts, file).map_err(|e| e.to_string())?;
    } else {
        let mut file = std::io::BufWriter::new(file);
        parts::write(&clip.head, clip.parts, &mut file).and_then(|()| file.into_inner().map(drop).map_err(|e| e.into_error())).map_err(|e| e.to_string())?;
    }
    mf::remux_from(beside, to, begins, &clip.sound).map(drop)
}

/// Write parts that are one H.265 picture each, from this time on.
fn one_by_one(config: Vec<u8>, (w, h): (u32, u32), from: i64, parts: Vec<Part>, file: std::fs::File) -> std::io::Result<()> {
    let mut file = Mp4::new(file, vec![Holds::Video { coded: b"hvc1", config, size: (w as u16, h as u16) }])?;
    for part in parts {
        // The one before stays for those that the encoder left out.
        let begin = part.start - from;
        if file.reaches(0) > 0 && crate::mp4file::video_time(begin) > file.reaches(0) + 1 {
            file.until(0, &[], begin, false)?;
        }
        file.until(0, &part.data, part.end - from, part.key.is_some())?;
    }
    file.finish()?.1.map_or(Ok(()), Err)
}

/// What Settings says about it besides.
pub fn note() -> &'static str {
    if screens().iter().all(|(_, name)| can_film(name)) { "" } else { " It can't keep a screen that is turned." }
}

/// (Windows asks nobody before a screen is read.)
pub fn take_back(_: &AtomicBool) {}

#[derive(Clone, Default)]
pub struct Pc {
    /// The name of the screen to film. None: the main one, whichever that is.
    which: Option<String>,
    /// The person knows that the microphone is missing.
    told: Arc<AtomicBool>,
}

struct Screen {
    direct: Direct,
    screen: Rect,
}

fn game_on(screen: Rect) -> bool {
    crate::gamecap::fullscreen_foreground() == Some(screen)
}

/// All screens, the main one first: where each is, and its name. (Screens that show the same are one.)
pub fn screens() -> Vec<(Rect, String)> {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW};
    use windows_sys::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
    type Found = Vec<(bool, (Rect, String))>;
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, found: LPARAM) -> windows_sys::core::BOOL {
        let mut mi: MONITORINFOEXW = std::mem::zeroed();
        mi.monitorInfo.cbSize = std::mem::size_of_val(&mi) as u32;
        if GetMonitorInfoW(monitor, &mut mi as *mut _ as _) != 0 {
            let r = mi.monitorInfo.rcMonitor;
            let area = Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top };
            let name = String::from_utf16_lossy(&mi.szDevice).trim_end_matches('\0').to_string();
            (*(found as *mut Found)).push((mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0, (area, name)));
        }
        1
    }
    let mut found = Found::new();
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(each), &mut found as *mut _ as LPARAM) };
    found.sort_by_key(|(main, _)| !main);
    found.into_iter().map(|(_, screen)| screen).collect()
}

/// Not a screen that is turned: its pictures can't be read through the graphics card.
pub fn can_film(name: &str) -> bool {
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS};
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    unsafe {
        let mut mode: DEVMODEW = std::mem::zeroed();
        mode.dmSize = std::mem::size_of_val(&mode) as u16;
        EnumDisplaySettingsW(name.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) == 0 || mode.Anonymous1.Anonymous2.dmDisplayOrientation == 0
    }
}

/// Whether the PC is locked: nothing on the screen can be read then.
pub fn locked() -> bool {
    use windows_sys::Win32::System::RemoteDesktop::*;
    let (mut info, mut len) = (std::ptr::null_mut(), 0u32);
    unsafe {
        if WTSQuerySessionInformationW(std::ptr::null_mut(), WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut info, &mut len) == 0 || info.is_null() {
            return false;
        }
        let told = len as usize >= std::mem::size_of::<WTSINFOEXW>();
        let info = info as *mut WTSINFOEXW;
        let locked = told && (*info).Level == 1 && (*info).Data.WTSInfoExLevel1.SessionFlags as u32 == WTS_SESSIONSTATE_LOCK;
        WTSFreeMemory(info as _);
        locked
    }
}

impl World for Pc {
    fn screens(&self) -> Vec<(Rect, String)> {
        screens()
    }

    fn can_film(&self, screen: &str) -> bool {
        can_film(screen)
    }

    fn of(&self, screen: Option<String>) -> Pc {
        Pc { which: screen, ..self.clone() }
    }

    fn screen(&self) -> Option<(Rect, String)> {
        screens().into_iter().find(|(_, name)| self.which.as_ref().is_none_or(|which| which == name))
    }

    fn locked(&self) -> Option<Instant> {
        // (Nothing was read since it began.)
        locked().then(Instant::now)
    }

    fn open(&self, area: Rect, plan: &Plan, _: &Arc<AtomicBool>) -> Result<Box<dyn Eyes>, String> {
        let (screen, name) = self.screen().ok_or("The screen isn't there.")?;
        if !can_film(&name) {
            return Err("A screen that is turned can't be kept.".into());
        }
        let extras = Extras { hdr: plan.hdr, highlight: plan.highlight, ..Default::default() };
        Ok(Box::new(Screen { direct: Direct::open(area, plan.fps, plan.cursor, game_on(screen), &extras)?, screen }))
    }

    fn listen(&self, plan: &Plan, clock: Arc<RecClock>, tx: Sender<Chunk>) -> Box<dyn std::any::Any> {
        crate::replay::listen(plan, clock, tx, &self.told)
    }
}

impl Eyes for Screen {
    fn changed(&mut self) -> Option<bool> {
        self.direct.changed()
    }
    fn reopen(&mut self) -> bool {
        self.direct.reopen()
    }
    fn moved(&mut self, to: Rect) -> bool {
        self.direct.moved(to);
        self.screen = to;
        true
    }
    fn ready(&mut self) -> bool {
        self.direct.ready()
    }
    fn draw(&mut self) -> Option<Picture> {
        self.direct.draw()
    }
    fn press(&self, shelf: &Arc<Mutex<Shelf>>, fps: u32, kbps: u32) -> Result<Press, String> {
        Press::new(self.direct.device(), shelf, fps, kbps)
    }
    fn look_around(&mut self) {
        self.direct.set_game(game_on(self.screen));
    }
    fn fault(&self) -> Result<(), String> {
        crate::os::card::fault(self.direct.device())
    }
}

/// The endless file as the "file" Windows writes to.
#[implement(IMFByteStream)]
struct Stream {
    file: Arc<Mutex<Endless>>,
}

fn stream(file: Arc<Mutex<Endless>>) -> IMFByteStream {
    Stream { file }.into()
}

impl Stream_Impl {
    fn file(&self) -> MutexGuard<'_, Endless> {
        open(&self.file)
    }
}

impl IMFByteStream_Impl for Stream_Impl {
    fn GetCapabilities(&self) -> WinResult<u32> {
        Ok(MFBYTESTREAM_IS_WRITABLE | MFBYTESTREAM_IS_SEEKABLE)
    }

    fn GetLength(&self) -> WinResult<u64> {
        Ok(self.file().len())
    }

    fn SetLength(&self, _length: u64) -> WinResult<()> {
        Ok(())
    }

    fn GetCurrentPosition(&self) -> WinResult<u64> {
        Ok(self.file().at)
    }

    fn SetCurrentPosition(&self, at: u64) -> WinResult<()> {
        self.file().at = at;
        Ok(())
    }

    fn IsEndOfStream(&self) -> WinResult<BOOL> {
        let s = self.file();
        Ok((s.at >= s.len()).into())
    }

    fn Read(&self, _to: *mut u8, _len: u32, _read: *mut u32) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }

    fn BeginRead(&self, _to: *mut u8, _len: u32, _done: Ref<IMFAsyncCallback>, _state: Ref<windows::core::IUnknown>) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }

    fn EndRead(&self, _result: Ref<IMFAsyncResult>) -> WinResult<u32> {
        Err(E_NOTIMPL.into())
    }

    fn Write(&self, from: *const u8, len: u32) -> WinResult<u32> {
        if len == 0 {
            return Ok(0);
        }
        if from.is_null() {
            return Err(E_INVALIDARG.into());
        }
        self.file().write(unsafe { std::slice::from_raw_parts(from, len as usize) });
        Ok(len)
    }

    /// Memory is quick: it's written right away, and Windows is told so in its own way.
    fn BeginWrite(&self, from: *const u8, len: u32, done: Ref<IMFAsyncCallback>, state: Ref<windows::core::IUnknown>) -> WinResult<()> {
        let wrote = self.Write(from, len)?;
        unsafe {
            let count: IMFAttributes = {
                let mut a = None;
                MFCreateAttributes(&mut a, 1)?;
                a.ok_or(E_INVALIDARG)?
            };
            count.SetUINT32(&WROTE, wrote)?;
            let result = MFCreateAsyncResult(&count, done.as_ref(), state.as_ref())?;
            MFInvokeCallback(&result)
        }
    }

    fn EndWrite(&self, result: Ref<IMFAsyncResult>) -> WinResult<u32> {
        use windows::core::Interface;
        unsafe { result.ok()?.GetObject()?.cast::<IMFAttributes>()?.GetUINT32(&WROTE) }
    }

    fn Seek(&self, origin: MFBYTESTREAM_SEEK_ORIGIN, by: i64, _flags: u32) -> WinResult<u64> {
        let mut s = self.file();
        let from = if origin == msoCurrent { s.at } else { 0 };
        s.at = from.checked_add_signed(by).ok_or(E_INVALIDARG)?;
        Ok(s.at)
    }

    fn Flush(&self) -> WinResult<()> {
        Ok(())
    }

    fn Close(&self) -> WinResult<()> {
        Ok(())
    }
}

/// How much a finished `BeginWrite` wrote.
const WROTE: windows::core::GUID = windows::core::GUID::from_u128(0x5b0f7c52_6f1e_4c0b_9a4e_2f5a0f1c7d31);

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::replay::tests::watch;
    use crate::replay::{most_bytes, SECOND};
    use std::time::{Duration, Instant};

    /// The encoder can leave a picture out: the one before stays for it, and the next one keeps its time.
    #[test]
    fn a_picture_that_was_left_out_moves_no_other() {
        let to = std::env::temp_dir().join(format!("sharecrab-gap-{:x}.mp4", crate::naming::random_u64()));
        let shelf = Arc::new(Mutex::new(Shelf::new((5120, 1440), 30, 1 << 20)));
        for n in [0i64, 1, 3] {
            open(&shelf).add(vec![0, 0, 0, 1, 7], n * SECOND, (n + 1) * SECOND, (n == 0).then_some(0));
        }
        let parts = open(&shelf).parts.iter().cloned().collect();
        one_by_one(vec![1; 23], (5120, 1440), 0, parts, std::fs::File::create(&to).unwrap()).unwrap();
        let samples = crate::mp4read::open(&to).unwrap().1.remove(0).samples;
        std::fs::remove_file(&to).unwrap();
        assert_eq!(samples.iter().map(|s| s.decoded).collect::<Vec<_>>(), [0, 90_000, 270_000]);
    }

    /// Paints pictures of one grey.
    pub struct Easel {
        device: ID3D11Device,
        painter: crate::gpu::Painter,
        picture: ID3D11Texture2D,
        size: (u32, u32),
        _trim: mf::Trim,
    }

    impl Easel {
        pub fn new(size: (u32, u32)) -> Result<Easel, String> {
            Easel::on(mf::shared_device().ok_or("no graphics device")?, size)
        }

        pub fn on(device: ID3D11Device, size: (u32, u32)) -> Result<Easel, String> {
            let painter = crate::gpu::Painter::new(&device)?;
            let picture = painter.picture_texture(size.0, size.1).ok_or("no picture")?;
            Ok(Easel { _trim: mf::Trim(device.clone()), device, painter, picture, size })
        }

        pub fn paint(&mut self, level: u8) -> Option<Picture> {
            let (w, h) = self.size;
            self.painter.upload(&self.picture, &vec![level; (w * h * 4) as usize], w);
            let tex = self.painter.video_texture(w, h)?;
            self.painter.to_video(&self.picture, &tex, w, h).then_some(tex)
        }

        pub fn press(&self, shelf: &Arc<Mutex<Shelf>>, fps: u32, kbps: u32) -> Result<Press, String> {
            Press::new(&self.device, shelf, fps, kbps)
        }
    }

    /// This program's own memory in MB.
    pub fn memory() -> f64 {
        use windows_sys::Win32::System::{ProcessStatus::*, Threading::GetCurrentProcess};
        unsafe {
            let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as _, std::mem::size_of_val(&m) as u32);
            m.PrivateUsage as f64 / f64::from(1 << 20)
        }
    }
    /// The proof that Windows' writer can be used this way, in real time with made-up pictures and
    /// sound: still for 25 s (2 pictures a second), moving for 20 s, still again. Each whole second
    /// has a flash and a tone (cargo test -- --ignored --nocapture windows_writes_parts).
    #[test]
    #[ignore = "takes a minute"]
    fn windows_writes_parts() {
        let (w, h, fps, kbps) = (2560u32, 1600u32, 60u32, 34_400u32);
        let _s = mf::Session::start().unwrap();
        let shelf = Arc::new(Mutex::new(Shelf::new((w, h), 30, most_bytes(30, kbps))));
        let endless = Arc::new(Mutex::new(Endless::new(shelf.clone())));
        let file = stream(endless.clone());
        let (device, mgr) = mf::gpu_manager().expect("a graphics card");
        let wr = mf::Writer::with_device(mf::Target::Parts(&file), w, h, fps, kbps, device, mgr, 0).unwrap();
        println!("encoder: {}", wr.encoder_name());
        let row = w as usize * 4;
        let mut seed = 1u32;
        let noise: Vec<u8> = (0..row * (h as usize + 512) / 16)
            .flat_map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                [(seed >> 24) as u8 / 2; 16]
            })
            .collect();
        let began = Instant::now();
        let (mut frame, mut sound, mut key, mut keys) = (0i64, 0u64, 0i64, 0);
        let mut arrived: Vec<(f64, i64, Option<i64>, usize)> = Vec::new();
        let mut most = 0;
        while frame < 60 * i64::from(fps) {
            let second = frame / i64::from(fps);
            let moving = (25..45).contains(&second);
            let step = if moving { 1 } else { i64::from(fps) / 2 };
            let t = frame * SECOND / i64::from(fps);
            std::thread::sleep(Duration::from_nanos(t as u64 * 100).saturating_sub(began.elapsed()));
            let from = if moving { (frame as usize * 3) % 512 } else { 0 } * row;
            let mut px = noise[from..from + row * h as usize].to_vec();
            if frame % i64::from(fps) < 6 {
                px[..row * 200].fill(255);
            }
            if t >= key {
                keys += i32::from(wr.key_picture());
                key = t + 2 * SECOND;
            }
            open(&endless).picture(t);
            wr.write(&px, t, step * SECOND / i64::from(fps)).unwrap();
            frame += step;
            // Sound up to the next picture, in pieces of 10 ms.
            while sound * 60 < frame as u64 * 48_000 {
                let tone: Vec<i16> = (sound..sound + 480)
                    .flat_map(|i| [if i % 48_000 < 4800 { ((i as f32 * 0.13).sin() * 12_000.0) as i16 } else { 0 }; 2])
                    .collect();
                open(&shelf).sound(&tone);
                sound += 480;
            }
            let s = open(&shelf);
            assert_eq!(s.fault, None);
            most = most.max(s.used());
            for p in &s.parts {
                if arrived.last().is_none_or(|l| p.end > l.1) {
                    arrived.push((began.elapsed().as_secs_f64(), p.end, p.key, p.data.len()));
                }
            }
        }
        println!("{keys} key pictures asked for; most in memory {most} bytes");
        let late = arrived.iter().map(|p| p.0 - p.1 as f64 / 1e7).fold(0.0, f64::max);
        println!("{} parts, the slowest {late:.2} s after its last picture, the biggest {} bytes", arrived.len(), arrived.iter().map(|p| p.3).max().unwrap());
        let keyed: Vec<f64> = arrived.iter().filter_map(|p| Some(p.2? as f64 / 1e7)).collect();
        println!("key pictures {keyed:.2?}");
        assert!(keyed.windows(2).all(|k| k[1] - k[0] <= 2.02), "a key picture is missing");
        let clip = {
            let s = open(&shelf);
            println!("head {} bytes", s.head.len());
            let log = &open(&endless).log;
            let back: Vec<_> = log.windows(2).filter(|w| w[1].0 != w[0].0 + w[0].1 as u64).map(|w| w[1]).collect();
            println!("{} writes, {} of them not after the one before; the first of those: {:?}", log.len(), back.len(), &back[..back.len().min(12)]);
            s.clip(i64::MAX).unwrap()
        };
        let length = clip.length();
        wr.finish().unwrap();
        println!("after the end: {:?}", open(&shelf).fault);

        let dir = std::env::temp_dir().join(format!("sharecrab-parts-{}", crate::naming::random_u64()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("clip.mp4");
        write(clip, &dir.join("parts.mp4"), &out).unwrap();
        println!("clip {:.2} s, {} bytes", length as f64 / 1e7, std::fs::metadata(&out).unwrap().len());
        let s = watch(&out);
        let _ = std::fs::remove_dir_all(&dir);
        println!("{s:.3?}");
        assert!((30.0..33.0).contains(&(length as f64 / 1e7)));
        assert!(s.first < 0.02);
        assert!(s.flashes.len() >= 29 && s.apart < 0.04);
    }
}
