use super::*;
use crate::headless::upload::{camera, Uniform};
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
pub(in crate::lod) struct Draw(pub PointPass, pub PointRasterPath, pub Option<g::Buffer>);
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
    draw: &Draw,
    uniform: &g::Buffer,
    points: &g::Buffer,
    main: &g::ShaderModule,
) -> Option<g::Buffer> {
    if draw.1 == PointRasterPath::Sprites {
        return None;
    }
    let d = ctx.device;
    let size = u64::from(ctx.targets.width()) * u64::from(ctx.targets.height()) * 8;
    let cells = d.create_buffer(&g::BufferDescriptor {
        label: Some("per-pixel depth and index"),
        size,
        usage: g::BufferUsages::STORAGE | g::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    ctx.encoder.clear_buffer(&cells, 0, None);
    let mut run = |module: &g::ShaderModule, entry: &str| {
        let pipe = d.create_compute_pipeline(&g::ComputePipelineDescriptor {
            label: Some(entry),
            layout: None,
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        });
        let group = d.create_bind_group(&g::BindGroupDescriptor {
            label: Some(entry),
            layout: &pipe.get_bind_group_layout(0),
            entries: &[buffer(0, uniform), buffer(1, points), buffer(2, &cells)],
        });
        let mut pass = ctx.encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipe);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((draw.0.chunk.points.len() as u32).div_ceil(128), 1, 1);
    };
    if draw.1 == PointRasterPath::TwoPass32 {
        run(main, "depths");
        run(main, "indices");
    } else if d.features().contains(g::Features::SUBGROUP) {
        run(
            &d.create_shader_module(g::ShaderModuleDescriptor {
                label: Some("LOD subgroup64"),
                source: g::ShaderSource::Wgsl(include_str!("../../../shaders/subgroup64.wgsl").into()),
            }),
            "subgroup64",
        );
    } else {
        run(
            &d.create_shader_module(g::ShaderModuleDescriptor {
                label: Some("LOD compute64"),
                source: g::ShaderSource::Wgsl(include_str!("../../../shaders/compute64.wgsl").into()),
            }),
            "compute64",
        );
    }
    Some(cells)
}
impl Pass for Draw {
    fn record(&mut self, ctx: &mut PassContext<'_>) -> Result<(), String> {
        let d = ctx.device;
        let targets = ctx.targets;
        let size = [targets.width(), targets.height()];
        let p = &self.0;
        if size != [p.view.viewport.width_px, p.view.viewport.height_px] {
            return Err("ViewportMismatch".into());
        }
        let n = p.chunk.points.len() as u32;
        let computed = self.1 != PointRasterPath::Sprites;
        let create = |label: &str, usage, contents: &[u8]| {
            d.create_buffer_init(&g::util::BufferInitDescriptor { label: Some(label), usage, contents })
        };
        let style = p.style;
        let [sx, sy, sz] = p.chunk.delta;
        let [r, g, b] = style.excluded;
        let mut params = Params {
            camera: camera(&p.view, size, p.chunk.origin, false),
            delta: [sx, sy, sz, style.size_px],
            excluded: [r, g, b, 1.],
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
        let entry = match &p.material {
            Material::Rgb(colours) => {
                layouts.push(g::VertexBufferLayout {
                    array_stride: 16,
                    step_mode: g::VertexStepMode::Instance,
                    attributes: &rgb_attrs,
                });
                aux = Some(create("RGB", g::BufferUsages::VERTEX, bytemuck::cast_slice(colours)));
                if computed {
                    "splats"
                } else {
                    "sprites"
                }
            }
            Material::Stepped(swatches) => {
                lut = Some(palette(ctx, swatches));
                if computed {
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
                aux = Some(create("f32 display copies", g::BufferUsages::VERTEX, bytemuck::cast_slice(values)));
                if computed {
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
        let module = d.create_shader_module(g::ShaderModuleDescriptor {
            label: Some("LOD points"),
            source: g::ShaderSource::Wgsl(include_str!("../../../shaders/points.wgsl").into()),
        });
        let winners = visibility(ctx, self, &uniform, &points, &module);
        let mut entries = vec![buffer(0, &uniform)];
        if let Some(c) = &winners {
            // Inspect the winning centre and octahedral normal in place.
            entries.push(buffer(1, &points));
            entries.push(buffer(3, c));
        }
        if let Some(v) = &lut {
            entries.push(texture(4, v));
        }
        let format = g::TextureFormat::Rgba16Float;
        let linear = d
            .create_texture(&g::TextureDescriptor {
                label: Some("linear point colour"),
                size: targets.colour().size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: g::TextureDimension::D2,
                format,
                usage: g::TextureUsages::TEXTURE_BINDING | g::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let pipe = d.create_render_pipeline(&g::RenderPipelineDescriptor {
            label: Some(entry),
            layout: None,
            vertex: g::VertexState {
                module: &module,
                entry_point: Some(entry),
                buffers: &layouts,
                compilation_options: Default::default(),
            },
            fragment: Some(g::FragmentState {
                module: &module,
                entry_point: Some("shade"),
                targets: &[colour(format), colour(ID_FORMAT)],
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
        rp.set_vertex_buffer(0, points.slice(..));
        if let Some(extra) = &aux {
            rp.set_vertex_buffer(1, extra.slice(..));
        }
        rp.draw(0..6, 0..n);
        drop(rp);
        resolve(ctx, &linear, style.edl);
        ctx.stats.add_points(u64::from(n), p.total);
        Ok(())
    }
}
fn resolve(ctx: &mut PassContext<'_>, linear: &g::TextureView, edl: bool) {
    let d = ctx.device;
    let t = ctx.targets;
    let module = d.create_shader_module(g::ShaderModuleDescriptor {
        label: Some("LOD edl"),
        source: g::ShaderSource::Wgsl(include_str!("../../../shaders/edl.wgsl").into()),
    });
    let target = Some(g::ColorTargetState {
        format: t.colour_format(),
        blend: Some(g::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        write_mask: g::ColorWrites::ALL,
    });
    let pipe = d.create_render_pipeline(&g::RenderPipelineDescriptor {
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
    });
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
