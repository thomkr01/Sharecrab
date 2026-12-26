//! The shutter in the app's own window, when it opens first after an installation or an update: the C turns
//! on the setup's card, closes over it and opens on the app. (There is no setup here, and no desktop lets a
//! program place one window over another.)

use crate::icons::Turning;
use crate::shutter::{bytes, is_over, pose, Pose, Start};
use gpui::{div, prelude::*, AnyElement, AnyWindowHandle, App, Window};
use gpui_platform_linux::gpui_renderer_wgpu::{wgpu, Overlay, UnderlayFrame, WgpuRenderer};
use std::cell::{Cell, RefCell};
use std::num::NonZeroU64;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The next main window opens with it.
static WANTED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static PLAYS: RefCell<Option<(AnyWindowHandle, Rc<Clock>)>> = const { RefCell::new(None) };
}

#[derive(Default)]
struct Clock {
    /// When the window showed it first.
    began: Cell<Option<Instant>>,
    skipped: Cell<bool>,
    /// The window was drawn anew when it opened.
    opened: Cell<bool>,
    /// The window's scale. (Wayland tells it only after the window was made.)
    scale: Cell<f32>,
}

impl Clock {
    /// Seconds as `pose` counts them.
    fn now(&self) -> f32 {
        -TURNS + self.began.get().map_or(0.0, |began| began.elapsed().as_secs_f32())
    }

    /// It's closed by then, and opens.
    fn opens(&self) -> bool {
        self.now() >= first((0, 0), 1.0).closes()
    }

    fn is_over(&self) -> bool {
        self.skipped.get() || is_over(self.now(), Some(first((0, 0), 1.0).closes()))
    }
}

/// How long the C only turns, and at which of its pictures the shutter takes over: it begins where the C
/// swings back before its turn, and ends where it is fastest.
const TURNS: f32 = 0.7;
const TAKEN: f32 = 66.0;
/// Half the width of the turning C's picture, at 100 %.
const HALF: f32 = 60.0;

/// Sharecrab starts: its next window opens through the shutter when Sharecrab is new here, was installed
/// over another, or was updated. `opens`: with a window (an update in the tray never shows the shutter).
pub fn first_start(opens: bool, after_update: bool) {
    let new = !crate::settings::data_dir().exists();
    let mut s = crate::settings::Settings::load();
    // (Not when the version from before is back.)
    let updated = after_update && s.update_installed.is_some();
    let installed = std::mem::take(&mut s.shutter_next);
    if installed {
        s.save();
    }
    if comes(opens, new || updated, installed) {
        WANTED.store(crate::sys::pc::moves(), Ordering::Relaxed);
    }
}

/// (Installed while it didn't run, it may start in the tray: the shutter then waits for its first window.)
fn comes(opens: bool, new_or_updated: bool, installed: bool) -> bool {
    installed || opens && new_or_updated
}

#[test]
fn an_update_in_the_tray_never_shows_the_shutter() {
    assert!(comes(true, true, false), "new, or updated by hand");
    assert!(comes(true, false, true) && comes(false, false, true), "installed over another");
    assert!(!comes(false, true, false), "updated in the tray");
    assert!(!comes(true, false, false), "any other start");
}

/// The main window was made: the shutter is over it from its first picture on, if it's wanted.
/// `after`: called when it's gone, or at the first picture without it. It can be called twice.
pub fn start(window: &mut Window, cx: &App, after: fn()) {
    // (The window before can have been closed while it played.)
    PLAYS.take();
    // (Without a graphics card, the processor would take too long for each picture.)
    let quick = || window.gpu_specs().is_some_and(|card| !card.is_software_emulated);
    let clock = Rc::new(Clock::default());
    let blades = Blades { clock: clock.clone(), turning: Turning::new(), drawn: None };
    if !WANTED.swap(false, Ordering::Relaxed) || !quick() || set(window, Some(Box::new(blades))).is_none() {
        return window.on_next_frame(move |_, _| after());
    }
    clock.scale.set(window.scale_factor());
    PLAYS.set(Some((window.window_handle(), clock.clone())));
    // (A window that is closed or out of sight gets no more pictures.)
    let late = cx.background_executor().timer(Duration::from_secs(10));
    cx.spawn(async move |_| {
        late.await;
        after();
    })
    .detach();
    next(clock, window, after);
}

fn set(window: &Window, overlay: Option<Box<dyn Overlay>>) -> Option<()> {
    window.with_renderer(|r| r.downcast_mut::<WgpuRenderer>().map(|r| r.set_overlay(overlay))).flatten()
}

/// Draws the window again and again, until the shutter is gone. The app's own part of it stays as it is.
fn next(clock: Rc<Clock>, window: &mut Window, after: fn()) {
    window.on_next_frame(move |window, _| {
        if clock.is_over() {
            PLAYS.take();
            set(window, None);
            window.refresh();
            return after();
        }
        if clock.opens() && !clock.opened.replace(true) {
            window.refresh();
        }
        clock.scale.set(window.scale_factor());
        window.request_presentation();
        next(clock, window, after);
    });
}

/// What a window shows, with the shutter over it while it plays: a click or a key ends it.
pub fn over(content: AnyElement, window: &Window) -> AnyElement {
    let clock = PLAYS.with_borrow(|p| p.as_ref().filter(|(of, _)| *of == window.window_handle()).map(|(_, clock)| clock.clone()));
    let Some(clock) = clock else { return content };
    let key = clock.clone();
    let skip = move |clock: &Clock, cx: &mut App| {
        clock.skipped.set(true);
        cx.stop_propagation();
    };
    div()
        .size_full()
        .relative()
        .capture_key_down(move |_, _, cx| skip(&key, cx))
        .child(content)
        .child(div().absolute().inset_0().occlude().on_any_mouse_down(move |_, _, cx| skip(&clock, cx)))
        .into_any_element()
}

/// Whether the shutter is still over the main window.
pub fn behind() -> bool {
    PLAYS.with_borrow(Option::is_some)
}

/// Whether it still closes: nothing of the window is seen yet.
pub fn covers() -> bool {
    PLAYS.with_borrow(|p| p.as_ref().is_some_and(|(_, clock)| !clock.opens()))
}

/// For something that begins when the shutter opens: the window is drawn anew then, as it is.
pub fn wait(_: &Window) {}

struct Blades {
    clock: Rc<Clock>,
    turning: Turning,
    drawn: Option<Gpu>,
}

/// What draws it, for one graphics device.
struct Gpu {
    device: wgpu::Device,
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    told: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    smooth: wgpu::Sampler,
    /// The loading animation's picture.
    turning: wgpu::Texture,
    group: wgpu::BindGroup,
}

impl Gpu {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Gpu {
        let size = NonZeroU64::new(size_of::<Pose>() as u64);
        let part = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shutter"),
            entries: &[
                part(0, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: size }),
                part(1, wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }),
                part(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let told = device.create_buffer(&wgpu::BufferDescriptor { label: Some("shutter"), size: size_of::<Pose>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let smooth = device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let turning = Gpu::texture(device, 1);
        let group = Gpu::group(device, &layout, &told, &turning, &smooth);
        let code = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("shutter"), source: wgpu::ShaderSource::Wgsl(include_str!("../../shutter/shutter.wgsl").into()) });
        let whole = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("shutter"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let colours = wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shutter"),
            layout: Some(&whole),
            vertex: wgpu::VertexState { module: &code, entry_point: Some("whole"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState { module: &code, entry_point: Some("shutter"), compilation_options: Default::default(), targets: &[Some(colours)] }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Gpu { device: device.clone(), format, pipeline, told, layout, smooth, turning, group }
    }

    fn texture(device: &wgpu::Device, side: u32) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shutter"),
            size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    fn group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, told: &wgpu::Buffer, turning: &wgpu::Texture, smooth: &wgpu::Sampler) -> wgpu::BindGroup {
        let view = turning.create_view(&Default::default());
        let parts = [told.as_entire_binding(), wgpu::BindingResource::TextureView(&view), wgpu::BindingResource::Sampler(smooth)];
        let entries: Vec<_> = (0..).zip(parts).map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource }).collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("shutter"), layout, entries: &entries })
    }

    /// The loading animation's picture from now on.
    fn turn(&mut self, queue: &wgpu::Queue, picture: &image::RgbaImage) {
        let side = picture.width();
        if self.turning.width() != side {
            self.turning = Gpu::texture(&self.device, side);
            self.group = Gpu::group(&self.device, &self.layout, &self.told, &self.turning, &self.smooth);
        }
        queue.write_texture(self.turning.as_image_copy(), picture.as_raw(), wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 4), rows_per_image: None }, self.turning.size());
    }

    /// `load`: what is under it.
    fn draw(&self, queue: &wgpu::Queue, work: &mut wgpu::CommandEncoder, to: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>, pose: &Pose) {
        queue.write_buffer(&self.told, 0, bytes(pose));
        let mut pass = work.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shutter"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: to, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// The C in the middle of a card as large as the window. (On whole pixels, as each of its pictures is.)
fn first((w, h): (u32, u32), scale: f32) -> Start {
    let half = (HALF * scale).round();
    let [x, y] = [w, h].map(|v| (v % 2) as f32 / 2.0);
    Start { at: (x, y), half, frame: TAKEN, card: [-(w as f32) / 2.0, -(h as f32) / 2.0, w as f32 / 2.0, h as f32 / 2.0], alone: true }
}

impl Overlay for Blades {
    fn draw(&mut self, frame: UnderlayFrame<'_>) {
        if self.drawn.as_ref().is_some_and(|d| d.device != *frame.device || d.format != frame.format) {
            self.drawn = None;
        }
        let gpu = self.drawn.get_or_insert_with(|| Gpu::new(frame.device, frame.format));
        if self.clock.began.get().is_none() {
            self.clock.began.set(Some(Instant::now()));
        }
        if self.clock.is_over() {
            return;
        }
        let size = (frame.size.width.0 as u32, frame.size.height.0 as u32);
        let t = self.clock.now();
        let start = first(size, self.clock.scale.get());
        if start.loads(t) {
            gpu.turn(frame.queue, &self.turning.picture(start.picture(t), start.pixels()));
        }
        gpu.draw(frame.queue, frame.encoder, frame.target, wgpu::LoadOp::Load, &pose(size, 0.0, &start, t, Some(start.closes())));
    }
}

/// A graphics device without a window. The tests share it: the graphics library can crash when one test
/// makes or ends its own while another one uses its.
#[cfg(test)]
pub fn device() -> Result<(wgpu::Device, wgpu::Queue), String> {
    use gpui::block_on;
    static ONE: std::sync::LazyLock<Result<(wgpu::Device, wgpu::Queue), String>> = std::sync::LazyLock::new(|| {
        let adapter = block_on(wgpu::Instance::default().request_adapter(&Default::default())).map_err(|e| e.to_string())?;
        block_on(adapter.request_device(&Default::default())).map_err(|e| e.to_string())
    });
    ONE.clone()
}

/// The shutter alone, without a window, on a graphics device that a program can also be. It comes
/// premultiplied, as red, green, blue and how much it covers. `turning`: the loading animation's picture.
#[cfg(test)]
pub fn picture(poses: &[Pose], turning: &image::RgbaImage) -> Result<Vec<image::RgbaImage>, String> {
    let (device, queue) = device()?;
    let mut gpu = Gpu::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    gpu.turn(&queue, turning);
    poses.iter().map(|pose| one(&gpu, &queue, pose)).collect()
}

#[cfg(test)]
fn one(gpu: &Gpu, queue: &wgpu::Queue, pose: &Pose) -> Result<image::RgbaImage, String> {
    let (width, height) = (pose.frame[0] as u32, pose.frame[1] as u32);
    let to = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shutter"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: gpu.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let copy = gpu.device.create_buffer(&wgpu::BufferDescriptor { label: Some("shutter"), size: u64::from(row) * u64::from(height), usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    let mut work = gpu.device.create_command_encoder(&Default::default());
    gpu.draw(queue, &mut work, &to.create_view(&Default::default()), wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), pose);
    work.copy_texture_to_buffer(to.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &copy, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None } }, to.size());
    queue.submit([work.finish()]);
    let (tell, told) = std::sync::mpsc::channel();
    copy.slice(..).map_async(wgpu::MapMode::Read, move |done| _ = tell.send(done));
    gpu.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
    told.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    let all = copy.slice(..).get_mapped_range().map_err(|e| e.to_string())?;
    let rows = all.chunks_exact(row as usize).flat_map(|r| &r[..width as usize * 4]).copied().collect();
    image::RgbaImage::from_raw(width, height, rows).ok_or_else(|| "a picture of another size".into())
}
