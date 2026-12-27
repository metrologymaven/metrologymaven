mod cap;
pub(super) mod culling;
mod transparency;
use super::{
    upload::{Draw, GpuVertex},
    *,
};
use std::{cell::RefCell, rc::Rc};
use wgpu::{self as g, util::DeviceExt};

#[derive(Default)]
pub(super) struct PassCache {
    colour_format: Option<g::TextureFormat>,
    scratch_size: Option<[u32; 2]>,
    surface_module: Option<g::ShaderModule>,
    composite_module: Option<g::ShaderModule>,
    meshlets_module: Option<g::ShaderModule>,
    edl_module: Option<g::ShaderModule>,
    opaque: Option<[g::RenderPipeline; 2]>,
    pick: Option<[g::RenderPipeline; 2]>,
    cap_parity: Option<[g::RenderPipeline; 2]>,
    cap_coverage: Option<[g::RenderPipeline; 2]>,
    cap_surface: Option<[g::RenderPipeline; 2]>,
    trans_peel: Option<[g::RenderPipeline; 2]>,
    trans_gather: Option<[g::RenderPipeline; 2]>,
    trans_stochastic: Option<[g::RenderPipeline; 2]>,
    trans_weighted: Option<[g::RenderPipeline; 2]>,
    fullscreen_merge: Option<g::RenderPipeline>,
    fullscreen_k_resolve: Option<g::RenderPipeline>,
    fullscreen_weighted_resolve: Option<g::RenderPipeline>,
    fullscreen_resolve: Option<g::RenderPipeline>,
    ssao_pipeline: Option<g::RenderPipeline>,
    cull_reduce: Option<g::ComputePipeline>,
    cull_dispatch: Option<g::ComputePipeline>,
    accum: Option<g::TextureView>,
    trans: Option<g::TextureView>,
    peeled: Option<g::TextureView>,
    depths: Option<[g::TextureView; 2]>,
    keys: Option<[g::TextureView; 2]>,
    stencil: Option<g::TextureView>,
    coverage: Option<g::TextureView>,
    ssao_src: Option<(g::Texture, g::TextureView)>,
    hiz: Option<g::Buffer>,
    kbuf: Option<(u8, g::Buffer, g::Buffer)>,
    indirect_index: Option<(u32, g::Buffer)>,
    meshlet_clusters: std::collections::BTreeMap<(Digest, bool, u32), std::sync::Arc<[culling::Cluster]>>,
}

impl PassCache {
    fn sync_target(&mut self, fmt: g::TextureFormat, size: [u32; 2]) {
        if self.colour_format != Some(fmt) {
            self.colour_format = Some(fmt);
            self.opaque = None;
            self.cap_surface = None;
            self.fullscreen_k_resolve = None;
            self.fullscreen_weighted_resolve = None;
            self.fullscreen_resolve = None;
            self.ssao_pipeline = None;
            self.ssao_src = None;
        }
        if self.scratch_size != Some(size) {
            self.scratch_size = Some(size);
            self.accum = None;
            self.trans = None;
            self.peeled = None;
            self.depths = None;
            self.keys = None;
            self.stencil = None;
            self.coverage = None;
            self.ssao_src = None;
            self.hiz = None;
            self.kbuf = None;
        }
    }

    pub(super) fn surface_module(&mut self, d: &g::Device) -> g::ShaderModule {
        self.surface_module
            .get_or_insert_with(|| {
                d.create_shader_module(g::ShaderModuleDescriptor {
                    label: Some("surface"),
                    source: g::ShaderSource::Wgsl(include_str!("../../shaders/surface.wgsl").into()),
                })
            })
            .clone()
    }

    pub(super) fn composite_module(&mut self, d: &g::Device) -> g::ShaderModule {
        self.composite_module
            .get_or_insert_with(|| {
                d.create_shader_module(g::ShaderModuleDescriptor {
                    label: Some("linear resolve"),
                    source: g::ShaderSource::Wgsl(include_str!("../../shaders/composite.wgsl").into()),
                })
            })
            .clone()
    }

    pub(super) fn meshlets_module(&mut self, d: &g::Device) -> g::ShaderModule {
        self.meshlets_module
            .get_or_insert_with(|| {
                d.create_shader_module(g::ShaderModuleDescriptor {
                    label: Some("meshlets"),
                    source: g::ShaderSource::Wgsl(include_str!("../../shaders/meshlets.wgsl").into()),
                })
            })
            .clone()
    }

    fn edl_module(&mut self, d: &g::Device) -> g::ShaderModule {
        self.edl_module
            .get_or_insert_with(|| {
                d.create_shader_module(g::ShaderModuleDescriptor {
                    label: Some("oklab ssao"),
                    source: g::ShaderSource::Wgsl(include_str!("../../shaders/edl.wgsl").into()),
                })
            })
            .clone()
    }

    fn opaque_pipelines(&mut self, d: &g::Device, fmt: g::TextureFormat) -> [g::RenderPipeline; 2] {
        let module = self.surface_module(d);
        self.opaque
            .get_or_insert_with(|| {
                let targets = [output(fmt, None), output(ID_FORMAT, None)];
                [false, true].map(|points| pipeline(d, &module, points, "fs", &targets))
            })
            .clone()
    }

    fn pick_pipelines(&mut self, d: &g::Device) -> [g::RenderPipeline; 2] {
        let module = self.surface_module(d);
        self.pick
            .get_or_insert_with(|| {
                let targets = [output(ID_FORMAT, None)];
                [false, true].map(|points| pipeline(d, &module, points, "pick", &targets))
            })
            .clone()
    }

    pub(super) fn cap_pipelines(
        &mut self,
        d: &g::Device,
        fmt: g::TextureFormat,
    ) -> ([g::RenderPipeline; 2], [g::RenderPipeline; 2], [g::RenderPipeline; 2]) {
        let module = self.surface_module(d);
        let parity = self
            .cap_parity
            .get_or_insert_with(|| {
                let colour = output(g::TextureFormat::R8Unorm, None);
                [false, true].map(|pts| pipeline(d, &module, pts, "parity", std::slice::from_ref(&colour)))
            })
            .clone();
        let fill = self
            .cap_coverage
            .get_or_insert_with(|| {
                let colour = output(g::TextureFormat::R8Unorm, None);
                [false, true].map(|pts| pipeline(d, &module, pts, "coverage", std::slice::from_ref(&colour)))
            })
            .clone();
        let surface = self
            .cap_surface
            .get_or_insert_with(|| {
                let targets = [output(fmt, None), output(ID_FORMAT, None)];
                [false, true].map(|pts| pipeline(d, &module, pts, "cap", &targets))
            })
            .clone();
        (parity, fill, surface)
    }

    pub(super) fn trans_pipelines(
        &mut self,
        d: &g::Device,
        entry: &str,
        targets: &[Option<g::ColorTargetState>],
    ) -> [g::RenderPipeline; 2] {
        let module = self.surface_module(d);
        let slot = match entry {
            "peel" => &mut self.trans_peel,
            "gather" => &mut self.trans_gather,
            "stochastic" => &mut self.trans_stochastic,
            _ => &mut self.trans_weighted,
        };
        slot.get_or_insert_with(|| [false, true].map(|points| pipeline(d, &module, points, entry, targets))).clone()
    }

    pub(super) fn fullscreen_pipeline(
        &mut self,
        d: &g::Device,
        entry: &str,
        state: Option<g::ColorTargetState>,
    ) -> g::RenderPipeline {
        let module = self.composite_module(d);
        let slot = match entry {
            "merge" => &mut self.fullscreen_merge,
            "k_resolve" => &mut self.fullscreen_k_resolve,
            "weighted_resolve" => &mut self.fullscreen_weighted_resolve,
            _ => &mut self.fullscreen_resolve,
        };
        slot.get_or_insert_with(|| {
            d.create_render_pipeline(&g::RenderPipelineDescriptor {
                label: Some(entry),
                layout: None,
                vertex: g::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
                fragment: Some(g::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[state],
                }),
            })
        })
        .clone()
    }

    pub(super) fn cull_pipelines(&mut self, d: &g::Device) -> (g::ComputePipeline, g::ComputePipeline) {
        let module = self.meshlets_module(d);
        let make = |entry: &str| {
            d.create_compute_pipeline(&g::ComputePipelineDescriptor {
                label: Some(entry),
                module: &module,
                entry_point: Some(entry),
                layout: None,
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let reduce = self.cull_reduce.get_or_insert_with(|| make("reduce")).clone();
        let cull = self.cull_dispatch.get_or_insert_with(|| make("cull")).clone();
        (reduce, cull)
    }

    pub(super) fn accum(&mut self, ctx: &PassContext<'_>) -> g::TextureView {
        self.accum.get_or_insert_with(|| transparency::texture(ctx, g::TextureFormat::Rgba16Float)).clone()
    }

    pub(super) fn trans(&mut self, ctx: &PassContext<'_>) -> g::TextureView {
        self.trans.get_or_insert_with(|| transparency::texture(ctx, g::TextureFormat::R16Float)).clone()
    }

    pub(super) fn peeled(&mut self, ctx: &PassContext<'_>) -> g::TextureView {
        self.peeled.get_or_insert_with(|| transparency::texture(ctx, g::TextureFormat::Rgba16Float)).clone()
    }

    pub(super) fn depths(&mut self, ctx: &PassContext<'_>) -> [g::TextureView; 2] {
        self.depths
            .get_or_insert_with(|| [transparency::texture(ctx, DEPTH_FORMAT), transparency::texture(ctx, DEPTH_FORMAT)])
            .clone()
    }

    pub(super) fn keys(&mut self, ctx: &PassContext<'_>) -> [g::TextureView; 2] {
        self.keys
            .get_or_insert_with(|| [transparency::texture(ctx, ID_FORMAT), transparency::texture(ctx, ID_FORMAT)])
            .clone()
    }

    pub(super) fn stencil(&mut self, ctx: &PassContext<'_>) -> g::TextureView {
        self.stencil.get_or_insert_with(|| transparency::texture(ctx, g::TextureFormat::Depth24PlusStencil8)).clone()
    }

    pub(super) fn coverage(&mut self, ctx: &PassContext<'_>) -> g::TextureView {
        self.coverage.get_or_insert_with(|| transparency::texture(ctx, g::TextureFormat::R8Unorm)).clone()
    }

    pub(super) fn hiz(&mut self, d: &g::Device, size_bytes: u64) -> g::Buffer {
        self.hiz
            .get_or_insert_with(|| {
                d.create_buffer(&g::BufferDescriptor {
                    label: Some("coarse depth"),
                    size: size_bytes,
                    usage: g::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                })
            })
            .clone()
    }

    pub(super) fn k_buffer(&mut self, d: &g::Device, w: u32, h: u32, k: u8) -> (g::Buffer, g::Buffer) {
        if let Some((cached_k, data, params)) = &self.kbuf {
            if *cached_k == k {
                return (data.clone(), params.clone());
            }
        }
        let data = d.create_buffer(&g::BufferDescriptor {
            label: Some("K-buffer"),
            size: u64::from(w) * u64::from(h) * (4 + 20 * u64::from(k)),
            usage: g::BufferUsages::STORAGE | g::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let params = d.create_buffer_init(&g::util::BufferInitDescriptor {
            label: Some("K-buffer dimensions"),
            contents: bytemuck::cast_slice(&[w, u32::from(k), 0, 0]),
            usage: g::BufferUsages::UNIFORM,
        });
        self.kbuf = Some((k, data.clone(), params.clone()));
        (data, params)
    }

    pub(super) fn indirect_index(&mut self, d: &g::Device, min_len: u32) -> g::Buffer {
        if let Some((cap, buf)) = &self.indirect_index {
            if *cap >= min_len {
                return buf.clone();
            }
        }
        let indices: Vec<u32> = (0..min_len).collect();
        let buf = d.create_buffer_init(&g::util::BufferInitDescriptor {
            label: Some("meshlet indirect indices"),
            contents: bytemuck::cast_slice(&indices),
            usage: g::BufferUsages::INDEX,
        });
        self.indirect_index = Some((min_len, buf.clone()));
        buf
    }

    fn clusters_for(
        &mut self,
        key: Option<(Digest, bool, u32)>,
        vertices: &[GpuVertex],
    ) -> std::sync::Arc<[culling::Cluster]> {
        let Some(k) = key else {
            return culling::build_clusters(vertices);
        };
        if let Some(cached) = self.meshlet_clusters.get(&k) {
            return std::sync::Arc::clone(cached);
        }
        if self.meshlet_clusters.len() >= 64 {
            self.meshlet_clusters.pop_first();
        }
        let built = culling::build_clusters(vertices);
        self.meshlet_clusters.insert(k, std::sync::Arc::clone(&built));
        built
    }

    fn ssao_pipeline(&mut self, d: &g::Device, fmt: g::TextureFormat) -> g::RenderPipeline {
        let module = self.edl_module(d);
        self.ssao_pipeline
            .get_or_insert_with(|| {
                d.create_render_pipeline(&g::RenderPipelineDescriptor {
                    label: Some("oklab ssao"),
                    layout: None,
                    vertex: g::VertexState {
                        module: &module,
                        entry_point: Some("vs"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    multiview: None,
                    cache: None,
                    fragment: Some(g::FragmentState {
                        module: &module,
                        entry_point: Some("ssao"),
                        compilation_options: Default::default(),
                        targets: &[output(fmt, None)],
                    }),
                })
            })
            .clone()
    }

    fn ssao_src(&mut self, d: &g::Device, fmt: g::TextureFormat, extent: g::Extent3d) -> (g::Texture, g::TextureView) {
        self.ssao_src
            .get_or_insert_with(|| {
                let tex = d.create_texture(&g::TextureDescriptor {
                    label: Some("oklab ssao source"),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: g::TextureDimension::D2,
                    format: fmt,
                    usage: g::TextureUsages::TEXTURE_BINDING | g::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                let view = tex.create_view(&Default::default());
                (tex, view)
            })
            .clone()
    }
}

fn record_ssao(ctx: &mut PassContext<'_>, cache: &mut PassCache, ssao: crate::shade::pbr::SsaoOptions) {
    let d = ctx.device;
    let t = ctx.targets;
    let (src_tex, src_view) = cache.ssao_src(d, t.colour_format(), t.colour().size());
    ctx.encoder.copy_texture_to_texture(t.colour().as_image_copy(), src_tex.as_image_copy(), t.colour().size());
    let pipe = cache.ssao_pipeline(d, t.colour_format());
    let cfg = d.create_buffer_init(&g::util::BufferInitDescriptor {
        label: Some("oklab ssao config"),
        contents: bytemuck::bytes_of(&ssao.uniform()),
        usage: g::BufferUsages::UNIFORM,
    });
    let group = d.create_bind_group(&g::BindGroupDescriptor {
        label: Some("oklab ssao"),
        layout: &pipe.get_bind_group_layout(0),
        entries: &[
            g::BindGroupEntry { binding: 0, resource: g::BindingResource::TextureView(&src_view) },
            g::BindGroupEntry { binding: 1, resource: g::BindingResource::TextureView(t.depth_view()) },
            g::BindGroupEntry { binding: 2, resource: cfg.as_entire_binding() },
        ],
    });
    let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
        label: Some("oklab ssao"),
        color_attachments: &[attachment(t.colour_view())],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
    });
    rp.set_pipeline(&pipe);
    rp.set_bind_group(0, &group, &[]);
    rp.draw(0..3, 0..1);
}

pub(super) struct Surface {
    pub draw: Draw,
    pub(crate) wgpu_backend: g::Backend,
    pub quality: Quality,
    pub tier: CapabilityTier,
    pub visibility: culling::Visibility,
    pub cache: Rc<RefCell<PassCache>>,
    pub ssao: crate::shade::pbr::SsaoOptions,
}

fn attachment(view: &g::TextureView) -> Option<g::RenderPassColorAttachment<'_>> {
    Some(g::RenderPassColorAttachment {
        view,
        resolve_target: None,
        depth_slice: None,
        ops: g::Operations { load: g::LoadOp::Load, store: g::StoreOp::Store },
    })
}
fn depth(view: &g::TextureView) -> Option<g::RenderPassDepthStencilAttachment<'_>> {
    Some(g::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(g::Operations { load: g::LoadOp::Clear(0.), store: g::StoreOp::Store }),
        stencil_ops: None,
    })
}
fn output(format: g::TextureFormat, blend: Option<g::BlendState>) -> Option<g::ColorTargetState> {
    Some(g::ColorTargetState { format, blend, write_mask: g::ColorWrites::ALL })
}
fn pipeline(
    device: &g::Device,
    module: &g::ShaderModule,
    points: bool,
    entry: &str,
    targets: &[Option<g::ColorTargetState>],
) -> g::RenderPipeline {
    let attrs = g::vertex_attr_array![0=>Float32x4,1=>Float32x4,2=>Float32x4,3=>Uint32x4,4=>Float32x4];
    let step_mode = if points { g::VertexStepMode::Instance } else { g::VertexStepMode::Vertex };
    device.create_render_pipeline(&g::RenderPipelineDescriptor {
        label: Some(entry),
        layout: None,
        vertex: g::VertexState {
            module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[g::VertexBufferLayout {
                array_stride: std::mem::size_of::<GpuVertex>() as u64,
                step_mode,
                attributes: &attrs,
            }],
        },
        primitive: Default::default(),
        multisample: Default::default(),
        multiview: None,
        cache: None,
        depth_stencil: Some(if matches!(entry, "parity" | "coverage") {
            cap::state(entry == "parity")
        } else {
            g::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: !matches!(entry, "gather" | "weighted"),
                depth_compare: g::CompareFunction::Greater,
                stencil: Default::default(),
                bias: Default::default(),
            }
        }),
        fragment: Some(g::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets,
        }),
    })
}

struct Upload {
    translucent: bool,
    points: bool,
    camera: g::Buffer,
    vertex: g::Buffer,
    n: u32,
}
impl Upload {
    fn new(device: &g::Device, b: &super::upload::Batch) -> Result<Self, String> {
        let bytes = bytemuck::cast_slice(&b.vertices);
        if bytes.len() as u64 > device.limits().max_buffer_size {
            return Err("MeshTooLarge".into());
        }
        let camera = device.create_buffer_init(&g::util::BufferInitDescriptor {
            label: Some("chunk camera"),
            contents: bytemuck::bytes_of(&b.camera),
            usage: g::BufferUsages::UNIFORM,
        });
        let vertex = device.create_buffer_init(&g::util::BufferInitDescriptor {
            label: Some("chunk vertices"),
            contents: bytes,
            usage: g::BufferUsages::VERTEX,
        });
        let n = u32::try_from(b.vertices.len()).map_err(|_| "MeshTooLarge")?;
        // Each batch belongs to one entity and has one opacity.
        let translucent = b.vertices.first().is_some_and(|v| v.rgb[3] < 1.);
        Ok(Self { translucent, points: b.points, camera, vertex, n })
    }
    fn bind(&self, rp: &mut g::RenderPass<'_>, device: &g::Device, pipelines: &[g::RenderPipeline; 2]) {
        let pipe = &pipelines[usize::from(self.points)];
        let group = device.create_bind_group(&g::BindGroupDescriptor {
            label: Some("chunk"),
            layout: &pipe.get_bind_group_layout(0),
            entries: &[g::BindGroupEntry { binding: 0, resource: self.camera.as_entire_binding() }],
        });
        rp.set_pipeline(pipe);
        rp.set_bind_group(0, &group, &[]);
        rp.set_vertex_buffer(0, self.vertex.slice(..));
    }
    fn draw(&self, rp: &mut g::RenderPass<'_>, device: &g::Device, pipelines: &[g::RenderPipeline; 2]) {
        self.bind(rp, device, pipelines);
        if self.points {
            rp.draw(0..6, 0..self.n);
        } else {
            rp.draw(0..self.n, 0..1);
        }
    }
}

impl Surface {
    fn indirect(&self, b: &Upload) -> bool {
        matches!(self.tier, CapabilityTier::T0 | CapabilityTier::T1)
            && !self.draw.transparent
            && !b.points
            && b.n >= 128 * 3
    }
}
impl Pass for Surface {
    fn record(&mut self, ctx: &mut PassContext<'_>) -> Result<(), String> {
        let d = ctx.device;
        let t = ctx.targets;
        let mut cache = self.cache.borrow_mut();
        cache.sync_target(t.colour_format(), [t.width(), t.height()]);
        let pipelines = cache.opaque_pipelines(d, t.colour_format());
        let batches = self.draw.batches.iter().map(|b| Upload::new(d, b)).collect::<Result<Vec<_>, _>>()?;
        let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
            label: Some("opaque visibility and IDs"),
            color_attachments: &[attachment(t.colour_view()), attachment(t.id_view())],
            depth_stencil_attachment: depth(t.depth_view()),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        for b in batches.iter().filter(|b| !b.translucent && !self.indirect(b)) {
            b.draw(&mut rp, d, &pipelines);
        }
        drop(rp);
        if batches.iter().any(|b| self.indirect(b)) {
            culling::record(ctx, self, &mut cache, &batches, &pipelines);
        }
        if self.draw.transparent {
            transparency::render(ctx, &mut cache, &batches, self.quality);
            // Pick only the nearest qualifying translucent surface. Writing
            // this depth earlier would incorrectly occlude subsequent layers.
            let id_pipelines = cache.pick_pipelines(d);
            let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
                label: Some("transparent visibility and IDs"),
                color_attachments: &[attachment(t.id_view())],
                depth_stencil_attachment: transparency::opaque_depth(t.depth_view()),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            for b in batches.iter().filter(|b| b.translucent) {
                b.draw(&mut rp, d, &id_pipelines);
            }
        }
        for batch in &self.draw.caps {
            cap::render(ctx, &mut cache, batch)?;
        }
        if self.ssao.enabled {
            record_ssao(ctx, &mut cache, self.ssao);
        }
        ctx.stats.add_triangles(self.draw.stats.tri_displayed, self.draw.stats.tri_total);
        ctx.stats.add_points(self.draw.points, self.draw.points);
        Ok(())
    }
}
