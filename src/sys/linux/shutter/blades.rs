//! What draws the shutter over a window: the graphics part of it.

use crate::icons::Turning;
use crate::shutter::{bytes, Pose};
use gpui_platform_linux::gpui_renderer_wgpu::{wgpu, Overlay, UnderlayFrame};
use std::cell::Cell;
use std::num::NonZeroU64;
use std::rc::Rc;

/// What is drawn next.
#[derive(Clone, Copy)]
pub struct Drawn {
    pub pose: Pose,
    /// The loading animation's picture, and how many pixels wide.
    pub picture: Option<(usize, u32)>,
}

/// Draws over a window what it's told. (It makes ready what takes long at the first picture, whatever is told.)
pub struct Blades {
    told: Rc<Cell<Option<Drawn>>>,
    turning: Turning,
    gpu: Option<Gpu>,
}

impl Blades {
    pub fn new(told: Rc<Cell<Option<Drawn>>>) -> Blades {
        Blades { told, turning: Turning::new(), gpu: None }
    }
}

impl Overlay for Blades {
    fn draw(&mut self, frame: UnderlayFrame<'_>) {
        if self.gpu.as_ref().is_some_and(|d| d.device != *frame.device || d.format != frame.format) {
            self.gpu = None;
        }
        // (With all numbers at zero, the shader draws nothing.)
        let first = self.gpu.is_none().then(|| Drawn { pose: Pose::default(), picture: None });
        let gpu = self.gpu.get_or_insert_with(|| Gpu::new(frame.device, frame.format));
        let Some(now) = self.told.get().or(first) else { return };
        if let Some((n, side)) = now.picture {
            gpu.turn(frame.queue, &self.turning.picture(n, side));
        }
        gpu.draw(frame.queue, frame.encoder, frame.target, wgpu::LoadOp::Load, &now.pose);
    }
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
        let code = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("shutter"), source: wgpu::ShaderSource::Wgsl(include_str!("../../../shutter/shutter.wgsl").into()) });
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
