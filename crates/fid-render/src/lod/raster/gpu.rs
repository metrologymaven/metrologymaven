use super::*;
use crate::headless::upload::{camera, Uniform};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    camera: Uniform,
    delta: [f32; 4],
    excluded: [f32; 4],
    ids: [u32; 4],
    mode: [u32; 4],
    range: [f32; 4],
}

/// Reusable WGSL modules, compute/render pipelines, and frame-sized scratch targets for point
/// passes (D-069). Owned per `Renderer` or `lod::cache::Cache` so multi-chunk and multi-frame
/// point rendering avoids per-frame shader recompilation and GPU texture/buffer churn.
#[derive(Default)]
pub(crate) struct PointPassCache {
    colour_format: Option<g::TextureFormat>,
    scratch_size: Option<[u32; 2]>,
    points_module: Option<g::ShaderModule>,
    compute64_module: Option<g::ShaderModule>,
    subgroup64_module: Option<g::ShaderModule>,
    edl_module: Option<g::ShaderModule>,
    compute_depths: Option<g::ComputePipeline>,
    compute_indices: Option<g::ComputePipeline>,
    compute64: Option<g::ComputePipeline>,
    subgroup64: Option<g::ComputePipeline>,
    instanced: BTreeMap<&'static str, g::RenderPipeline>,
    resolve: BTreeMap<&'static str, g::RenderPipeline>,
    edl_copy: Option<g::RenderPipeline>,
    edl_shade: Option<g::RenderPipeline>,
    cells: Option<(u64, g::Buffer)>,
    linear: Option<g::TextureView>,
}

impl PointPassCache {
    fn sync_target(&mut self, fmt: g::TextureFormat, size: [u32; 2]) {
        if self.colour_format != Some(fmt) {
            self.colour_format = Some(fmt);
            self.edl_copy = None;
            self.edl_shade = None;
        }
        if self.scratch_size != Some(size) {
            self.scratch_size = Some(size);
            self.linear = None;
        }
    }

    fn points_module(&mut self, d: &g::Device) -> g::ShaderModule {
        self.points_module
            .get_or_insert_with(|| {
                d.create_shader_module(g::ShaderModuleDescriptor {
                    label: Some("LOD points"),
                    source: g::ShaderSource::Wgsl(include_str!("../../../shaders/points.wgsl").into()),
                })
            })
            .clone()
    }

    fn compute64_module(&mut self, d: &g::Device) -> g::ShaderModule {
        self.compute64_module
            .get_or_insert_with(|| {
                d.create_shader_module(g::ShaderModuleDescriptor {
                    label: Some("LOD compute64"),
                    source: g::ShaderSource::Wgsl(include_str!("../../../shaders/compute64.wgsl").into()),
                })
            })
            .clone()
    }

    fn subgroup64_module(&mut self, d: &g::Device) -> g::ShaderModule {
        self.subgroup64_module
            .get_or_insert_with(|| {
                d.create_shader_module(g::ShaderModuleDescriptor {
                    label: Some("LOD subgroup64"),
                    source: g::ShaderSource::Wgsl(include_str!("../../../shaders/subgroup64.wgsl").into()),
                })
            })
            .clone()
    }

    fn edl_module(&mut self, d: &g::Device) -> g::ShaderModule {
        self.edl_module
            .get_or_insert_with(|| {
                d.create_shader_module(g::ShaderModuleDescriptor {
                    label: Some("LOD edl"),
                    source: g::ShaderSource::Wgsl(include_str!("../../../shaders/edl.wgsl").into()),
                })
            })
            .clone()
    }

    fn compute_pipeline(&mut self, d: &g::Device, kind: &'static str) -> g::ComputePipeline {
        let make = |module: &g::ShaderModule, entry: &str| {
            d.create_compute_pipeline(&g::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        match kind {
            "depths" => {
                let m = self.points_module(d);
                self.compute_depths.get_or_insert_with(|| make(&m, "depths")).clone()
            }
            "indices" => {
                let m = self.points_module(d);
                self.compute_indices.get_or_insert_with(|| make(&m, "indices")).clone()
            }
            "subgroup64" => {
                let m = self.subgroup64_module(d);
                self.subgroup64.get_or_insert_with(|| make(&m, "subgroup64")).clone()
            }
            _ => {
                let m = self.compute64_module(d);
                self.compute64.get_or_insert_with(|| make(&m, "compute64")).clone()
            }
        }
    }

    fn instanced_pipeline(
        &mut self,
        d: &g::Device,
        entry: &'static str,
        layouts: &[g::VertexBufferLayout<'_>],
    ) -> g::RenderPipeline {
        if let Some(p) = self.instanced.get(entry) {
            return p.clone();
        }
        let module = self.points_module(d);
        let pipe = d.create_render_pipeline(&g::RenderPipelineDescriptor {
            label: Some(entry),
            layout: None,
            vertex: g::VertexState {
                module: &module,
                entry_point: Some(entry),
                buffers: layouts,
                compilation_options: Default::default(),
            },
            fragment: Some(g::FragmentState {
                module: &module,
                entry_point: Some("shade"),
                targets: &[colour(g::TextureFormat::Rgba16Float), colour(ID_FORMAT)],
                compilation_options: Default::default(),
            }),
            depth_stencil: Some(g::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: g::CompareFunction::Greater,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            primitive: Default::default(),
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        self.instanced.insert(entry, pipe.clone());
        pipe
    }

    fn resolve_pipeline(&mut self, d: &g::Device, entry: &'static str) -> g::RenderPipeline {
        if let Some(p) = self.resolve.get(entry) {
            return p.clone();
        }
        let module = self.points_module(d);
        let pipe = d.create_render_pipeline(&g::RenderPipelineDescriptor {
            label: Some(entry),
            layout: None,
            vertex: g::VertexState {
                module: &module,
                entry_point: Some("resolve_vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(g::FragmentState {
                module: &module,
                entry_point: Some(entry),
                targets: &[colour(g::TextureFormat::Rgba16Float), colour(ID_FORMAT)],
                compilation_options: Default::default(),
            }),
            depth_stencil: Some(g::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: g::CompareFunction::Greater,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            primitive: Default::default(),
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        self.resolve.insert(entry, pipe.clone());
        pipe
    }

    fn edl_pipeline(&mut self, d: &g::Device, fmt: g::TextureFormat, edl: bool) -> g::RenderPipeline {
        let module = self.edl_module(d);
        let slot = if edl { &mut self.edl_shade } else { &mut self.edl_copy };
        slot.get_or_insert_with(|| {
            let target = Some(g::ColorTargetState {
                format: fmt,
                blend: Some(g::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: g::ColorWrites::ALL,
            });
            d.create_render_pipeline(&g::RenderPipelineDescriptor {
                label: Some("linear points"),
                layout: None,
                vertex: g::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(g::FragmentState {
                    module: &module,
                    entry_point: Some(if edl { "edl" } else { "copy" }),
                    targets: &[target],
                    compilation_options: Default::default(),
                }),
                depth_stencil: None,
                primitive: Default::default(),
                multisample: Default::default(),
                multiview: None,
                cache: None,
            })
        })
        .clone()
    }

    fn cells_buffer(&mut self, d: &g::Device, needed_bytes: u64) -> g::Buffer {
        if let Some((cap, buf)) = &self.cells {
            if *cap >= needed_bytes {
                return buf.clone();
            }
        }
        let buf = d.create_buffer(&g::BufferDescriptor {
            label: Some("per-pixel depth and index"),
            size: needed_bytes,
            usage: g::BufferUsages::STORAGE | g::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.cells = Some((needed_bytes, buf.clone()));
        buf
    }

    fn linear_view(&mut self, d: &g::Device, extent: g::Extent3d) -> g::TextureView {
        self.linear
            .get_or_insert_with(|| {
                d.create_texture(&g::TextureDescriptor {
                    label: Some("linear point colour"),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: g::TextureDimension::D2,
                    format: g::TextureFormat::Rgba16Float,
                    usage: g::TextureUsages::TEXTURE_BINDING | g::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
            })
            .clone()
    }
}

pub(in crate::lod) struct Draw(
    pub PointPass,
    pub PointRasterPath,
    pub Option<g::Buffer>,
    pub Option<Rc<RefCell<PointPassCache>>>,
);

fn buffer(binding: u32, b: &g::Buffer) -> g::BindGroupEntry<'_> {
    g::BindGroupEntry { binding, resource: b.as_entire_binding() }
}
fn texture(binding: u32, v: &g::TextureView) -> g::BindGroupEntry<'_> {
    g::BindGroupEntry { binding, resource: g::BindingResource::TextureView(v) }
}
fn colour(format: g::TextureFormat) -> Option<g::ColorTargetState> {
    Some(g::ColorTargetState { format, blend: None, write_mask: g::ColorWrites::ALL })
}
fn attachment(v: &g::TextureView, load: g::LoadOp<g::Color>) -> Option<g::RenderPassColorAttachment<'_>> {
    Some(g::RenderPassColorAttachment {
        view: v,
        depth_slice: None,
        resolve_target: None,
        ops: g::Operations { load, store: g::StoreOp::Store },
    })
}
fn palette(ctx: &PassContext<'_>, lut: &[[u8; 4]]) -> g::TextureView {
    let tex = ctx.device.create_texture(&g::TextureDescriptor {
        label: Some("kernel bin palette"),
        size: g::Extent3d { width: lut.len() as u32, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: g::TextureDimension::D2,
        format: g::TextureFormat::Rgba8UnormSrgb,
        usage: g::TextureUsages::TEXTURE_BINDING | g::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    ctx.queue.write_texture(tex.as_image_copy(), bytemuck::cast_slice(lut), Default::default(), tex.size());
    tex.create_view(&Default::default())
}

fn visibility(
    ctx: &mut PassContext<'_>,
    cache: &mut PointPassCache,
    draw: &Draw,
    uniform: &g::Buffer,
    points: &g::Buffer,
) -> Option<g::Buffer> {
    if draw.1 == PointRasterPath::Sprites {
        return None;
    }
    let d = ctx.device;
    let size = u64::from(ctx.targets.width()) * u64::from(ctx.targets.height()) * 8;
    let cells = cache.cells_buffer(d, size);
    ctx.encoder.clear_buffer(&cells, 0, Some(size));
    let mut run = |kind: &'static str| {
        let pipe = cache.compute_pipeline(d, kind);
        let group = d.create_bind_group(&g::BindGroupDescriptor {
            label: Some(kind),
            layout: &pipe.get_bind_group_layout(0),
            entries: &[buffer(0, uniform), buffer(1, points), buffer(2, &cells)],
        });
        let mut pass = ctx.encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipe);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((draw.0.chunk.points.len() as u32).div_ceil(128), 1, 1);
    };
    if draw.1 == PointRasterPath::TwoPass32 {
        run("depths");
        run("indices");
    } else if d.features().contains(g::Features::SUBGROUP) {
        run("subgroup64");
    } else {
        run("compute64");
    }
    Some(cells)
}

impl Pass for Draw {
    fn record(&mut self, ctx: &mut PassContext<'_>) -> Result<(), String> {
        let mut local_cache = PointPassCache::default();
        let cache_rc = self.3.clone();
        let mut borrow = cache_rc.as_ref().map(|c| c.borrow_mut());
        let cache: &mut PointPassCache = match borrow.as_deref_mut() {
            Some(c) => c,
            None => &mut local_cache,
        };
        let d = ctx.device;
        let targets = ctx.targets;
        let size = [targets.width(), targets.height()];
        let p = &self.0;
        if size != [p.view.viewport.width_px, p.view.viewport.height_px] {
            return Err("ViewportMismatch".into());
        }
        cache.sync_target(targets.colour_format(), size);
        let n = p.chunk.points.len() as u32;
        let computed = self.1 != PointRasterPath::Sprites;
        let limits = d.limits();
        let use_resolve = can_compute_resolve_with_limits(
            self.1,
            p.style,
            &p.material,
            p.chunk.points.len(),
            limits.max_storage_buffers_per_shader_stage,
            limits.max_storage_buffer_binding_size,
        );
        let create = |label: &str, usage, contents: &[u8]| {
            d.create_buffer_init(&g::util::BufferInitDescriptor { label: Some(label), usage, contents })
        };
        let style = p.style;
        let [sx, sy, sz] = p.chunk.delta;
        let [r, g_ch, b] = style.excluded;
        let mut params = Params {
            camera: camera(&p.view, size, p.chunk.origin, false),
            delta: [sx, sy, sz, style.size_px],
            excluded: [r, g_ch, b, 1.],
            ids: [p.render_id, n, p.index_base, 0],
            mode: [u32::from(style.oriented), u32::from(style.hatch), style.isolate.map_or(u32::MAX, u32::from), 0],
            range: [0.; 4],
        };
        let mut lut = None;
        let mut aux = None;
        let packed_attrs = g::vertex_attr_array![0=>Uint32x3];
        let rgb_attrs = g::vertex_attr_array![1=>Float32x4];
        let scalar_attrs = g::vertex_attr_array![1=>Float32];
        let mut layouts = vec![g::VertexBufferLayout {
            array_stride: 12,
            step_mode: g::VertexStepMode::Instance,
            attributes: &packed_attrs,
        }];
        let aux_usage = if use_resolve { g::BufferUsages::STORAGE } else { g::BufferUsages::VERTEX };
        let entry = match &p.material {
            Material::Rgb(colours) => {
                layouts.push(g::VertexBufferLayout {
                    array_stride: 16,
                    step_mode: g::VertexStepMode::Instance,
                    attributes: &rgb_attrs,
                });
                aux = Some(create("RGB", aux_usage, bytemuck::cast_slice(colours)));
                if use_resolve {
                    "resolve_rgb"
                } else if computed {
                    "splats"
                } else {
                    "sprites"
                }
            }
            Material::Stepped(swatches) => {
                lut = Some(palette(ctx, swatches));
                if use_resolve {
                    "resolve_stepped"
                } else if computed {
                    "stepped_visible"
                } else {
                    "stepped"
                }
            }
            Material::Continuous { palette: swatches, values, range } => {
                lut = Some(palette(ctx, swatches));
                params.mode[3] = (swatches.len() - 3) as u32;
                params.range[..2].copy_from_slice(range);
                layouts.push(g::VertexBufferLayout {
                    array_stride: 4,
                    step_mode: g::VertexStepMode::Instance,
                    attributes: &scalar_attrs,
                });
                aux = Some(create("f32 display copies", aux_usage, bytemuck::cast_slice(values)));
                if use_resolve {
                    "resolve_continuous"
                } else if computed {
                    "continuous_visible"
                } else {
                    "continuous"
                }
            }
        };
        let uniform = create("point view", g::BufferUsages::UNIFORM, bytemuck::bytes_of(&params));
        let usage = if computed { g::BufferUsages::VERTEX | g::BufferUsages::STORAGE } else { g::BufferUsages::VERTEX };
        let points =
            self.2.clone().unwrap_or_else(|| create("packed chunk", usage, bytemuck::cast_slice(&p.chunk.points)));
        let winners = visibility(ctx, cache, self, &uniform, &points);
        let mut entries = vec![buffer(0, &uniform)];
        if let Some(c) = &winners {
            // Inspect the winning centre, flags and octahedral normal in place.
            entries.push(buffer(1, &points));
            entries.push(buffer(3, c));
        }
        if let Some(v) = &lut {
            entries.push(texture(4, v));
        }
        if use_resolve {
            if let Some(extra) = &aux {
                match &p.material {
                    Material::Rgb(_) => entries.push(buffer(5, extra)),
                    Material::Continuous { .. } => entries.push(buffer(6, extra)),
                    Material::Stepped(_) => {}
                }
            }
        }
        let linear = cache.linear_view(d, targets.colour().size());
        let pipe =
            if use_resolve { cache.resolve_pipeline(d, entry) } else { cache.instanced_pipeline(d, entry, &layouts) };
        let group = d.create_bind_group(&g::BindGroupDescriptor {
            label: Some(entry),
            layout: &pipe.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
            label: Some(entry),
            color_attachments: &[
                attachment(&linear, g::LoadOp::Clear(g::Color::TRANSPARENT)),
                attachment(targets.id_view(), g::LoadOp::Load),
            ],
            depth_stencil_attachment: Some(g::RenderPassDepthStencilAttachment {
                view: targets.depth_view(),
                depth_ops: Some(g::Operations { load: g::LoadOp::Load, store: g::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        rp.set_pipeline(&pipe);
        rp.set_bind_group(0, &group, &[]);
        if use_resolve {
            rp.draw(0..3, 0..1);
        } else {
            rp.set_vertex_buffer(0, points.slice(..));
            if let Some(extra) = &aux {
                rp.set_vertex_buffer(1, extra.slice(..));
            }
            rp.draw(0..6, 0..n);
        }
        drop(rp);
        resolve(ctx, cache, &linear, style.edl);
        ctx.stats.add_points(u64::from(n), p.total);
        Ok(())
    }
}

fn resolve(ctx: &mut PassContext<'_>, cache: &mut PointPassCache, linear: &g::TextureView, edl: bool) {
    let d = ctx.device;
    let t = ctx.targets;
    let pipe = cache.edl_pipeline(d, t.colour_format(), edl);
    let mut entries = vec![texture(0, linear)];
    if edl {
        entries.push(texture(1, t.depth_view()));
    }
    let group = d.create_bind_group(&g::BindGroupDescriptor {
        label: Some("linear points"),
        layout: &pipe.get_bind_group_layout(0),
        entries: &entries,
    });
    let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
        label: Some("point colour"),
        color_attachments: &[attachment(t.colour_view(), g::LoadOp::Load)],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
    });
    rp.set_pipeline(&pipe);
    rp.set_bind_group(0, &group, &[]);
    rp.draw(0..3, 0..1);
}
