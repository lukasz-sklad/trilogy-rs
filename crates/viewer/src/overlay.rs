//! The menu drawn over the window: egui lays it out (text, buttons, panels), and this draws what it lays out with
//! wgpu, over the level or over a plain background. (egui's own wgpu painter is made for another version of wgpu.)

use std::collections::HashMap;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use egui::epaint::textures::{TextureFilter, TextureOptions, TextureWrapMode};
use egui::epaint::{ImageDelta, Primitive, Vertex};
use egui::{ImageData, TextureId};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Screen {
    size: [f32; 2],
    padding: [f32; 2],
}

/// A texture egui asked for (the font's glyphs, at least), ready to draw with.
struct Image {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

/// Part of a frame: triangles of one texture, cut to a rectangle of the window.
struct Draw {
    texture: TextureId,
    /// x, y, width, height in pixels.
    scissor: [u32; 4],
    indices: std::ops::Range<u32>,
    base_vertex: i32,
}

pub struct Overlay {
    ctx: egui::Context,
    /// What the mouse did since the last frame.
    events: Vec<egui::Event>,
    began: Instant,
    pipeline: wgpu::RenderPipeline,
    image_layout: wgpu::BindGroupLayout,
    screen: wgpu::Buffer,
    screen_group: wgpu::BindGroup,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    images: HashMap<TextureId, Image>,
}

impl Overlay {
    /// An overlay for views of `format` (an sRGB one).
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("overlay"),
            source: wgpu::ShaderSource::Wgsl(include_str!("overlay.wgsl").into()),
        });
        let screen_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("overlay screen"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("overlay image"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("overlay"),
            bind_group_layouts: &[Some(&screen_layout), Some(&image_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("overlay"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    // Position and texture coordinates in points, the colour as four bytes.
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4
                    ],
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let screen = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("overlay screen"),
            size: std::mem::size_of::<Screen>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let screen_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("overlay screen"),
            layout: &screen_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: screen.as_entire_binding(),
            }],
        });
        Self {
            ctx: context(),
            events: Vec::new(),
            began: Instant::now(),
            pipeline,
            image_layout,
            screen,
            screen_group,
            vertices: buffer(
                device,
                "overlay vertices",
                wgpu::BufferUsages::VERTEX,
                1 << 16,
            ),
            indices: buffer(
                device,
                "overlay indices",
                wgpu::BufferUsages::INDEX,
                1 << 16,
            ),
            images: HashMap::new(),
        }
    }

    /// Something the mouse did, for the next frame.
    pub fn push(&mut self, event: egui::Event) {
        self.events.push(event);
    }

    /// Starts afresh, for a menu opened anew: what the mouse did that no frame has taken yet, and what egui keeps of
    /// it (a button held, a scroll bar being dragged), are forgotten.
    pub fn start_afresh(&mut self) {
        self.events.clear();
        self.ctx = context();
    }

    /// Lays out one frame of `ui` and draws it into `view`, of `size` pixels, at `scale` pixels to a point: over
    /// what is there, or over `background` when given.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
        size: (u32, u32),
        scale: f32,
        background: Option<wgpu::Color>,
        ui: impl FnMut(&mut egui::Ui),
    ) {
        let points = egui::vec2(size.0 as f32, size.1 as f32) / scale;
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, points)),
            max_texture_side: Some(device.limits().max_texture_dimension_2d as usize),
            time: Some(self.began.elapsed().as_secs_f64()),
            events: std::mem::take(&mut self.events),
            focused: true,
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(scale);
        let output = self.ctx.run_ui(input, ui);
        let scale = output.pixels_per_point;
        for (id, deltas) in &output.textures_delta.set {
            for delta in deltas {
                self.set_image(device, queue, *id, delta);
            }
        }
        let primitives = self.ctx.tessellate(output.shapes, scale);
        let mut vertices: Vec<Vertex> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut draws = Vec::new();
        for clipped in &primitives {
            let Primitive::Mesh(mesh) = &clipped.primitive else {
                continue;
            };
            let Some(scissor) = scissor(clipped.clip_rect, scale, size) else {
                continue;
            };
            let first = indices.len() as u32;
            draws.push(Draw {
                texture: mesh.texture_id,
                scissor,
                indices: first..first + mesh.indices.len() as u32,
                base_vertex: vertices.len() as i32,
            });
            vertices.extend_from_slice(&mesh.vertices);
            indices.extend_from_slice(&mesh.indices);
        }
        grow(device, &mut self.vertices, bytemuck::cast_slice(&vertices));
        grow(device, &mut self.indices, bytemuck::cast_slice(&indices));
        if !vertices.is_empty() {
            queue.write_buffer(&self.vertices, 0, bytemuck::cast_slice(&vertices));
            queue.write_buffer(&self.indices, 0, bytemuck::cast_slice(&indices));
        }
        let screen = Screen {
            size: [size.0 as f32 / scale, size.1 as f32 / scale],
            padding: [0.0; 2],
        };
        queue.write_buffer(&self.screen, 0, bytemuck::bytes_of(&screen));
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("overlay"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: background.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.screen_group, &[]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
            for draw in &draws {
                let Some(image) = self.images.get(&draw.texture) else {
                    continue;
                };
                let [x, y, width, height] = draw.scissor;
                pass.set_scissor_rect(x, y, width, height);
                pass.set_bind_group(1, &image.bind_group, &[]);
                pass.draw_indexed(draw.indices.clone(), draw.base_vertex, 0..1);
            }
        }
        queue.submit([encoder.finish()]);
        for id in &output.textures_delta.free {
            self.images.remove(id);
        }
    }

    /// Makes or updates a texture as egui asks.
    fn set_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: TextureId,
        delta: &ImageDelta,
    ) {
        let ImageData::Color(image) = &delta.image;
        let [width, height] = image.resolution().map(|side| side as u32);
        if width == 0 || height == 0 {
            return;
        }
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let origin = match delta.pos {
            Some([x, y]) => wgpu::Origin3d {
                x: x as u32,
                y: y as u32,
                z: 0,
            },
            None => {
                let image = self.make_image(device, size, delta.options);
                self.images.insert(id, image);
                wgpu::Origin3d::ZERO
            }
        };
        let Some(target) = self.images.get(&id) else {
            return;
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &target.texture,
                mip_level: 0,
                origin,
                aspect: wgpu::TextureAspect::All,
            },
            image.as_raw(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            size,
        );
    }

    fn make_image(
        &self,
        device: &wgpu::Device,
        size: wgpu::Extent3d,
        options: TextureOptions,
    ) -> Image {
        // Not an sRGB texture: egui's colours are blended as they are stored (see the shader).
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("overlay image"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let filter = |filter| match filter {
            TextureFilter::Nearest => wgpu::FilterMode::Nearest,
            TextureFilter::Linear => wgpu::FilterMode::Linear,
        };
        let address = match options.wrap_mode {
            TextureWrapMode::ClampToEdge => wgpu::AddressMode::ClampToEdge,
            TextureWrapMode::Repeat => wgpu::AddressMode::Repeat,
            TextureWrapMode::MirroredRepeat => wgpu::AddressMode::MirrorRepeat,
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("overlay image"),
            address_mode_u: address,
            address_mode_v: address,
            mag_filter: filter(options.magnification),
            min_filter: filter(options.minification),
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("overlay image"),
            layout: &self.image_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &texture.create_view(&Default::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        Image {
            texture,
            bind_group,
        }
    }
}

/// egui as the menu has it, with no input yet.
fn context() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(menu_style);
    ctx
}

/// The menu's look: the page's dark green, and text large enough to be read from a sofa.
fn menu_style(style: &mut egui::Style) {
    use egui::{Color32, FontId, TextStyle};
    for (text, size) in [
        (TextStyle::Heading, 26.0),
        (TextStyle::Body, 18.0),
        (TextStyle::Button, 18.0),
        (TextStyle::Monospace, 16.0),
        (TextStyle::Small, 14.0),
    ] {
        let family = match text {
            TextStyle::Monospace => egui::FontFamily::Monospace,
            _ => egui::FontFamily::Proportional,
        };
        style.text_styles.insert(text, FontId::new(size, family));
    }
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.item_spacing = egui::vec2(8.0, 4.0);
    let visuals = &mut style.visuals;
    visuals.panel_fill = Color32::from_rgb(0x0b, 0x0d, 0x0c);
    visuals.window_fill = visuals.panel_fill;
    visuals.selection.bg_fill = Color32::from_rgb(0x2f, 0x6b, 0x4f);
    visuals.selection.stroke.color = Color32::from_rgb(0x8f, 0xd3, 0xb0);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x1d, 0x2b, 0x24);
    visuals.widgets.hovered.bg_fill = visuals.widgets.hovered.weak_bg_fill;
}

fn buffer(
    device: &wgpu::Device,
    label: &str,
    usage: wgpu::BufferUsages,
    size: u64,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Makes `buffer` anew, larger, when `contents` do not fit in it.
fn grow(device: &wgpu::Device, buffer: &mut wgpu::Buffer, contents: &[u8]) {
    let needed = contents.len() as u64;
    if needed > buffer.size() {
        *buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("overlay"),
            size: needed.next_power_of_two(),
            usage: buffer.usage(),
            mapped_at_creation: false,
        });
    }
}

/// The part of the window, in pixels, that a rectangle in points covers: x, y, width, height. None when nothing of
/// it is in the window.
fn scissor(clip: egui::Rect, scale: f32, size: (u32, u32)) -> Option<[u32; 4]> {
    let x = |v: f32| (v * scale).round().clamp(0.0, size.0 as f32) as u32;
    let y = |v: f32| (v * scale).round().clamp(0.0, size.1 as f32) as u32;
    let (left, top, right, bottom) = (x(clip.min.x), y(clip.min.y), x(clip.max.x), y(clip.max.y));
    (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scissors_are_cut_to_the_window() {
        let rect =
            |x0, y0, x1, y1| egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
        assert_eq!(
            scissor(rect(10.0, 20.0, 110.0, 70.0), 2.0, (1000, 1000)),
            Some([20, 40, 200, 100])
        );
        assert_eq!(
            scissor(rect(-5.0, -5.0, 1e9, 1e9), 1.0, (640, 480)),
            Some([0, 0, 640, 480])
        );
        assert_eq!(
            scissor(rect(700.0, 0.0, 800.0, 10.0), 1.0, (640, 480)),
            None
        );
        assert_eq!(
            scissor(
                rect(f32::NEG_INFINITY, 0.0, f32::INFINITY, 10.0),
                1.0,
                (640, 480)
            ),
            Some([0, 0, 640, 10])
        );
    }
}
