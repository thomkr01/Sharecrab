//! The shutter from the setup's card to the app, after an installation or an update: a see-through window of the
//! setup that lies over both. The C that turns on the card closes over it, Sharecrab opens under it, and the
//! shutter opens on that. One program draws all of it, so nothing has to fit together on the screen.

use crate::icons::{Turn, Turning};
use crate::install;
use crate::locks::Mutex;
use crate::os::once::Held;
use crate::shutter::{bytes, is_over, pose, Pose, Start};
use std::path::Path;
use std::process::{Child, Command};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::core::{s, Interface, Result};
use windows::Win32::Foundation::{E_FAIL, HWND as Handle};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, MonitorFromWindow, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_MENU;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// How long the closed shutter waits for Sharecrab. Then it opens on the card.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long Sharecrab keeps its window back at most: a graphics driver can hang.
const KEPT_BACK: Duration = Duration::from_secs(5);
/// How round Windows 11 makes a window's corners, at 100 %.
const CORNER: f32 = 8.0;

/// The argument that has Sharecrab open in this place, mostly under the setup's shutter.
const UNDER: &str = "--under-setup";

/// Where the window opens under the shutter of this setup (its process, or 0: no shutter): left, top, width,
/// height, and whether it fills its screen (the place is then the one it goes back to).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Under {
    setup: u32,
    at: [i32; 4],
    full: bool,
}

impl Under {
    pub fn from_arguments(args: &[String]) -> Option<Under> {
        let given = args.iter().skip_while(|a| *a != UNDER).nth(1)?;
        let mut numbers = given.split(',').map(str::parse::<i64>);
        let mut next = || numbers.next()?.ok();
        Some(Under { setup: next()?.try_into().ok()?, at: [next()?.try_into().ok()?, next()?.try_into().ok()?, next()?.try_into().ok()?, next()?.try_into().ok()?], full: next()? == 1 })
    }

    /// The window that had the place `was` (`native::place_of`) comes back there, with no shutter over it.
    pub fn no_shutter(was: &[f32]) -> Option<Under> {
        let (at, full) = crate::native::placed(was)?;
        let (w, h) = size(&at);
        Some(Under { setup: 0, at: [at.left, at.top, w, h], full })
    }

    /// What Sharecrab is started with.
    pub fn arguments(&self) -> [String; 2] {
        let [x, y, w, h] = self.at;
        [UNDER.into(), format!("{},{x},{y},{w},{h},{}", self.setup, i32::from(self.full))]
    }

    /// Held by Sharecrab once its window is drawn.
    fn name(&self) -> String {
        format!("SharecrabUnder{}", self.setup)
    }

    /// Held by the setup until the shutter is gone; and from when it's closed.
    fn plays(&self) -> String {
        format!("SharecrabShutter{}", self.setup)
    }

    fn closed(&self) -> String {
        format!("SharecrabShut{}", self.setup)
    }

    /// The window is larger than the card, so it would be seen before the shutter is closed.
    /// (A shutter that is gone hides nothing any more.) `since`: when it was asked first.
    pub fn may_show(&self, since: Instant) -> bool {
        crate::updates::held(&self.closed()) || !self.goes_on() || since.elapsed() > KEPT_BACK
    }

    fn goes_on(&self) -> bool {
        crate::updates::held(&self.plays())
    }

    /// The window comes up behind the shutter, at once and without the keyboard: the setup hands that over.
    /// (With no shutter it was asked for by a click, and comes to the front.)
    pub fn show(&self, hwnd: isize) {
        let [x, y, w, h] = self.at;
        let other = if self.setup == 0 { None } else { self.other_in_use() };
        without_opening(hwnd, true);
        if self.full {
            crate::native::put_back(hwnd, &[x as f32, y as f32, w as f32, h as f32, 1.0, 1.0]);
        }
        // Twice: going to a screen with another scale changes its size on the way.
        for _ in 0..if self.full { 0 } else { 2 } {
            unsafe { SetWindowPos(hwnd as _, other.unwrap_or(HWND_TOP), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW) };
        }
        // (It came too late for the shutter: nobody hands it the keyboard.)
        if other.is_none() && !self.goes_on() {
            super::window::raise_window(hwnd);
        }
    }

    /// Another program that is in use by now: the window comes behind it.
    fn other_in_use(&self) -> Option<HWND> {
        unsafe {
            let (front, mut of) = (GetForegroundWindow(), 0);
            GetWindowThreadProcessId(front, &mut of);
            // (Behind a window that stays on top, it would stay on top too.)
            let on_top = GetWindowLongPtrW(front, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
            (![0, self.setup, std::process::id()].contains(&of)).then_some(if on_top { HWND_TOP } else { front })
        }
    }

    /// The window is drawn: the shutter may open.
    pub fn drawn(&self, hwnd: isize) {
        without_opening(hwnd, false);
        crate::updates::only_setup(&self.name());
    }
}

/// The shutter of the setup that started this Sharecrab.
fn started_under() -> Option<Under> {
    Under::from_arguments(&std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>())
}

/// Whether this Sharecrab is still behind the shutter of the setup.
pub fn behind() -> bool {
    started_under().is_some_and(|under| under.goes_on())
}

/// Whether it still closes: nothing of the window is seen yet.
pub fn covers() -> bool {
    started_under().is_some_and(|under| under.goes_on() && !crate::updates::held(&under.closed()))
}

/// For something that begins when the shutter opens: the window is drawn again until then.
pub fn wait(window: &gpui::Window) {
    window.request_animation_frame();
}

/// Whether Windows leaves out how it opens, minimises and closes this window.
fn without_opening(hwnd: isize, on: bool) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
    let on = i32::from(on);
    unsafe { DwmSetWindowAttribute(hwnd as _, DWMWA_TRANSITIONS_FORCEDISABLED as u32, &raw const on as _, 4) };
}

/// A key or a click: no more waiting for the end of it.
static SKIPPED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn heard(hwnd: HWND, what: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match what {
        // (Alt alone skips nothing: it may be the first half of Alt+Tab.)
        WM_SYSKEYDOWN | WM_SYSKEYUP if w == usize::from(VK_MENU) => 0,
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_CLOSE => {
            SKIPPED.store(true, Ordering::Relaxed);
            0
        }
        _ => DefWindowProcW(hwnd, what, w, l),
    }
}

/// The shaders, compiled once: it can take a second.
static CODE: OnceLock<std::result::Result<[Vec<u8>; 2], String>> = OnceLock::new();

fn code() -> Result<&'static [Vec<u8>; 2]> {
    let compiled = CODE.get_or_init(|| {
        let shader = |entry, kind| crate::gpu::compile_soon(include_str!("../../shutter/shutter.hlsl"), entry, kind);
        Ok([shader(s!("whole"), s!("vs_5_0"))?, shader(s!("shutter"), s!("ps_5_0"))?])
    });
    compiled.as_ref().map_err(|e| windows::core::Error::new(E_FAIL, e))
}

/// Made by `prepare`, for the next shutter.
static READY: Mutex<Option<Brush>> = Mutex::new(None);

/// Makes ready what takes long, while the setup still works. (An error shows again when it plays.)
pub fn prepare() {
    if !crate::sys::pc::moves() {
        return;
    }
    if let Ok(mut ready) = READY.lock() {
        *ready = Brush::new().and_then(|brush| brush.try_out().map(|()| brush)).ok();
    }
}

/// The C on the card: the scale the card is drawn at (1 is 100 %), the middle of the C's picture and half its
/// width, at 100 %, and how far its turn is.
#[derive(Clone, Copy)]
pub struct Turned {
    pub scale: f32,
    pub at: (f32, f32),
    pub half: f32,
    pub turn: Turn,
}

/// A shutter that is about to play over a card. While it's there, a Sharecrab that starts with its arguments
/// keeps its window back until the shutter is closed.
pub struct Shutter {
    scene: Scene,
    under: Under,
    // (The last to go: whatever is given up here must not show itself before.)
    _plays: Held,
}

impl Shutter {
    /// None: it isn't shown here. `room`: the size inside Sharecrab's window. `was`: where that window was
    /// before an update (`native::place_of`).
    pub fn over(card: isize, c: Turned, room: (f32, f32), was: Option<&[f32]>) -> Option<Shutter> {
        // (Something else is in use by now: nothing may come up over it.)
        if !crate::sys::pc::moves() || unsafe { GetForegroundWindow() } != card as HWND {
            return None;
        }
        let (scene, full) = unsafe { Scene::new(card as HWND, c, room, was) }?;
        let (w, h) = size(&scene.window);
        let under = Under { setup: std::process::id(), at: [scene.window.left, scene.window.top, w, h], full };
        Some(Shutter { scene, _plays: Held::new(&under.plays()), under })
    }

    /// What Sharecrab is started with.
    pub fn arguments(&self) -> [String; 2] {
        self.under.arguments()
    }

    /// Plays it over the card, and opens it on the Sharecrab that `app` tells of. It takes as long as the
    /// shutter: not for a thread that draws. False: Sharecrab isn't there, the card goes on.
    pub fn play(self, app: Receiver<Told>) -> bool {
        // (An update goes on without it, whatever happens here.)
        let played = crate::faults::caught(crate::faults::Code::Background, || self.scene.play(&self.under, app));
        played.unwrap_or(Ok(false)).unwrap_or_else(|e| {
            crate::applog::line(&format!("Error: the shutter couldn't be shown: {e}"));
            false
        })
    }

    /// The same, and starts the installed program `exe` for it.
    pub fn play_and_start(self, exe: &Path) -> bool {
        let (tell, told) = channel();
        let mut start = Command::new(exe);
        start.current_dir(exe.parent().unwrap_or(exe)).args(self.arguments());
        // Windows can take a second to start a new program (it is scanned first).
        std::thread::spawn(move || {
            let started = start.spawn().inspect_err(|e| crate::applog::line(&format!("Error: Sharecrab couldn't be started: {e}")));
            tell.send(started.map_or(Told::Gone, |child| Told::Runs(Running::Ours(child))))
        });
        self.play(told)
    }
}

/// Where a window of this place and size goes so that all of the card lies in it: moved as little as possible,
/// and not larger than `room`. (It may lie partly outside of that, as it was left there.)
fn around(card: &RECT, was: &RECT, room: &RECT) -> RECT {
    let along = |was: (i32, i32), card: (i32, i32), room: (i32, i32)| {
        let long = (was.1 - was.0).min(room.1 - room.0).max(card.1 - card.0);
        let from = was.0.max(card.1 - long).min(card.0);
        (from, from + long)
    };
    let (left, right) = along((was.left, was.right), (card.left, card.right), (room.left, room.right));
    let (top, bottom) = along((was.top, was.bottom), (card.top, card.bottom), (room.top, room.bottom));
    RECT { left, top, right, bottom }
}

/// The card, and where the app's window comes.
struct Scene {
    /// (A number, so that another thread can play it.)
    card: isize,
    start: Start,
    turn: Turn,
    /// All of the window with its unseen borders, and what is seen of it.
    window: RECT,
    seen: RECT,
    corner: f32,
}

/// How wide the line is that Windows 11 draws around this window. (Windows 10 doesn't tell, and has none above
/// a title bar of one's own.)
fn line_of(hwnd: HWND) -> Option<i32> {
    use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_VISIBLE_FRAME_BORDER_THICKNESS};
    let mut line = 0;
    let told = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_VISIBLE_FRAME_BORDER_THICKNESS as u32, &raw mut line as _, 4) };
    (told == 0).then_some(line)
}

fn size(r: &RECT) -> (i32, i32) {
    (r.right - r.left, r.bottom - r.top)
}

impl Scene {
    /// With whether the app's window fills the screen.
    unsafe fn new(card: HWND, c: Turned, room: (f32, f32), was: Option<&[f32]>) -> Option<(Scene, bool)> {
        let dpi = GetDpiForWindow(card).max(96);
        let k = dpi as f32 / 96.0;
        let mut on: RECT = std::mem::zeroed();
        let mut screen: MONITORINFO = std::mem::zeroed();
        screen.cbSize = size_of::<MONITORINFO>() as u32;
        let on_screen = MonitorFromWindow(card, MONITOR_DEFAULTTONEAREST);
        if GetWindowRect(card, &mut on) == 0 || GetMonitorInfoW(on_screen, &mut screen) == 0 {
            return None;
        }
        let mut all = RECT { left: 0, top: 0, right: (room.0 * k).round() as i32, bottom: (room.1 * k).round() as i32 };
        if AdjustWindowRectExForDpi(&mut all, WS_OVERLAPPEDWINDOW, 0, 0, dpi) == 0 {
            return None;
        }
        // Sharecrab draws its title bar inside the window: above it is only Windows' thin line.
        let line = line_of(card);
        all.top = -line.unwrap_or(0);
        // (Of its borders at the sides and below, only that line is seen.)
        let border = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) - line.unwrap_or(1);
        let ((w, h), (x, y), work) = (size(&all), ((on.left + on.right) / 2, (on.top + on.bottom) / 2), screen.rcWork);
        // Where it was, if that is on the card's screen. Else in the middle over the card, and on the screen.
        let (was, full) = was.and_then(crate::native::placed).filter(|(was, _)| MonitorFromRect(was, MONITOR_DEFAULTTONULL) == on_screen).unwrap_or_else(|| {
            let (left, top) = ((x - w / 2).min(work.right - w).max(work.left), (y - h / 2).min(work.bottom - h).max(work.top));
            (RECT { left, top, right: left + w, bottom: top + h }, false)
        });
        let holds = RECT { left: on.left - border, top: on.top, right: on.right + border, bottom: on.bottom + border };
        // (Beside others, its unseen borders are outside of the screen.)
        let room = RECT { left: work.left - border, top: work.top, right: work.right + border, bottom: work.bottom + border };
        let window = if full { was } else { around(&holds, &was, &room) };
        let seen = if full { work } else { RECT { left: window.left + border, top: window.top, right: window.right - border, bottom: window.bottom - border } };
        let middle = ((seen.left + seen.right) as f32 / 2.0, (seen.top + seen.bottom) as f32 / 2.0);
        // (The card shows the C's picture on whole pixels. A small screen has a smaller card.)
        let side = (c.half * 2.0 * c.scale).round();
        let place = |from: i32, at: f32, middle: f32| from as f32 + ((at - c.half) * c.scale).round() + side / 2.0 - middle;
        let start = Start {
            at: (place(on.left, c.at.0, middle.0), place(on.top, c.at.1, middle.1)),
            half: side / 2.0,
            frame: c.turn.at,
            alone: false,
            card: [on.left as f32 - middle.0, on.top as f32 - middle.1, on.right as f32 - middle.0, on.bottom as f32 - middle.1],
        };
        let corner = if full || crate::sys::pc::windows_build() < 22000 { 0.0 } else { CORNER * k };
        Some((Scene { card: card as isize, start, turn: c.turn, window, seen, corner }, full))
    }

    fn play(mut self, under: &Under, app: Receiver<Told>) -> Result<bool> {
        let mut app = Starting { told: app, running: None, gone: false };
        let mut cover = Cover::new(&self.seen)?;
        let mut turning = Turning::new();
        SKIPPED.store(false, Ordering::Relaxed);
        let mut first = |start: &Start| {
            cover.brush.turn(&turning.picture(start.picture(0.0), start.pixels()))?;
            cover.draw(&pose(cover.size, self.corner, start, 0.0, None))
        };
        // The graphics card needs a moment for its very first picture, and the C on the card turns on
        // meanwhile: nobody sees that one.
        first(&self.start)?;
        // The first one to be seen is the one that the card shows now.
        let began = Instant::now();
        self.start.frame = (self.start.frame + (began - self.turn.then).as_secs_f32() * 60.0).floor();
        first(&self.start)?;
        if self.left(&cover, &app) {
            return Ok(false);
        }
        cover.show();
        let mut there = None;
        let shown = self.show(began, &mut cover, &mut turning, under, &mut app, &mut there);
        // Whatever went wrong on the way: a Sharecrab that is there goes on, any other is given up.
        if there.is_some() {
            // (Also when it came while the shutter opened on the card.)
            unsafe { ShowWindowAsync(self.card as HWND, SW_HIDE) };
            app.stays();
        } else {
            drop(app);
        }
        // (Only the program in use may hand that on.)
        if unsafe { GetForegroundWindow() } == cover.hwnd {
            unsafe { SetForegroundWindow(there.unwrap_or(self.card) as HWND) };
        }
        match shown {
            Err(e) if there.is_none() => Err(e),
            _ => Ok(there.is_some()),
        }
    }

    /// Draws it until it's over. `began`: when its first picture was right. `there`: Sharecrab's window, once
    /// it's drawn.
    fn show(&self, began: Instant, cover: &mut Cover, turning: &mut Turning, under: &Under, app: &mut Starting, there: &mut Option<isize>) -> Result<()> {
        let start = &self.start;
        let closes = start.closes();
        let mut told = false;
        let mut opens = None;
        loop {
            cover.hear();
            app.hear();
            let t = began.elapsed().as_secs_f32();
            if !told && (t >= closes || SKIPPED.load(Ordering::Relaxed)) {
                told = true;
                crate::updates::only_setup(&under.closed());
            }
            if there.is_none() && crate::updates::held(&under.name()) {
                *there = app.pid().and_then(install::main_window_of);
            }
            let skipped = there.is_some() && SKIPPED.load(Ordering::Relaxed);
            if opens.is_none() && (t >= closes || skipped) {
                if app.ended() {
                    *there = None;
                }
                if let Some(window) = *there {
                    unsafe {
                        // (Brought to the front meanwhile, it would leave the keyboard to any other program.)
                        if GetForegroundWindow() == self.card as HWND {
                            SetForegroundWindow(cover.hwnd);
                        }
                        ShowWindowAsync(self.card as HWND, SW_HIDE);
                    }
                    if let Some(r) = crate::capture::window_rect(window as HWND) {
                        cover.fit(&RECT { left: r.x, top: r.y, right: r.x + r.w, bottom: r.y + r.h })?;
                    }
                    opens = Some(t);
                } else if began.elapsed() > PATIENCE || app.gone {
                    // It opens on the card.
                    opens = Some(t);
                }
            }
            if (skipped && there.is_some()) || is_over(t, opens) || self.left(cover, app) {
                return Ok(());
            }
            if start.loads(t) {
                cover.brush.turn(&turning.picture(start.picture(t), start.pixels()))?;
            }
            cover.draw(&pose(cover.size, self.corner, start, t, opens))?;
        }
    }

    /// Another program is in use by now: it must not lie under the shutter.
    fn left(&self, cover: &Cover, app: &Starting) -> bool {
        let front = unsafe { GetForegroundWindow() };
        let mut of = 0;
        unsafe { GetWindowThreadProcessId(front, &mut of) };
        // (No process: a window that is just closing, or none at all.)
        of != 0 && front != cover.hwnd && front != self.card as HWND && app.pid() != Some(of)
    }
}

/// What the shutter is told about the Sharecrab that it opens on.
pub enum Told {
    Runs(Running),
    /// It ended, or didn't start at all.
    Gone,
}

/// Sharecrab's process.
pub enum Running {
    /// It ends with this, unless `Starting::stays` was called: it must not come up over the card later.
    Ours(Child),
    /// An update watches this one, and ends it if it doesn't work.
    Watched(u32),
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Running::Ours(child) = self {
            let _ = child.kill();
        }
    }
}

/// Sharecrab on its way.
struct Starting {
    told: Receiver<Told>,
    running: Option<Running>,
    gone: bool,
}

impl Starting {
    fn hear(&mut self) {
        while let Ok(told) = self.told.try_recv() {
            match told {
                Told::Runs(running) => self.running = Some(running),
                Told::Gone => self.gone = true,
            }
        }
    }

    fn ended(&mut self) -> bool {
        if let Some(Running::Ours(child)) = &mut self.running {
            self.gone |= child.try_wait().is_ok_and(|ended| ended.is_some());
        }
        self.gone
    }

    fn pid(&self) -> Option<u32> {
        Some(match self.running.as_ref()? {
            Running::Ours(child) => child.id(),
            Running::Watched(pid) => *pid,
        })
    }

    /// It goes on without the setup.
    fn stays(mut self) {
        std::mem::forget(self.running.take());
    }
}

/// Draws the shutter with a graphics device of its own.
struct Brush {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    told: ID3D11Buffer,
}

/// A picture of this size to draw on, without a window.
fn drawn_on((w, h): (u32, u32)) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_R8G8B8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32, ..Default::default() }
}

fn none() -> windows::core::Error {
    E_FAIL.into()
}

impl Brush {
    fn new() -> Result<Brush> {
        let (device, ctx) = crate::rec_native::graphics().ok_or_else(none)?;
        let [whole_code, blades_code] = code()?;
        let (mut whole, mut blades, mut told, mut smooth) = (None, None, None, None);
        unsafe {
            device.CreateVertexShader(whole_code, None, Some(&mut whole))?;
            device.CreatePixelShader(blades_code, None, Some(&mut blades))?;
            device.CreateBuffer(&D3D11_BUFFER_DESC { ByteWidth: size_of::<Pose>() as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() }, None, Some(&mut told))?;
            let edge = D3D11_TEXTURE_ADDRESS_CLAMP;
            device.CreateSamplerState(&D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR, AddressU: edge, AddressV: edge, AddressW: edge, MaxLOD: f32::MAX, ..Default::default() }, Some(&mut smooth))?;
            let told = told.ok_or_else(none)?;
            ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.VSSetShader(&whole.ok_or_else(none)?, None);
            ctx.PSSetShader(&blades.ok_or_else(none)?, None);
            ctx.PSSetConstantBuffers(0, Some(&[Some(told.clone())]));
            ctx.PSSetSamplers(0, Some(&[smooth]));
            Ok(Brush { device, ctx, told })
        }
    }

    /// The loading animation's picture from now on.
    fn turn(&self, picture: &image::RgbaImage) -> Result<()> {
        let desc = D3D11_TEXTURE2D_DESC { Width: picture.width(), Height: picture.height(), MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_R8G8B8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_IMMUTABLE, BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, ..Default::default() };
        let from = D3D11_SUBRESOURCE_DATA { pSysMem: picture.as_ptr().cast(), SysMemPitch: picture.width() * 4, SysMemSlicePitch: 0 };
        let (mut texture, mut view) = (None, None);
        unsafe {
            self.device.CreateTexture2D(&desc, Some(&from), Some(&mut texture))?;
            self.device.CreateShaderResourceView(&texture.ok_or_else(none)?, None, Some(&mut view))?;
            self.ctx.PSSetShaderResources(0, Some(&[view]));
        }
        Ok(())
    }

    /// A picture that nobody sees: the graphics driver makes the shaders ready for its first one.
    fn try_out(&self) -> Result<()> {
        let small = (64, 64);
        let mut to = None;
        unsafe { self.device.CreateTexture2D(&drawn_on(small), None, Some(&mut to))? };
        self.turn(&Turning::new().picture(0, small.0))?;
        let start = Start { at: (0.0, 0.0), half: 32.0, frame: 0.0, card: [-32.0, -32.0, 32.0, 32.0], alone: false };
        self.draw(&to.ok_or_else(none)?, small, &pose(small, 0.0, &start, 0.0, None))?;
        unsafe { self.ctx.Flush() };
        Ok(())
    }

    /// (The shader writes each pixel, so what was there before doesn't matter.)
    fn draw(&self, on: &ID3D11Texture2D, (w, h): (u32, u32), pose: &Pose) -> Result<()> {
        let mut to = None;
        unsafe {
            self.device.CreateRenderTargetView(on, None, Some(&mut to))?;
            self.ctx.UpdateSubresource(&self.told, 0, None, bytes(pose).as_ptr().cast(), 0, 0);
            self.ctx.OMSetRenderTargets(Some(&[to]), None);
            self.ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: w as f32, Height: h as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
            self.ctx.Draw(3, 0);
            self.ctx.OMSetRenderTargets(None, None);
        }
        Ok(())
    }
}

/// The window that the shutter is drawn in, for the thread that made it.
struct Cover {
    hwnd: HWND,
    size: (u32, u32),
    brush: Brush,
    layer: IDXGISwapChain1,
    /// Kept: with them, the layer goes.
    _shown: (IDCompositionDevice, IDCompositionTarget, IDCompositionVisual),
}

impl Cover {
    fn new(at: &RECT) -> Result<Cover> {
        let ready = READY.lock().ok().and_then(|mut ready| ready.take());
        let brush = ready.map_or_else(Brush::new, Ok)?;
        // (Without a graphics card, the processor would take too long for each picture.)
        let card = unsafe { brush.device.cast::<IDXGIDevice>()?.GetAdapter()?.cast::<IDXGIAdapter1>()?.GetDesc1()? };
        if card.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            return Err(windows::core::Error::new(E_FAIL, "there is no graphics card"));
        }
        let (w, h) = size(at);
        let size = (w.max(1) as u32, h.max(1) as u32);
        unsafe {
            let dxgi: IDXGIDevice = brush.device.cast()?;
            let layer = dxgi.GetAdapter()?.GetParent::<IDXGIFactory2>()?.CreateSwapChainForComposition(
                &brush.device,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: size.0,
                    Height: size.1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    Scaling: DXGI_SCALING_STRETCH,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                    AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                    ..Default::default()
                },
                None,
            )?;
            // (The window comes last: whatever fails before it leaves none behind.)
            let hwnd = Cover::window(at);
            if hwnd.is_null() {
                return Err(none());
            }
            let shown = Cover::lay(&dxgi, &layer, hwnd).inspect_err(|_| _ = DestroyWindow(hwnd))?;
            Ok(Cover { hwnd, size, brush, layer, _shown: shown })
        }
    }

    unsafe fn window(at: &RECT) -> HWND {
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (class, title) = (wide("SharecrabShutter"), wide(crate::APP_NAME));
        let kind = WNDCLASSW { lpfnWndProc: Some(heard), hInstance: GetModuleHandleW(null()), lpszClassName: class.as_ptr(), hCursor: LoadCursorW(null_mut(), IDC_ARROW), ..std::mem::zeroed() };
        RegisterClassW(&kind); // fails harmlessly when already registered
        let (w, h) = size(at);
        CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP, class.as_ptr(), title.as_ptr(), WS_POPUP, at.left, at.top, w, h, null_mut(), null_mut(), GetModuleHandleW(null()), null())
    }

    unsafe fn lay(dxgi: &IDXGIDevice, layer: &IDXGISwapChain1, hwnd: HWND) -> Result<(IDCompositionDevice, IDCompositionTarget, IDCompositionVisual)> {
        let shown: IDCompositionDevice = DCompositionCreateDevice(dxgi)?;
        let target = shown.CreateTargetForHwnd(Handle(hwnd as _), true)?;
        let visual = shown.CreateVisual()?;
        visual.SetContent(layer)?;
        target.SetRoot(&visual)?;
        shown.Commit()?;
        Ok((shown, target, visual))
    }

    /// It has the keyboard from now on.
    fn show(&self) {
        unsafe {
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
        }
    }

    /// Over exactly this place on the screen.
    fn fit(&mut self, at: &RECT) -> Result<()> {
        let mut corner = POINT { x: at.left, y: at.top };
        unsafe { ScreenToClient(self.hwnd, &mut corner) };
        let (w, h) = size(at);
        let new = (w.max(1) as u32, h.max(1) as u32);
        if (corner.x, corner.y, new) == (0, 0, self.size) {
            return Ok(());
        }
        unsafe { SetWindowPos(self.hwnd, null_mut(), at.left, at.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
        if new != self.size {
            self.size = new;
            unsafe { self.layer.ResizeBuffers(0, new.0, new.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))? };
        }
        Ok(())
    }

    /// Hears the keys and clicks since the last picture.
    fn hear(&self) {
        unsafe {
            let mut m: MSG = std::mem::zeroed();
            while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&m);
            }
        }
    }

    /// Waits for the screen's next picture.
    fn draw(&self, pose: &Pose) -> Result<()> {
        unsafe {
            self.brush.draw(&self.layer.GetBuffer(0)?, self.size, pose)?;
            self.layer.Present(1, DXGI_PRESENT(0)).ok()
        }
    }
}

impl Drop for Cover {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.hwnd) };
    }
}

/// The shutter alone, without a window. It comes premultiplied, as red, green, blue and how much it covers.
/// `turning`: the loading animation's picture.
#[cfg(test)]
pub fn picture(poses: &[Pose], turning: &image::RgbaImage) -> Result<Vec<image::RgbaImage>> {
    let brush = Brush::new()?;
    brush.turn(turning)?;
    let one = |pose: &Pose| unsafe {
        let (w, h) = (pose.frame[0] as u32, pose.frame[1] as u32);
        let mut desc = drawn_on((w, h));
        let (mut to, mut copy) = (None, None);
        brush.device.CreateTexture2D(&desc, None, Some(&mut to))?;
        (desc.Usage, desc.BindFlags, desc.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
        brush.device.CreateTexture2D(&desc, None, Some(&mut copy))?;
        let (to, copy) = (to.ok_or_else(none)?, copy.ok_or_else(none)?);
        brush.draw(&to, (w, h), pose)?;
        brush.ctx.CopyResource(&copy, &to);
        let mut read = D3D11_MAPPED_SUBRESOURCE::default();
        brush.ctx.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut read))?;
        let picture = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(*read.pData.cast::<u8>().add((y * read.RowPitch + x * 4) as usize).cast::<[u8; 4]>()));
        brush.ctx.Unmap(&copy, 0);
        Ok(picture)
    };
    poses.iter().map(one).collect()
}

#[test]
fn where_it_opens_comes_through_the_arguments() {
    let under = Under { setup: 4_000_000_000, at: [-1200, 30, 1196, 799], full: true };
    let args = |last: &str| ["sharecrab", UNDER, last].map(String::from);
    assert_eq!(Under::from_arguments(&under.arguments()), Some(under));
    assert_eq!(Under::from_arguments(&args("7,1,2,3,4")), None);
    assert_eq!(Under::from_arguments(&args("")[..2]), None);
}

#[test]
fn sharecrab_shows_its_window_once_the_shutter_is_closed_or_gone() {
    let under = Under { setup: std::process::id(), at: [0; 4], full: false };
    let now = Instant::now();
    assert!(under.may_show(now) && !under.goes_on(), "no setup hides it");
    let plays = Held::new(&under.plays());
    assert!(!under.may_show(now), "it would be seen around the card");
    assert!(now.checked_sub(KEPT_BACK * 2).is_none_or(|long_ago| under.may_show(long_ago)), "the shutter hangs");
    drop(plays);
    assert!(under.may_show(now), "the shutter was given up");
    let _plays = Held::new(&under.plays());
    crate::updates::only_setup(&under.closed());
    assert!(under.may_show(now) && under.goes_on(), "it opens now");
}

#[test]
fn the_window_holds_the_card_and_moves_no_more_than_it_must() {
    let rect = |left, top, w, h| RECT { left, top, right: left + w, bottom: top + h };
    let (card, work) = (rect(700, 395, 520, 250), rect(0, 0, 1920, 1040));
    let goes = |was| {
        let r = around(&card, &was, &work);
        (r.left, r.top, r.right - r.left, r.bottom - r.top)
    };
    assert_eq!(goes(rect(300, 200, 1200, 800)), (300, 200, 1200, 800), "the card is in it");
    assert_eq!(goes(rect(0, 0, 900, 600)), (320, 45, 900, 600), "too far left and up");
    assert_eq!(goes(rect(1000, 500, 900, 500)), (700, 395, 900, 500), "too far right and down");
    assert_eq!(goes(rect(100, 100, 3000, 2000)), (100, 100, 1920, 1040), "larger than the screen");
    assert_eq!(goes(rect(-400, 300, 1700, 900)), (-400, 300, 1700, 900), "partly off the screen");
    assert_eq!(goes(rect(800, 450, 300, 200)), (700, 395, 520, 250), "smaller than the card");
}

#[test]
fn alt_alone_skips_nothing() {
    let skips = |what, key: u16| {
        SKIPPED.store(false, Ordering::Relaxed);
        unsafe { heard(null_mut(), what, key.into(), 0) };
        SKIPPED.load(Ordering::Relaxed)
    };
    assert!(!skips(WM_SYSKEYDOWN, VK_MENU) && !skips(WM_SYSKEYUP, VK_MENU));
    assert!(skips(WM_KEYDOWN, u16::from(b' ')) && skips(WM_LBUTTONDOWN, 0));
}
