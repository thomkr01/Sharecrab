//! Draws the glass (glass.wgsl) under what GPUI draws in a window, with the same graphics device.

use super::Shared;
use crate::glass::canvas::{Brush, Canvas, Step, Told};
use crate::glass::Look;
use gpui_platform_linux::gpui_renderer_wgpu::{wgpu, Underlay, UnderlayFrame, WgpuRenderer};
use sharecrab_linux::behind::Behind;
use std::cell::{Cell, RefCell};
use std::convert::Infallible;
use std::num::NonZeroU64;
use std::sync::Arc;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
/// The most steps between two hand-overs to the graphics card: two blurs, halved five times and back,
/// what comes before and after them, and one to lay the glass into the window.
const STEPS: u32 = 24;

pub struct Sheet {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// A graphics device with the glass's shaders.
struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    code: wgpu::ShaderModule,
    group: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    /// In the order of `Step`.
    steps: [wgpu::RenderPipeline; 4],
    smooth: wgpu::Sampler,
    /// What each step is told, one after the other, and how far apart that lies.
    told: wgpu::Buffer,
    apart: u32,
    used: Cell<u32>,
    /// The steps that the graphics card doesn't have yet.
    work: RefCell<Option<wgpu::CommandEncoder>>,
}

/// A step's shader. `format`: of what it draws on.
fn pipeline(device: &wgpu::Device, layout: &wgpu::PipelineLayout, code: &wgpu::ShaderModule, name: &str, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(name),
        layout: Some(layout),
        vertex: wgpu::VertexState { module: code, entry_point: Some("whole"), compilation_options: Default::default(), buffers: &[] },
        fragment: Some(wgpu::FragmentState { module: code, entry_point: Some(name), compilation_options: Default::default(), targets: &[Some(format.into())] }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn draw(work: &mut wgpu::CommandEncoder, pipeline: &wgpu::RenderPipeline, group: (&wgpu::BindGroup, u32), to: &wgpu::TextureView) {
    let mut pass = work.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("glass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: to, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group.0, &[group.1]);
    pass.draw(0..3, 0..1);
}

impl Gpu {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Gpu {
        let size = NonZeroU64::new(size_of::<Told>() as u64);
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None };
        let picture = wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false };
        let group = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glass"),
            entries: &[
                entry(0, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: size }),
                entry(1, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
                entry(2, picture),
                entry(3, picture),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("glass"), bind_group_layouts: &[Some(&group)], immediate_size: 0 });
        let code = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("glass"), source: wgpu::ShaderSource::Wgsl(include_str!("../../../glass/glass.wgsl").into()) });
        let apart = (size_of::<Told>() as u32).next_multiple_of(device.limits().min_uniform_buffer_offset_alignment);
        Gpu {
            steps: ["cut", "down", "up", "glass"].map(|name| pipeline(device, &layout, &code, name, FORMAT)),
            smooth: device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() }),
            told: device.create_buffer(&wgpu::BufferDescriptor { label: Some("glass"), size: (apart * STEPS).into(), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
            device: device.clone(),
            queue: queue.clone(),
            code,
            group,
            layout,
            apart,
            used: Cell::new(0),
            work: RefCell::new(None),
        }
    }

    /// A picture for a step to read, given by the CPU or drawn before; `more`: other uses.
    fn picture(&self, (width, height): (u32, u32), more: wgpu::TextureUsages) -> Sheet {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glass"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | more,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        Sheet { view: texture.create_view(&Default::default()), texture }
    }

    /// The pictures that a step reads, and what it is told.
    fn told(&self, from: &[&Sheet], told: Told) -> (wgpu::BindGroup, u32) {
        // (The last one twice where a step reads only one.)
        let [one, two] = [0, 1].map(|i| &from[i.min(from.len() - 1)].view);
        let size = NonZeroU64::new(size_of::<Told>() as u64);
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("glass"),
            layout: &self.group,
            entries: &[
                entry(0, wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.told, offset: 0, size })),
                entry(1, wgpu::BindingResource::Sampler(&self.smooth)),
                entry(2, wgpu::BindingResource::TextureView(one)),
                entry(3, wgpu::BindingResource::TextureView(two)),
            ],
        });
        let at = self.used.replace(self.used.get() + 1) * self.apart;
        // SAFETY: it holds only numbers of four bytes, without gaps between them.
        let bytes = unsafe { std::slice::from_raw_parts(&raw const told as *const u8, size_of::<Told>()) };
        self.queue.write_buffer(&self.told, at.into(), bytes);
        (group, at)
    }

    /// Give the graphics card the steps so far.
    fn hand_over(&self) {
        self.used.set(0);
        self.queue.submit(self.work.take().map(wgpu::CommandEncoder::finish));
    }
}

impl Brush for Gpu {
    type Sheet = Sheet;
    type Target = wgpu::TextureView;
    /// What goes wrong here, GPUI hears from the graphics device.
    type Error = Infallible;

    fn sheet(&self, size: (u32, u32)) -> Result<Sheet, Infallible> {
        Ok(self.picture(size, wgpu::TextureUsages::RENDER_ATTACHMENT))
    }

    fn target(sheet: &Sheet) -> &wgpu::TextureView {
        &sheet.view
    }

    fn pass(&self, step: Step, from: &[&Sheet], to: &wgpu::TextureView, _: (u32, u32), told: Told) {
        let (group, at) = self.told(from, told);
        let mut work = self.work.borrow_mut();
        let work = work.get_or_insert_with(|| self.device.create_command_encoder(&Default::default()));
        draw(work, &self.steps[step as usize], (&group, at), to);
    }
}

/// Keep a picture of what is behind: blue, green, red and how much is known.
fn keep(canvas: &mut Canvas<Gpu>, pixels: &[u8], size: (u32, u32)) {
    let b = &canvas.brush;
    if canvas.screen.as_ref().is_none_or(|s| s.1 != size) {
        canvas.screen = Some((b.picture(size, wgpu::TextureUsages::COPY_DST), size));
    }
    let Some((sheet, _)) = &canvas.screen else { return };
    let rows = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.0 * 4), rows_per_image: None };
    b.queue.write_texture(sheet.texture.as_image_copy(), pixels, rows, sheet.texture.size());
}

fn paint(canvas: &mut Canvas<Gpu>, at: (i32, i32), goes_on: bool, size: (u32, u32), look: &Look, to: &wgpu::TextureView) {
    let Ok(()) = canvas.paint(at, goes_on, size, look, to);
    canvas.brush.hand_over();
}

/// The glass of a window, under all else in it.
pub struct Under {
    shared: Arc<Shared>,
    pane: Option<Drawn>,
}

struct Drawn {
    canvas: Canvas<Gpu>,
    /// Where the window lies in the picture.
    at: (i32, i32),
    /// The finished glass, for as long as nothing changes, and what it was drawn with.
    glass: Option<(Sheet, (u32, u32), Look)>,
    /// Lays it into the window.
    lay: (wgpu::RenderPipeline, wgpu::TextureFormat),
}

impl Under {
    pub fn new(shared: Arc<Shared>) -> Under {
        Under { shared, pane: None }
    }
}

/// The window is gone, or has another glass.
impl Drop for Under {
    fn drop(&mut self) {
        if !self.shared.news().renewed {
            self.shared.stop();
        }
    }
}

impl Underlay for Under {
    fn draw(&mut self, frame: UnderlayFrame<'_>) {
        let (behind, look) = self.shared.newest();
        let Some(look) = look else {
            // Nothing to show: the window covers all of it.
            self.pane = None;
            let _ = frame.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: frame.target, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } })],
                ..Default::default()
            });
            return;
        };
        if self.pane.as_ref().is_some_and(|p| p.canvas.brush.device != *frame.device || p.lay.1 != frame.format) {
            self.pane = None;
            // The picture went with the graphics device.
            self.shared.ask_again();
        }
        let pane = self.pane.get_or_insert_with(|| {
            let gpu = Gpu::new(frame.device, frame.queue);
            Drawn { at: (0, 0), glass: None, lay: (pipeline(&gpu.device, &gpu.layout, &gpu.code, "lay", frame.format), frame.format), canvas: Canvas::new(gpu) }
        });
        let new = behind.is_some();
        if let Some(Behind { half, window }) = behind {
            if let Some(half) = half {
                keep(&mut pane.canvas, &half.pixels, half.size);
            }
            pane.at = window;
        }
        let size = (frame.size.width.0 as u32, frame.size.height.0 as u32);
        let fits = |g: &(Sheet, (u32, u32), Look)| g.1 == size;
        if new || !pane.glass.as_ref().is_some_and(|g| fits(g) && g.2 == look) {
            if !pane.glass.as_ref().is_some_and(fits) {
                // Not every desktop tells of a new size where it tells the rest.
                self.shared.resized();
            }
            let Ok(sheet) = pane.glass.take().filter(fits).map_or_else(|| pane.canvas.brush.sheet(size), |g| Ok(g.0));
            paint(&mut pane.canvas, pane.at, false, size, &look, &sheet.view);
            pane.glass = Some((sheet, size, look));
        }
        let Some((sheet, ..)) = &pane.glass else { return };
        let (group, at) = pane.canvas.brush.told(&[sheet], Told::default());
        pane.canvas.brush.used.set(0);
        draw(frame.encoder, &pane.lay.0, (&group, at), frame.target);
    }
}

/// Draws small pictures of glass, with the graphics device of a window.
pub struct Sample(Canvas<Gpu>);

impl Sample {
    /// Over this picture.
    pub fn new(window: &gpui::Window, behind: &image::RgbaImage) -> Result<Sample, String> {
        let gpu = window.with_renderer(|r| r.downcast_ref::<WgpuRenderer>().and_then(|r| r.device()).map(|(device, queue)| Gpu::new(device, queue)));
        gpu.flatten().map(|gpu| Sample::over(gpu, behind)).ok_or_else(|| "The window has no graphics device.".into())
    }

    /// With a graphics device of its own, which a program can also be when the computer has none.
    #[cfg(test)]
    pub fn alone(behind: &image::RgbaImage) -> Result<Sample, String> {
        use gpui::block_on;
        let instance = wgpu::Instance::default();
        let adapter = block_on(instance.request_adapter(&Default::default())).map_err(|e| e.to_string())?;
        let (device, queue) = block_on(adapter.request_device(&Default::default())).map_err(|e| e.to_string())?;
        Ok(Sample::over(Gpu::new(&device, &queue), behind))
    }

    fn over(gpu: Gpu, behind: &image::RgbaImage) -> Sample {
        let mut canvas = Canvas::new(gpu);
        let bgra: Vec<u8> = behind.pixels().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        // All of it first, then half: as a screen.
        let (w, h) = behind.dimensions();
        let half = (w.div_ceil(2), h.div_ceil(2));
        keep(&mut canvas, &bgra, (w, h));
        let Ok(screen) = canvas.brush.sheet(half);
        if let Some((whole, _)) = canvas.screen.replace((screen, half)) {
            let to = &canvas.screen.as_ref().unwrap_or_else(|| unreachable!()).0;
            canvas.brush.pass(Step::Cut, &[&whole], &to.view, half, Told::halves((w, h)));
            canvas.brush.hand_over();
        }
        Sample(canvas)
    }

    pub fn picture(&mut self, look: &Look, (w, h): (u32, u32)) -> Result<image::RgbaImage, String> {
        let to = self.0.brush.picture((w, h), wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
        paint(&mut self.0, (0, 0), true, (w, h), look, &to.view);
        let Gpu { device, queue, .. } = &self.0.brush;
        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let copy = device.create_buffer(&wgpu::BufferDescriptor { label: Some("glass"), size: u64::from(row) * u64::from(h), usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut work = device.create_command_encoder(&Default::default());
        work.copy_texture_to_buffer(to.texture.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &copy, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None } }, to.texture.size());
        queue.submit([work.finish()]);
        let (tell, told) = std::sync::mpsc::channel();
        copy.slice(..).map_async(wgpu::MapMode::Read, move |done| _ = tell.send(done));
        device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        told.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let all = copy.slice(..).get_mapped_range().map_err(|e| e.to_string())?;
        let rows = all.chunks_exact(row as usize).flat_map(|r| r[..w as usize * 4].chunks_exact(4));
        let rgba = rows.flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        image::RgbaImage::from_raw(w, h, rgba).ok_or_else(|| "a picture of another size".into())
    }
}
