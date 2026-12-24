//! The shutter from the setup's card to the app, on a first install: a see-through window of the setup that
//! lies over both. The C that turns on the card closes over it, the installed Sharecrab opens under it, and the
//! shutter opens on that. One program draws all of it, so nothing has to fit together on the screen.

use crate::icons::{Turn, Turning};
use crate::install;
use crate::shutter::{bytes, is_over, loads, pose, Pose, Start, CLOSES};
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
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_MENU;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// How long the closed shutter waits for Sharecrab. Then it opens on the card.
const PATIENCE: Duration = Duration::from_secs(10);
/// How round Windows 11 makes a window's corners, at 100 %.
const CORNER: f32 = 8.0;

/// The argument that has Sharecrab open under the setup's shutter. After it comes where.
const UNDER: &str = "--under-setup";

/// Where the window opens under the shutter of this setup (its process): left, top, width, height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Under {
    setup: u32,
    at: [i32; 4],
}

impl Under {
    pub fn from_arguments(args: &[String]) -> Option<Under> {
        let given = args.iter().skip_while(|a| *a != UNDER).nth(1)?;
        let mut numbers = given.split(',').map(str::parse::<i64>);
        let mut next = || numbers.next()?.ok();
        Some(Under { setup: next()?.try_into().ok()?, at: [next()?.try_into().ok()?, next()?.try_into().ok()?, next()?.try_into().ok()?, next()?.try_into().ok()?] })
    }

    fn argument(&self) -> String {
        let [x, y, w, h] = self.at;
        format!("{},{x},{y},{w},{h}", self.setup)
    }

    /// Held by Sharecrab once its window is drawn.
    fn name(&self) -> String {
        format!("SharecrabUnder{}", self.setup)
    }

    /// Held by the setup, for as long as it runs; and once the shutter is closed.
    fn plays(&self) -> String {
        format!("SharecrabShutter{}", self.setup)
    }

    fn closed(&self) -> String {
        format!("SharecrabShut{}", self.setup)
    }

    /// The window is larger than the card, so it would be seen before the shutter is closed.
    /// (A setup that is gone hides nothing any more.)
    pub fn may_show(&self) -> bool {
        crate::updates::held(&self.closed()) || !self.goes_on()
    }

    fn goes_on(&self) -> bool {
        crate::updates::held(&self.plays())
    }

    /// The window comes up behind the shutter, at once and without the keyboard: the setup hands that over.
    pub fn show(&self, hwnd: isize) {
        let [x, y, w, h] = self.at;
        without_opening(hwnd, true);
        // Twice: going to a screen with another scale changes its size on the way.
        for _ in 0..2 {
            unsafe { SetWindowPos(hwnd as _, HWND_TOP, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW) };
        }
    }

    /// The window is drawn: the shutter may open.
    pub fn drawn(&self, hwnd: isize) {
        without_opening(hwnd, false);
        crate::updates::only_setup(&self.name());
    }
}

/// Whether this Sharecrab is still behind the shutter of its setup.
pub fn behind() -> bool {
    Under::from_arguments(&std::env::args().collect::<Vec<_>>()).is_some_and(|under| under.goes_on())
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
        let shader = |entry, kind| crate::gpu::compile(include_str!("../../shutter/shutter.hlsl"), entry, kind);
        Ok([shader(s!("whole"), s!("vs_5_0"))?, shader(s!("shutter"), s!("ps_5_0"))?])
    });
    compiled.as_ref().map_err(|e| windows::core::Error::new(E_FAIL, e))
}

/// Makes ready what takes long, while the setup still works. (An error shows again when it plays.)
pub fn prepare() {
    let _ = code();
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

/// Plays the shutter over the setup's card, and starts the installed program `exe` under it. `room`: the
/// size inside Sharecrab's window. It takes as long as the shutter: not for a thread that draws. False:
/// Sharecrab isn't there, the card goes on.
pub fn play(card: isize, c: Turned, room: (f32, f32), exe: &Path) -> bool {
    // (Something else is in use by now: nothing may come up over it.)
    if unsafe { GetForegroundWindow() } != card as HWND {
        return false;
    }
    let scene = unsafe { Scene::new(card as HWND, c, room) };
    let played = scene.ok_or_else(|| E_FAIL.into()).and_then(|scene| scene.play(exe));
    played.unwrap_or_else(|e| {
        crate::applog::line(&format!("Error: the shutter couldn't be shown: {e}"));
        false
    })
}

/// The card, and where the app's window comes.
struct Scene {
    card: HWND,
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
    unsafe fn new(card: HWND, c: Turned, room: (f32, f32)) -> Option<Scene> {
        let dpi = GetDpiForWindow(card).max(96);
        let k = dpi as f32 / 96.0;
        let mut on: RECT = std::mem::zeroed();
        let mut screen: MONITORINFO = std::mem::zeroed();
        screen.cbSize = size_of::<MONITORINFO>() as u32;
        if GetWindowRect(card, &mut on) == 0 || GetMonitorInfoW(MonitorFromWindow(card, MONITOR_DEFAULTTONEAREST), &mut screen) == 0 {
            return None;
        }
        let mut all = RECT { left: 0, top: 0, right: (room.0 * k).round() as i32, bottom: (room.1 * k).round() as i32 };
        if AdjustWindowRectExForDpi(&mut all, WS_OVERLAPPEDWINDOW, 0, 0, dpi) == 0 {
            return None;
        }
        // Sharecrab draws its title bar inside the window: above it is only Windows' thin line.
        let line = line_of(card);
        all.top = -line.unwrap_or(0);
        // Around the card, and no larger than what the taskbar leaves free of the screen.
        let ((w, h), work) = (size(&all), screen.rcWork);
        let (w, h) = (w.min(work.right - work.left), h.min(work.bottom - work.top));
        let place = |middle: i32, long: i32, from: i32, to: i32| (middle - long / 2).min(to - long).max(from);
        let (x, y) = (place((on.left + on.right) / 2, w, work.left, work.right), place((on.top + on.bottom) / 2, h, work.top, work.bottom));
        let window = RECT { left: x, top: y, right: x + w, bottom: y + h };
        // (Of its borders at the sides and below, only that line is seen.)
        let border = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) - line.unwrap_or(1);
        let seen = RECT { left: x + border, top: y, right: x + w - border, bottom: y + h - border };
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
        let corner = if crate::sys::pc::windows_build() < 22000 { 0.0 } else { CORNER * k };
        Some(Scene { card, start, turn: c.turn, window, seen, corner })
    }

    fn play(mut self, exe: &Path) -> Result<bool> {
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
        cover.show();
        let (w, h) = size(&self.window);
        let under = Under { setup: std::process::id(), at: [self.window.left, self.window.top, w, h] };
        crate::updates::only_setup(&under.plays());
        let mut app = Starting::new(exe, &under);
        let mut there = None;
        let shown = self.show(began, &mut cover, &mut turning, &under, &mut app, &mut there);
        // Whatever went wrong on the way: a Sharecrab that is there goes on, any other is given up.
        if there.is_some() {
            app.stays();
        } else {
            drop(app);
        }
        // (Only the program in use may hand that on.)
        if unsafe { GetForegroundWindow() } == cover.hwnd {
            unsafe { SetForegroundWindow(there.map_or(self.card, |window| window as HWND)) };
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
        let mut told = false;
        let mut opens = None;
        loop {
            cover.hear();
            app.hear();
            let t = began.elapsed().as_secs_f32();
            if !told && (t >= CLOSES || SKIPPED.load(Ordering::Relaxed)) {
                told = true;
                crate::updates::only_setup(&under.closed());
            }
            if there.is_none() && crate::updates::held(&under.name()) {
                *there = app.pid().and_then(install::main_window_of);
            }
            let skipped = there.is_some() && SKIPPED.load(Ordering::Relaxed);
            if opens.is_none() && (t >= CLOSES || skipped) {
                if app.ended() {
                    *there = None;
                }
                if let Some(window) = *there {
                    unsafe {
                        // (Brought to the front meanwhile, it would leave the keyboard to any other program.)
                        if GetForegroundWindow() == self.card {
                            SetForegroundWindow(cover.hwnd);
                        }
                        ShowWindowAsync(self.card, SW_HIDE);
                    }
                    if let Some(r) = crate::capture::window_rect_raw(window as HWND) {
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
            if loads(t) {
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
        of != 0 && front != cover.hwnd && front != self.card && app.pid() != Some(of)
    }
}

/// Sharecrab on its way. Windows can take a second to start a new program (it is scanned first), so a
/// thread of its own waits for that.
struct Starting {
    told: Receiver<std::io::Result<Running>>,
    running: Option<Running>,
    /// It ended, or didn't start at all.
    gone: bool,
}

/// It ends with this, unless `Starting::stays` was called: it must not come up over the card later.
struct Running(Option<Child>);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
        }
    }
}

impl Starting {
    fn new(exe: &Path, under: &Under) -> Starting {
        let (tell, told) = channel();
        let mut start = Command::new(exe);
        start.current_dir(exe.parent().unwrap_or(exe)).args([UNDER, &under.argument()]);
        std::thread::spawn(move || tell.send(start.spawn().map(|child| Running(Some(child)))));
        Starting { told, running: None, gone: false }
    }

    fn hear(&mut self) {
        match self.told.try_recv() {
            Ok(Ok(running)) => self.running = Some(running),
            Ok(Err(e)) => {
                crate::applog::line(&format!("Error: Sharecrab couldn't be started: {e}"));
                self.gone = true;
            }
            Err(_) => {}
        }
    }

    fn ended(&mut self) -> bool {
        let child = self.running.as_mut().and_then(|r| r.0.as_mut());
        self.gone |= child.is_some_and(|child| child.try_wait().is_ok_and(|ended| ended.is_some()));
        self.gone
    }

    fn pid(&self) -> Option<u32> {
        self.running.as_ref()?.0.as_ref().map(Child::id)
    }

    /// It goes on without the setup.
    fn stays(mut self) {
        if let Some(running) = &mut self.running {
            running.0 = None;
        }
    }
}

/// Draws the shutter with a graphics device of its own.
struct Brush {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    told: ID3D11Buffer,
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
        let brush = Brush::new()?;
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
        let mut desc = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_R8G8B8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32, ..Default::default() };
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
    let under = Under { setup: 4_000_000_000, at: [-1200, 30, 1196, 799] };
    let args = |last: &str| ["sharecrab", UNDER, last].map(String::from);
    assert_eq!(Under::from_arguments(&args(&under.argument())), Some(under));
    assert_eq!(Under::from_arguments(&args("7,1,2,3")), None);
    assert_eq!(Under::from_arguments(&args("")[..2]), None);
}

#[test]
fn sharecrab_shows_its_window_once_the_shutter_is_closed_or_gone() {
    let under = Under { setup: std::process::id(), at: [0; 4] };
    assert!(under.may_show() && !under.goes_on(), "no setup hides it");
    crate::updates::only_setup(&under.plays());
    assert!(!under.may_show(), "it would be seen around the card");
    crate::updates::only_setup(&under.closed());
    assert!(under.may_show() && under.goes_on(), "it opens now");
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
