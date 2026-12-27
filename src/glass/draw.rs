//! Draws the glass: what is behind the window made soft, then the panes (glass.hlsl), into a layer
//! that lies between the desktop and what GPUI draws.

use super::canvas::{Brush, Canvas, Step, Told};
use super::Look;
use std::sync::OnceLock;
use windows::core::{s, Interface, Result};
use windows::Win32::Foundation::{E_FAIL, HANDLE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

struct Sheet {
    texture: ID3D11Texture2D,
    read: ID3D11ShaderResourceView,
    write: ID3D11RenderTargetView,
}

/// A graphics device with the glass's shaders.
struct Device {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    whole: ID3D11VertexShader,
    /// In the order of `Step`.
    shaders: [ID3D11PixelShader; 4],
    told: ID3D11Buffer,
    smooth: ID3D11SamplerState,
}

/// The glass of a window.
pub struct Drawing {
    canvas: Canvas<Device>,
    layer: IDXGISwapChain1,
    room: (u32, u32),
    /// Kept: with them, the layer goes.
    _shown: (IDCompositionDevice, IDCompositionTarget, IDCompositionVisual),
}

/// Draws small pictures of glass, to choose from.
pub struct Sample(Canvas<Device>);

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

impl Device {
    fn new() -> Result<Device> {
        let (device, ctx) = crate::os::card::device(None, false).ok_or_else(none)?;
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
            Ok(Device { device, ctx, whole: whole.ok_or_else(none)?, shaders: shaders.try_into().map_err(|_| none())?, told: told.ok_or_else(none)?, smooth: smooth.ok_or_else(none)? })
        }
    }

    fn view(&self, texture: ID3D11Texture2D) -> Result<Sheet> {
        let (mut read, mut write) = (None, None);
        unsafe {
            self.device.CreateShaderResourceView(&texture, None, Some(&mut read))?;
            self.device.CreateRenderTargetView(&texture, None, Some(&mut write))?;
        }
        read.zip(write).map(|(read, write)| Sheet { texture, read, write }).ok_or_else(|| E_FAIL.into())
    }

    /// Draw a step from pictures that can only be read.
    fn draw(&self, step: Step, from: &[&ID3D11ShaderResourceView], to: &ID3D11RenderTargetView, size: (u32, u32), told: Told) {
        let c = &self.ctx;
        unsafe {
            c.PSSetShaderResources(0, Some(&[None, None]));
            c.UpdateSubresource(&self.told, 0, None, &told as *const Told as _, 0, 0);
            c.OMSetRenderTargets(Some(&[Some(to.clone())]), None);
            c.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.whole, None);
            c.PSSetShader(&self.shaders[step as usize], None);
            c.PSSetSamplers(0, Some(&[Some(self.smooth.clone())]));
            c.PSSetConstantBuffers(0, Some(&[Some(self.told.clone())]));
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: size.0 as f32, Height: size.1 as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
            c.PSSetShaderResources(0, Some(&from.iter().map(|f| Some((*f).clone())).collect::<Vec<_>>()));
            c.Draw(3, 0);
        }
    }
}

impl Brush for Device {
    type Sheet = Sheet;
    type Target = ID3D11RenderTargetView;
    type Error = windows::core::Error;

    fn sheet(&self, size: (u32, u32)) -> Result<Sheet> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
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
        self.view(texture.ok_or(E_FAIL)?)
    }

    fn target(sheet: &Sheet) -> &ID3D11RenderTargetView {
        &sheet.write
    }

    fn pass(&self, step: Step, from: &[&Sheet], to: &ID3D11RenderTargetView, size: (u32, u32), told: Told) {
        self.draw(step, &from.iter().map(|f| &f.read).collect::<Vec<_>>(), to, size, told);
    }
}

/// Keep a new picture of the screen, at half the size.
fn keep(canvas: &mut Canvas<Device>, picture: &ID3D11Texture2D) -> Result<()> {
    let mut d = D3D11_TEXTURE2D_DESC::default();
    unsafe { picture.GetDesc(&mut d) };
    let half = (d.Width.div_ceil(2), d.Height.div_ceil(2));
    if canvas.screen.as_ref().is_none_or(|s| s.1 != half) {
        canvas.screen = Some((canvas.brush.sheet(half)?, half));
    }
    let mut read = None;
    unsafe { canvas.brush.device.CreateShaderResourceView(picture, None, Some(&mut read))? };
    let (Some(read), Some((screen, _))) = (read, &canvas.screen) else { return Err(none()) };
    canvas.brush.draw(Step::Cut, &[&read], &screen.write, half, Told::halves((d.Width, d.Height)));
    Ok(())
}

impl Drawing {
    pub fn new(hwnd: HWND, size: (u32, u32)) -> Result<Drawing> {
        let brush = Device::new()?;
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
            Ok(Drawing { canvas: Canvas::new(brush), layer, room, _shown: (shown, target, visual) })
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
        keep(&mut self.canvas, picture)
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
            self.canvas.brush.ctx.OMSetRenderTargets(None, None);
            self.layer.Present(0, DXGI_PRESENT(0)).ok()?;
            self._shown.0.Commit()
        }
    }
}

impl Sample {
    /// Over this picture.
    pub fn new(behind: &image::RgbaImage) -> Result<Sample> {
        let mut canvas = Canvas::new(Device::new()?);
        let sheet = canvas.brush.sheet(behind.dimensions())?;
        let bgra: Vec<u8> = behind.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        unsafe { canvas.brush.ctx.UpdateSubresource(&sheet.texture, 0, None, bgra.as_ptr() as _, behind.width() * 4, 0) };
        keep(&mut canvas, &sheet.texture)?;
        Ok(Sample(canvas))
    }

    pub fn picture(&mut self, look: &Look, size: (u32, u32)) -> Result<image::RgbaImage> {
        let to = self.0.brush.sheet(size)?;
        self.0.paint((0, 0), true, size, look, &to.write)?;
        let b = &self.0.brush;
        unsafe { b.ctx.OMSetRenderTargets(None, None) };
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
