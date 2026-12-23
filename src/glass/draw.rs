//! Draws the glass: what is behind the window made soft, then the panes (glass.hlsl), into a layer
//! that lies between the desktop and what GPUI draws.

use super::{Look, Pane, LEAST};
use std::sync::OnceLock;
use windows::core::{s, Interface, Result};
use windows::Win32::Foundation::{E_FAIL, HANDLE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

/// So much of the screen around the window is blurred with it, for its edges.
pub const AROUND: f32 = 96.0;
const PANES: usize = 4;

/// What the shaders are told (glass.hlsl: Look).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Told {
    frame: [f32; 4],
    step: [f32; 4],
    panes: [Pane; PANES],
}

impl Told {
    /// For `cut`: where the screen's picture is known.
    fn knows(area: [f32; 4]) -> Told {
        let mut told = Told::default();
        told.panes[0].area = area;
        told
    }
}

struct Sheet {
    texture: ID3D11Texture2D,
    read: ID3D11ShaderResourceView,
    write: ID3D11RenderTargetView,
    size: (u32, u32),
}

/// What depends on the window's size and the blur.
struct Fitted {
    size: (u32, u32),
    /// What lies behind at half the size, before it is made soft.
    behind: Sheet,
    soft: Soft,
    clearer: Soft,
}

/// The sheets on which a picture is made soft: halved again and again, and back.
struct Soft {
    small: Vec<Sheet>,
    back: Vec<Sheet>,
}

/// A graphics device with the glass's shaders.
struct Brush {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    whole: ID3D11VertexShader,
    /// cut, down, up, glass
    shaders: [ID3D11PixelShader; 4],
    told: ID3D11Buffer,
    smooth: ID3D11SamplerState,
}

/// What lies behind, and the glass over it.
struct Canvas {
    brush: Brush,
    /// The whole screen at half the size, without the window: it can move without a new picture.
    screen: Option<Sheet>,
    fitted: Option<Fitted>,
}

/// The glass of a window.
pub struct Drawing {
    canvas: Canvas,
    layer: IDXGISwapChain1,
    room: (u32, u32),
    /// Kept: with them, the layer goes.
    _shown: (IDCompositionDevice, IDCompositionTarget, IDCompositionVisual),
}

/// Draws small pictures of glass, to choose from.
pub struct Sample(Canvas);

/// The shaders, made once while Sharecrab runs.
fn code() -> Result<&'static [Vec<u8>; 5]> {
    static CODE: OnceLock<std::result::Result<[Vec<u8>; 5], String>> = OnceLock::new();
    let made = CODE.get_or_init(|| {
        let make = |entry, kind| crate::gpu::compile(include_str!("glass.hlsl"), entry, kind);
        Ok([make(s!("whole"), s!("vs_5_0"))?, make(s!("cut"), s!("ps_5_0"))?, make(s!("down"), s!("ps_5_0"))?, make(s!("up"), s!("ps_5_0"))?, make(s!("glass"), s!("ps_5_0"))?])
    });
    made.as_ref().map_err(|e| windows::core::Error::new(E_FAIL, e))
}

/// Room for a window: a bit more than it needs, so that sizing it seldom makes new pictures.
fn room((w, h): (u32, u32)) -> (u32, u32) {
    (w.next_multiple_of(128), h.next_multiple_of(128))
}

fn none() -> windows::core::Error {
    E_FAIL.into()
}

impl Brush {
    fn new() -> Result<Brush> {
        let (device, ctx) = crate::rec_native::graphics().ok_or_else(none)?;
        let code = code()?;
        unsafe {
            // Windows brings the pictures from its own threads.
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let mut whole = None;
            device.CreateVertexShader(&code[0], None, Some(&mut whole))?;
            let mut shaders = Vec::new();
            for c in &code[1..] {
                let mut one = None;
                device.CreatePixelShader(c, None, Some(&mut one))?;
                shaders.push(one.ok_or_else(none)?);
            }
            let (mut told, mut smooth) = (None, None);
            device.CreateBuffer(&D3D11_BUFFER_DESC { ByteWidth: size_of::<Told>() as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() }, None, Some(&mut told))?;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR, AddressU: D3D11_TEXTURE_ADDRESS_CLAMP, AddressV: D3D11_TEXTURE_ADDRESS_CLAMP, AddressW: D3D11_TEXTURE_ADDRESS_CLAMP, ComparisonFunc: D3D11_COMPARISON_NEVER, MaxLOD: f32::MAX, ..Default::default() },
                Some(&mut smooth),
            )?;
            Ok(Brush { device, ctx, whole: whole.ok_or_else(none)?, shaders: shaders.try_into().map_err(|_| none())?, told: told.ok_or_else(none)?, smooth: smooth.ok_or_else(none)? })
        }
    }

    fn view(&self, texture: ID3D11Texture2D, size: (u32, u32)) -> Result<Sheet> {
        let (mut read, mut write) = (None, None);
        unsafe {
            self.device.CreateShaderResourceView(&texture, None, Some(&mut read))?;
            self.device.CreateRenderTargetView(&texture, None, Some(&mut write))?;
        }
        read.zip(write).map(|(read, write)| Sheet { texture, read, write, size }).ok_or_else(|| E_FAIL.into())
    }

    fn sheet(&self, size: (u32, u32)) -> Result<Sheet> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0.max(1),
            Height: size.1.max(1),
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            ..Default::default()
        };
        let mut texture = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
        self.view(texture.ok_or(E_FAIL)?, (desc.Width, desc.Height))
    }

    fn pass(&self, shader: usize, from: &[&ID3D11ShaderResourceView], to: &ID3D11RenderTargetView, size: (u32, u32), told: Told) {
        let c = &self.ctx;
        unsafe {
            c.PSSetShaderResources(0, Some(&[None, None]));
            c.UpdateSubresource(&self.told, 0, None, &told as *const Told as _, 0, 0);
            c.OMSetRenderTargets(Some(&[Some(to.clone())]), None);
            c.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.whole, None);
            c.PSSetShader(&self.shaders[shader], None);
            c.PSSetSamplers(0, Some(&[Some(self.smooth.clone())]));
            c.PSSetConstantBuffers(0, Some(&[Some(self.told.clone())]));
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: size.0 as f32, Height: size.1 as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
            c.PSSetShaderResources(0, Some(&from.iter().map(|f| Some((*f).clone())).collect::<Vec<_>>()));
            c.Draw(3, 0);
        }
    }

    /// `spread`: how far apart the reads lie (1: a full step).
    fn between(&self, shader: usize, from: &Sheet, to: &Sheet, spread: f32) {
        let told = Told { frame: [to.size.0 as f32, to.size.1 as f32, 0.0, 0.0], step: [spread / from.size.0 as f32, spread / from.size.1 as f32, 0.0, 0.0], ..Default::default() };
        self.pass(shader, &[&from.read], &to.write, to.size, told);
    }
}

/// How often a picture is halved for a blur, and how far apart the reads lie: each time it is
/// halved, the blur is twice as wide, and the reads' distance does the rest.
fn halved(blur: f32) -> (usize, f32) {
    let halves = if blur > 0.0 { (blur.ceil() as usize).min(5) } else { 0 };
    (halves, (blur - halves as f32).clamp(-1.0, 0.0).exp2())
}

impl Soft {
    fn new(b: &Brush, halves: usize, part: impl Fn(usize) -> (u32, u32)) -> Result<Soft> {
        let sheets = |r: std::ops::Range<usize>| r.map(|i| b.sheet(part(i))).collect::<Result<Vec<_>>>();
        Ok(Soft { small: sheets(1..halves + 1)?, back: sheets(0..halves)? })
    }

    /// The picture made soft; with no halving, as it is.
    fn made<'a>(&'a self, b: &Brush, from: &'a Sheet, spread: f32) -> &'a Sheet {
        let mut last = from;
        for to in &self.small {
            b.between(1, last, to, spread);
            last = to;
        }
        for to in self.back.iter().rev() {
            b.between(2, last, to, spread);
            last = to;
        }
        last
    }
}

impl Canvas {
    /// Keep a new picture of the screen.
    fn keep(&mut self, picture: &ID3D11Texture2D) -> Result<()> {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        unsafe { picture.GetDesc(&mut d) };
        let half = (d.Width.div_ceil(2), d.Height.div_ceil(2));
        if self.screen.as_ref().is_none_or(|s| s.size != half) {
            self.screen = Some(self.brush.sheet(half)?);
        }
        let mut read = None;
        unsafe { self.brush.device.CreateShaderResourceView(picture, None, Some(&mut read))? };
        let (Some(read), Some(screen)) = (read, &self.screen) else { return Err(none()) };
        self.brush.pass(0, &[&read], &screen.write, half, Told { frame: [0.0, 0.0, d.Width as f32, d.Height as f32], step: [0.0, 0.0, 2.0, 0.0], ..Told::knows([f32::MIN, f32::MIN, f32::MAX, f32::MAX]) });
        Ok(())
    }

    /// The glass over the part of the screen at `x` and `y`. `goes_on`: the window is on another screen too.
    fn paint(&mut self, (x, y): (i32, i32), goes_on: bool, size: (u32, u32), look: &Look, to: &ID3D11RenderTargetView) -> Result<()> {
        let ((halves, spread), (few, near)) = (halved(look.blur.max(LEAST)), halved(look.clearer));
        let b = &self.brush;
        if self.fitted.as_ref().is_none_or(|f| f.size != size || f.soft.back.len() != halves || f.clearer.back.len() != few) {
            self.fitted = None;
            let part = |i: usize| ((size.0 + 2 * AROUND as u32).div_ceil(2 << i), (size.1 + 2 * AROUND as u32).div_ceil(2 << i));
            self.fitted = Some(Fitted { size, behind: b.sheet(part(0))?, soft: Soft::new(b, halves, part)?, clearer: Soft::new(b, few, part)? });
        }
        let (Some(screen), Some(f)) = (&self.screen, &self.fitted) else { return Ok(()) };
        // From the kept picture, which is half as large as the screen.
        let from = [(x as f32 - AROUND) / 2.0, (y as f32 - AROUND) / 2.0];
        // Beyond an edge of the screen the edge's colours go on, but where the window is on another
        // screen, nothing is known: it's plain glass there.
        let (sw, sh) = (screen.size.0 as f32, screen.size.1 as f32);
        let (right, bottom) = ((x as f32 + size.0 as f32) / 2.0, (y as f32 + size.1 as f32) / 2.0);
        // (The edges of a maximised window can lie a few pixels outside.)
        let known = [if goes_on && x < -24 { 0.0 } else { f32::MIN }, if goes_on && y < -24 { 0.0 } else { f32::MIN }, if goes_on && right > sw + 12.0 { sw } else { f32::MAX }, if goes_on && bottom > sh + 12.0 { sh } else { f32::MAX }];
        b.pass(0, &[&screen.read], &f.behind.write, f.behind.size, Told { frame: [0.0, 0.0, sw, sh], step: [from[0], from[1], 1.0, 0.0], ..Told::knows(known) });
        let (soft, clearer) = (f.soft.made(b, &f.behind, spread), f.clearer.made(b, &f.behind, near));
        let (w, h) = (size.0 as f32, size.1 as f32);
        let mut told = Told { frame: [w, h, w + 2.0 * AROUND, h + 2.0 * AROUND], step: [0.0, 0.0, AROUND, look.panes.len().min(PANES) as f32], ..Default::default() };
        for (to, p) in told.panes.iter_mut().zip(&look.panes) {
            *to = p.within(w, h);
        }
        b.pass(3, &[&soft.read, &clearer.read], to, size, told);
        unsafe { b.ctx.OMSetRenderTargets(None, None) };
        Ok(())
    }
}

impl Drawing {
    pub fn new(hwnd: HWND, size: (u32, u32)) -> Result<Drawing> {
        let brush = Brush::new()?;
        let room = room(size);
        unsafe {
            let dxgi: IDXGIDevice = brush.device.cast()?;
            let layer = dxgi.GetAdapter()?.GetParent::<IDXGIFactory2>()?.CreateSwapChainForComposition(
                &brush.device,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: room.0,
                    Height: room.1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    Scaling: DXGI_SCALING_STRETCH,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                    AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                    ..Default::default()
                },
                None,
            )?;
            // The lower of a window's two layers. GPUI has the upper one.
            let shown: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = shown.CreateTargetForHwnd(hwnd, false)?;
            let visual = shown.CreateVisual()?;
            visual.SetContent(&layer)?;
            target.SetRoot(&visual)?;
            Ok(Drawing { canvas: Canvas { brush, screen: None, fitted: None }, layer, room, _shown: (shown, target, visual) })
        }
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.canvas.brush.device
    }

    /// Whether there is a picture of the screen to draw from.
    pub fn has_screen(&self) -> bool {
        self.canvas.screen.is_some()
    }

    /// Another screen: its picture comes first.
    pub fn forget_screen(&mut self) {
        self.canvas.screen = None;
    }

    /// Have `news` set when the graphics driver goes.
    pub fn watch(&self, news: HANDLE) -> Result<()> {
        unsafe { self.device().cast::<ID3D11Device4>()?.RegisterDeviceRemovedEvent(news) }.map(|_| ())
    }

    /// Whether the graphics driver has gone: all of it has to be made anew.
    pub fn lost(&self) -> Result<()> {
        unsafe { self.device().GetDeviceRemovedReason() }
    }

    pub fn keep(&mut self, picture: &ID3D11Texture2D) -> Result<()> {
        self.canvas.keep(picture)
    }

    /// Draw the glass of a window that lies at `at` on the screen.
    pub fn draw(&mut self, at: RECT, goes_on: bool, look: &Look) -> Result<()> {
        let size = ((at.right - at.left).max(1) as u32, (at.bottom - at.top).max(1) as u32);
        // (Much too large counts too: its memory goes back.)
        if size.0 > self.room.0 || size.1 > self.room.1 || self.room.0 - size.0 > 640 || self.room.1 - size.1 > 640 {
            self.room = room(size);
            unsafe {
                self.canvas.brush.ctx.ClearState();
                self.layer.ResizeBuffers(0, self.room.0, self.room.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
            }
        }
        // (The layer can only be drawn on, not read.)
        let mut layer = None;
        unsafe { self.canvas.brush.device.CreateRenderTargetView(&self.layer.GetBuffer::<ID3D11Texture2D>(0)?, None, Some(&mut layer))? };
        self.canvas.paint((at.left, at.top), goes_on, size, look, &layer.ok_or_else(none)?)?;
        unsafe {
            self.layer.Present(0, DXGI_PRESENT(0)).ok()?;
            self._shown.0.Commit()
        }
    }
}

impl Sample {
    /// Over this picture.
    pub fn new(behind: &image::RgbaImage) -> Result<Sample> {
        let mut canvas = Canvas { brush: Brush::new()?, screen: None, fitted: None };
        let sheet = canvas.brush.sheet(behind.dimensions())?;
        let bgra: Vec<u8> = behind.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        unsafe { canvas.brush.ctx.UpdateSubresource(&sheet.texture, 0, None, bgra.as_ptr() as _, behind.width() * 4, 0) };
        canvas.keep(&sheet.texture)?;
        Ok(Sample(canvas))
    }

    pub fn picture(&mut self, look: &Look, size: (u32, u32)) -> Result<image::RgbaImage> {
        let to = self.0.brush.sheet(size)?;
        self.0.paint((0, 0), true, size, look, &to.write)?;
        let b = &self.0.brush;
        let mut px = Vec::with_capacity((size.0 * size.1 * 4) as usize);
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            to.texture.GetDesc(&mut desc);
            (desc.Usage, desc.BindFlags, desc.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            let mut copy = None;
            b.device.CreateTexture2D(&desc, None, Some(&mut copy))?;
            let copy = copy.ok_or_else(none)?;
            b.ctx.CopyResource(&copy, &to.texture);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            b.ctx.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            for y in 0..size.1 as usize {
                let row = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), size.0 as usize * 4);
                px.extend(row.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]));
            }
            b.ctx.Unmap(&copy, 0);
        }
        image::RgbaImage::from_raw(size.0, size.1, px).ok_or_else(none)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Glass;
    use super::*;

    #[test]
    fn a_pane_softens_and_tones_what_is_behind_it() {
        // Half black, half white.
        let behind = image::RgbaImage::from_fn(400, 200, |x, _| image::Rgba(if x < 200 { [0, 0, 0, 255] } else { [255; 4] }));
        let mut sample = Sample::new(&behind).unwrap();
        let mut at = |blur, cover| {
            let pane = Pane { tint: [1.0, 0.0, 0.0], cover, brightness: 0.5, saturation: 1.0, edge: 1.0, ..Default::default() };
            sample.picture(&Look { blur, panes: vec![pane], ..Default::default() }, (400, 200)).unwrap()
        };
        let near = |a: &image::Rgba<u8>, b: [i32; 3]| (0..3).all(|i| (a[i] as i32 - b[i]).abs() <= 2);
        let clear = at(1.0, 0.0);
        assert!(near(clear.get_pixel(60, 100), [0; 3]) && near(clear.get_pixel(340, 100), [128; 3]));
        // More blur: a wider way from black to white.
        let way = |p: &image::RgbaImage| (0..400).filter(|x| (6..122).contains(&p.get_pixel(*x, 100)[0])).count();
        let ways = [0.0, 1.0, 2.0, 3.0, 4.0].map(|b| way(&at(b, 0.0)));
        assert!(ways.windows(2).all(|w| w[0] < w[1]), "{ways:?}");
        assert!(near(at(1.0, 0.5).get_pixel(60, 100), [128, 0, 0]) && near(at(3.0, 1.0).get_pixel(200, 100), [255, 0, 0]));
        // A window that goes on beyond the screen: its picture up to the edge, then only the tint.
        let pane = Pane { tint: [0.0, 0.0, 1.0], cover: 0.2, brightness: 0.5, saturation: 1.0, edge: 1.0, ..Default::default() };
        let mut to = |w| sample.picture(&Look { blur: 3.0, panes: vec![pane], ..Default::default() }, (w, 200)).unwrap();
        let (ends, goes_on) = (to(400), to(700));
        assert!(near(ends.get_pixel(395, 100), [102, 102, 153]) && near(goes_on.get_pixel(300, 100), [102, 102, 153]));
        assert!(near(goes_on.get_pixel(600, 100), [0, 0, 255]) && near(goes_on.get_pixel(690, 5), [0, 0, 255]));
        // The brightness of the tint, but the colour behind: as the sums for readable text have it.
        for (c, tint) in [([255u8, 90, 30], [0.1, 0.17, 0.17]), ([20, 30, 200], [0.95, 0.97, 1.0]), ([255, 255, 255], [0.1, 0.17, 0.17]), ([10, 200, 90], [0.5, 0.1, 0.1])] {
            let mut sample = Sample::new(&image::RgbaImage::from_pixel(900, 600, image::Rgba([c[0], c[1], c[2], 255]))).unwrap();
            for even in [0.0, 0.6, 1.0] {
                let pane = Pane { tint, cover: 0.2, brightness: 0.8, saturation: 1.5, edge: 1.0, even, ..Default::default() };
                let is = sample.picture(&Look { blur: 1.0, panes: vec![pane], ..Default::default() }, (200, 100)).unwrap();
                let wanted = pane.over(c.map(|v| v as f32 / 255.0)).map(|v| (v * 255.0).round() as i32);
                assert!(near(is.get_pixel(100, 50), wanted), "{c:?} {even}: {:?}, not {wanted:?}", is.get_pixel(100, 50));
            }
            // The ready-made glasses too, on both of their panes.
            for (id, _, g) in super::super::READY {
                for dark in [true, false] {
                    let mut look = super::super::dress(&Glass { grain: 0, ..g }, &crate::icons::palette(dark, 0), 214.0, 1.0).look;
                    let is = sample.picture(&look, (900, 600)).unwrap();
                    for (pane, at) in look.panes.drain(..).zip([(560, 300), (110, 300)]) {
                        let wanted = pane.over(c.map(|v| v as f32 / 255.0)).map(|v| (v * 255.0).round() as i32);
                        assert!(near(is.get_pixel(at.0, at.1), wanted), "{id} {dark} {c:?}: {:?}, not {wanted:?}", is.get_pixel(at.0, at.1));
                    }
                }
            }
            // The grain is fine and stays small.
            let pane = Pane { tint, cover: 0.2, brightness: 0.8, saturation: 1.0, edge: 1.0, grain: 0.05, ..Default::default() };
            let is = sample.picture(&Look { blur: 1.0, panes: vec![pane], ..Default::default() }, (200, 100)).unwrap();
            let reds = || is.pixels().map(|p| p[0]);
            let far = reds().max().unwrap() - reds().min().unwrap();
            assert!((5..=14).contains(&far), "{far}");
        }
    }
}
