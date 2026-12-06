//! Draws a [`Scene`] with wgpu: the texture pages as one array texture, shaded by the level's lights, opaque faces
//! with see-through texels cut out, then see-through faces blended on top, fading into the dark with distance.

use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use wgpu::util::DeviceExt;

use crate::lighting::LIGHTS;
use crate::scene::{Scene, Vertex};
use trilogy_formats::psxt::PAGE_SIZE;

pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Distance at which the fog starts and where it is complete, in world units.
const FOG: [f32; 2] = [4096.0, 20480.0];

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view_projection: [[f32; 4]; 4],
    eye: [f32; 4],
    fog: [f32; 4],
}

pub struct Renderer {
    pipeline: wgpu::RenderPipeline,
    blended: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniforms: wgpu::Buffer,
    /// The lights' colours, four a light.
    lights: wgpu::Buffer,
    level: Option<Level>,
    depth: Option<(wgpu::TextureView, (u32, u32))>,
}

/// One level's buffers on the GPU.
struct Level {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    opaque: std::ops::Range<u32>,
    see_through: std::ops::Range<u32>,
    bind_group: wgpu::BindGroup,
}

impl Renderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("level"),
            source: wgpu::ShaderSource::Wgsl(include_str!("level.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("level"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("level"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make = |fragment: &str, blend: Option<wgpu::BlendState>, depth_write: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x3, 1 => Float32x2, 2 => Uint32, 3 => Uint32
                        ],
                    })],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                // Faces are seen from both sides in places: draw them all.
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = make("fs_opaque", None, true);
        let blended = make(
            "fs_see_through",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            false,
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pages"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lights = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lights"),
            size: (LIGHTS * 4 * std::mem::size_of::<[f32; 4]>()) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            blended,
            layout,
            sampler,
            uniforms,
            lights,
            level: None,
            depth: None,
        }
    }

    /// Uploads a level, replacing the one before. A level with more texture layers than the device takes is
    /// refused, the one before kept.
    pub fn load(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
    ) -> anyhow::Result<()> {
        let most = device.limits().max_texture_array_layers;
        if scene.layers.len() > most as usize {
            anyhow::bail!(
                "{} texture layers (pages and palette banks in use), the graphics device takes {most}",
                scene.layers.len()
            );
        }
        let layers = scene.layers.len().max(1) as u32;
        let size = wgpu::Extent3d {
            width: PAGE_SIZE as u32,
            height: PAGE_SIZE as u32,
            depth_or_array_layers: layers,
        };
        let pages = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pages"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
        });
        for (i, pixels) in scene.layers.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &pages,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: i as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(PAGE_SIZE as u32 * 4),
                    rows_per_image: Some(PAGE_SIZE as u32),
                },
                wgpu::Extent3d {
                    depth_or_array_layers: 1,
                    ..size
                },
            );
        }
        let view = pages.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("level"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.lights.as_entire_binding(),
                },
            ],
        });
        self.write_lights(queue, &scene.lights.colours());
        // An empty buffer cannot be bound: keep one vertex and one index at least.
        let vertices: &[Vertex] = if scene.vertices.is_empty() {
            &[Vertex {
                position: [0.0; 3],
                uv: [0.0; 2],
                layer: 0,
                light: 0,
            }]
        } else {
            &scene.vertices
        };
        let indices: &[u32] = if scene.indices.is_empty() {
            &[0]
        } else {
            &scene.indices
        };
        self.level = Some(Level {
            vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("vertices"),
                contents: bytemuck::cast_slice(vertices),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            }),
            indices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("indices"),
                contents: bytemuck::cast_slice(indices),
                // The see-through triangles are sorted anew as the camera moves.
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            }),
            opaque: scene.opaque.clone(),
            see_through: scene.see_through.clone(),
            bind_group,
        });
        Ok(())
    }

    /// Replaces the lights' colours: four a light, `LIGHTS` of them.
    pub fn write_lights(&self, queue: &wgpu::Queue, colours: &[[f32; 4]]) {
        let colours = &colours[..colours.len().min(LIGHTS * 4)];
        queue.write_buffer(&self.lights, 0, bytemuck::cast_slice(colours));
    }

    /// Replaces vertices of the level, from vertex `first` on: a door that moved, a texture that changed.
    pub fn write_vertices(&self, queue: &wgpu::Queue, first: usize, vertices: &[Vertex]) {
        if let Some(level) = &self.level
            && !vertices.is_empty()
        {
            let offset = (first * std::mem::size_of::<Vertex>()) as u64;
            queue.write_buffer(&level.vertices, offset, bytemuck::cast_slice(vertices));
        }
    }

    /// Replaces the order of the see-through triangles (after [`Scene::sort_see_through`]).
    pub fn write_see_through(&self, queue: &wgpu::Queue, scene: &Scene) {
        let Some(level) = &self.level else { return };
        let range = level.see_through.start as usize..level.see_through.end as usize;
        if let Some(indices) = scene.indices.get(range)
            && !indices.is_empty()
        {
            let offset = u64::from(level.see_through.start) * std::mem::size_of::<u32>() as u64;
            queue.write_buffer(&level.indices, offset, bytemuck::cast_slice(indices));
        }
    }

    /// Draws the level seen through `view_projection` from `eye` into `target`, `size` pixels.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        size: (u32, u32),
        view_projection: Mat4,
        eye: [f32; 3],
    ) {
        if self.depth.as_ref().is_none_or(|(_, s)| *s != size) {
            let depth = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("depth"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            self.depth = Some((depth.create_view(&Default::default()), size));
        }
        let uniforms = Uniforms {
            view_projection: view_projection.to_cols_array_2d(),
            eye: [eye[0], eye[1], eye[2], 1.0],
            fog: [FOG[0], FOG[1], 0.0, 0.0],
        };
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let depth = &self.depth.as_ref().expect("made above").0;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("level"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(level) = &self.level {
                pass.set_bind_group(0, &level.bind_group, &[]);
                pass.set_vertex_buffer(0, level.vertices.slice(..));
                pass.set_index_buffer(level.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.set_pipeline(&self.pipeline);
                pass.draw_indexed(level.opaque.clone(), 0, 0..1);
                pass.set_pipeline(&self.blended);
                pass.draw_indexed(level.see_through.clone(), 0, 0..1);
            }
        }
        queue.submit([encoder.finish()]);
    }
}
