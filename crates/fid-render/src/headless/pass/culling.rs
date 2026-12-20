//! Issue indirect indexed draws for visible 64-128 triangle meshlets.
use super::*;
use bytemuck::{Pod, Zeroable};
use fid_view_state::draw::{cross, dot, sub, unit, Point};
use std::{cell::RefCell, rc::Rc};

pub(in crate::headless) type Visibility = Rc<RefCell<Vec<(g::Buffer, Vec<u32>)>>>;

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct Cluster {
    sphere: [f32; 4],
    cone: [f32; 4],
    draw: [u32; 4],
}
fn bound(vertices: &[GpuVertex], first: usize) -> Cluster {
    let position = |v: &GpuVertex| [v.pos[0] as f64, v.pos[1] as f64, v.pos[2] as f64];
    let centre: Point =
        std::array::from_fn(|k| vertices.iter().map(|v| position(v)[k]).sum::<f64>() / vertices.len() as f64);
    let radius = vertices
        .iter()
        .map(|v| {
            let d = sub(position(v), centre);
            dot(d, d).sqrt() + f64::from((v.pos[3] * (v.normal[3] - 1.)).abs())
        })
        .fold(0., f64::max);
    let normals: Vec<_> = vertices
        .chunks_exact(3)
        .map(|tri| {
            let p = position(&tri[0]);
            unit(cross(sub(position(&tri[1]), p), sub(position(&tri[2]), p)))
        })
        .collect();
    let axis = unit(std::array::from_fn(|k| normals.iter().map(|n| n[k]).sum()));
    let cos = normals.iter().map(|&n| dot(n, axis)).fold(1., f64::min).clamp(0., 1.);
    let sine = if vertices.iter().any(|v| v.normal[3] > 1.) { 1. } else { (1. - cos * cos).sqrt() };
    Cluster {
        sphere: [centre[0] as f32, centre[1] as f32, centre[2] as f32, radius as f32 + 1e-6],
        cone: [axis[0] as f32, axis[1] as f32, axis[2] as f32, sine as f32 + 1e-6],
        draw: [first as u32, vertices.len() as u32, vertices[0].meta[0], 0],
    }
}

pub(super) fn record(
    ctx: &mut PassContext<'_>,
    surface: &Surface,
    uploads: &[Upload],
    pipelines: &[g::RenderPipeline; 2],
) {
    let d = ctx.device;
    let t = ctx.targets;
    let shader = d.create_shader_module(g::ShaderModuleDescriptor {
        label: Some("meshlets"),
        source: g::ShaderSource::Wgsl(include_str!("../../../shaders/meshlets.wgsl").into()),
    });
    let pipeline = |entry: &str| {
        d.create_compute_pipeline(&g::ComputePipelineDescriptor {
            label: Some(entry),
            module: &shader,
            entry_point: Some(entry),
            layout: None,
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let reduce = pipeline("reduce");
    let cull = pipeline("cull");
    let buffer = |name: &str, size: u64, usage| {
        d.create_buffer(&g::BufferDescriptor {
            label: Some(name),
            size,
            usage: g::BufferUsages::STORAGE | usage,
            mapped_at_creation: false,
        })
    };
    let w = t.width().div_ceil(8);
    let h = t.height().div_ceil(8);
    let hiz = buffer("coarse depth", u64::from(w * h) * 4, g::BufferUsages::empty());
    let bind = |pipe: &g::ComputePipeline, entries: &[g::BindGroupEntry<'_>]| {
        d.create_bind_group(&g::BindGroupDescriptor {
            label: Some("visibility"),
            layout: &pipe.get_bind_group_layout(0),
            entries,
        })
    };
    let group = bind(
        &reduce,
        &[
            g::BindGroupEntry { binding: 4, resource: hiz.as_entire_binding() },
            g::BindGroupEntry { binding: 5, resource: g::BindingResource::TextureView(t.depth_view()) },
        ],
    );
    let mut pass = ctx.encoder.begin_compute_pass(&Default::default());
    pass.set_pipeline(&reduce);
    pass.set_bind_group(0, &group, &[]);
    pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
    drop(pass);
    for (b, upload) in surface.draw.batches.iter().zip(uploads) {
        if !surface.indirect(upload) {
            continue;
        }
        let n = b.vertices.len() / 3;
        let groups = n.div_ceil(128);
        let clusters: Vec<_> = (0..groups)
            .map(|k| {
                let start = k * n / groups * 3;
                bound(&b.vertices[start..(k + 1) * n / groups * 3], start)
            })
            .collect();
        let bounds = d.create_buffer_init(&g::util::BufferInitDescriptor {
            label: Some("bounds"),
            contents: bytemuck::cast_slice(&clusters),
            usage: g::BufferUsages::STORAGE,
        });
        let draws = buffer("indirect", groups as u64 * 20, g::BufferUsages::INDIRECT);
        let hits = buffer("visible render IDs", groups as u64 * 4, g::BufferUsages::COPY_SRC);
        let entries: Vec<_> = [&upload.camera, &bounds, &draws, &hits, &hiz]
            .iter()
            .enumerate()
            .map(|(k, v)| g::BindGroupEntry { binding: k as u32, resource: v.as_entire_binding() })
            .collect();
        let group = bind(&cull, &entries);
        let mut pass = ctx.encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&cull);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups((groups as u32).div_ceil(64), 1, 1);
        drop(pass);
        let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
            label: Some("visible meshlets"),
            color_attachments: &[attachment(t.colour_view()), attachment(t.id_view())],
            depth_stencil_attachment: Some(g::RenderPassDepthStencilAttachment {
                view: t.depth_view(),
                depth_ops: Some(g::Operations { load: g::LoadOp::Load, store: g::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        upload.bind(&mut rp, d, pipelines);
        for k in 0..groups {
            rp.draw_indexed_indirect(&draws, k as u64 * 20);
        }
        drop(rp);
        surface.visibility.borrow_mut().push((hits, clusters.iter().map(|c| c.draw[1] / 3).collect()));
    }
}
