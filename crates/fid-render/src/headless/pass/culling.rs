//! Issue indirect indexed draws for visible 64-128 triangle meshlets.
use super::*;
use bytemuck::{Pod, Zeroable};
use fid_view_state::draw::{cross, dot, sub, unit, Point};
use std::{cell::RefCell, rc::Rc};

pub(in crate::headless) type Visibility = Rc<RefCell<Vec<(g::Buffer, Vec<u32>)>>>;

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct Cluster {
    pub(super) sphere: [f32; 4],
    pub(super) cone: [f32; 4],
    pub(super) draw: [u32; 4],
}

pub(super) fn build_clusters(vertices: &[GpuVertex]) -> std::sync::Arc<[Cluster]> {
    let n = vertices.len() / 3;
    let groups = n.div_ceil(128);
    let mut out = Vec::with_capacity(groups);
    for k in 0..groups {
        let start = k * n / groups * 3;
        let end = (k + 1) * n / groups * 3;
        out.push(bound(&vertices[start..end], start));
    }
    out.into()
}

fn bound(vertices: &[GpuVertex], first: usize) -> Cluster {
    let position = |v: &GpuVertex| [v.pos[0] as f64, v.pos[1] as f64, v.pos[2] as f64];
    let len = vertices.len() as f64;
    let mut sum = [0.0_f64; 3];
    let mut exaggerated = false;
    for v in vertices {
        let p = position(v);
        sum[0] += p[0];
        sum[1] += p[1];
        sum[2] += p[2];
        exaggerated |= v.normal[3] > 1.;
    }
    let centre: Point = [sum[0] / len, sum[1] / len, sum[2] / len];
    let mut radius = 0.0_f64;
    for v in vertices {
        let d = sub(position(v), centre);
        let r = dot(d, d).sqrt() + f64::from((v.pos[3] * (v.normal[3] - 1.)).abs());
        radius = radius.max(r);
    }
    let mut axis_sum = [0.0_f64; 3];
    let mut stack_normals = [[0.0_f64; 3]; 128];
    let tri_count = vertices.len() / 3;
    let use_stack = !exaggerated && tri_count <= stack_normals.len();
    for (idx, tri) in vertices.as_chunks::<3>().0.iter().enumerate() {
        let p = position(&tri[0]);
        let n = unit(cross(sub(position(&tri[1]), p), sub(position(&tri[2]), p)));
        axis_sum[0] += n[0];
        axis_sum[1] += n[1];
        axis_sum[2] += n[2];
        if use_stack {
            stack_normals[idx] = n;
        }
    }
    let axis = unit(axis_sum);
    let sine = if exaggerated {
        1.
    } else {
        let cos = if use_stack {
            stack_normals[..tri_count].iter().map(|&n| dot(n, axis)).fold(1., f64::min).clamp(0., 1.)
        } else {
            vertices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|tri| {
                    let p = position(&tri[0]);
                    let n = unit(cross(sub(position(&tri[1]), p), sub(position(&tri[2]), p)));
                    dot(n, axis)
                })
                .fold(1., f64::min)
                .clamp(0., 1.)
        };
        (1. - cos * cos).sqrt()
    };
    Cluster {
        sphere: [centre[0] as f32, centre[1] as f32, centre[2] as f32, radius as f32 + 1e-6],
        cone: [axis[0] as f32, axis[1] as f32, axis[2] as f32, sine as f32 + 1e-6],
        draw: [first as u32, vertices.len() as u32, vertices[0].meta[0], 0],
    }
}

/// Returns whether indirect cluster draws may be submitted via
/// `RenderPass::multi_draw_indexed_indirect`.
///
/// Work around an upstream `wgpu-core 27.0.3` D3D12 indirect-validation stride bug:
/// `indirect_validation/draw.rs` allocates 32-byte entries on `Backend::Dx12`
/// (20-byte `DrawIndexedIndirectArgs` + 12-byte D3D12 special constants), while
/// `command/render.rs::multi_draw_indirect` asserts 20-byte spacing whenever
/// `count > 1`, panicking on both hardware DX12 and Windows WARP
/// (`Backend::Software` backed by `wgpu::Backend::Dx12`).
pub(super) fn use_multi_draw_indexed_indirect(backend: g::Backend, groups: usize) -> bool {
    groups > 1 && backend != g::Backend::Dx12
}

pub(super) fn record(
    ctx: &mut PassContext<'_>,
    surface: &Surface,
    cache: &mut PassCache,
    uploads: &[Upload],
    pipelines: &[g::RenderPipeline; 2],
) {
    let d = ctx.device;
    let t = ctx.targets;
    let (reduce, cull) = cache.cull_pipelines(d);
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
    let hiz = cache.hiz(d, u64::from(w * h) * 4);
    let max_n = uploads.iter().filter(|u| surface.indirect(u)).map(|u| u.n).max().unwrap_or(0);
    let index_buf = cache.indirect_index(d, max_n);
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
        let clusters = cache.clusters_for(b.cluster_key, &b.vertices);
        let groups = clusters.len();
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
        rp.set_index_buffer(index_buf.slice(..), g::IndexFormat::Uint32);
        if use_multi_draw_indexed_indirect(surface.wgpu_backend, groups) {
            rp.multi_draw_indexed_indirect(&draws, 0, groups as u32);
        } else {
            for k in 0..groups {
                rp.draw_indexed_indirect(&draws, k as u64 * 20);
            }
        }
        drop(rp);
        surface.visibility.borrow_mut().push((hits, clusters.iter().map(|c| c.draw[1] / 3).collect()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tri_verts(tris: usize, exaggeration: f32) -> Vec<GpuVertex> {
        let mut out = Vec::with_capacity(tris * 3);
        for i in 0..tris {
            let x = i as f32 * 0.01;
            let tilt = ((i % 7) as f32 - 3.0) * 0.001;
            let pts = [[x, 0.0, 0.0], [x + 0.008, 0.0, tilt], [x + 0.004, 0.007, 0.0]];
            for p in pts {
                out.push(GpuVertex {
                    pos: [p[0], p[1], p[2], 0.002],
                    normal: [0.0, 0.0, 1.0, exaggeration],
                    rgb: [0.5, 0.5, 0.5, 1.0],
                    meta: [77, i as u32, 0, 0],
                    coord: [0.0; 4],
                });
            }
        }
        out
    }

    #[test]
    fn bound_encloses_vertices_and_normal_cone_stack_and_fallback() {
        for (tris, exag) in [(1, 1.0), (128, 1.0), (130, 1.0), (64, 5.0)] {
            let verts = tri_verts(tris, exag);
            let c = bound(&verts, 12);
            assert_eq!(c.draw, [12, (tris * 3) as u32, 77, 0]);
            let centre = [c.sphere[0] as f64, c.sphere[1] as f64, c.sphere[2] as f64];
            let radius = c.sphere[3] as f64;
            for v in &verts {
                let p = [v.pos[0] as f64, v.pos[1] as f64, v.pos[2] as f64];
                let d = sub(p, centre);
                let req = dot(d, d).sqrt() + f64::from((v.pos[3] * (v.normal[3] - 1.0)).abs());
                assert!(req <= radius + 1e-5, "vertex outside sphere for tris={tris}, exag={exag}");
            }
            if exag > 1.0 {
                assert!(c.cone[3] >= 1.0);
            } else {
                let axis = [c.cone[0] as f64, c.cone[1] as f64, c.cone[2] as f64];
                let sin_v = (c.cone[3] as f64 - 1e-6).clamp(0.0, 1.0);
                let min_cos = (1.0 - sin_v * sin_v).max(0.0).sqrt();
                for tri in verts.as_chunks::<3>().0 {
                    let p0 = [tri[0].pos[0] as f64, tri[0].pos[1] as f64, tri[0].pos[2] as f64];
                    let p1 = [tri[1].pos[0] as f64, tri[1].pos[1] as f64, tri[1].pos[2] as f64];
                    let p2 = [tri[2].pos[0] as f64, tri[2].pos[1] as f64, tri[2].pos[2] as f64];
                    let n = unit(cross(sub(p1, p0), sub(p2, p0)));
                    assert!(dot(n, axis) + 1e-4 >= min_cos, "normal outside cone for tris={tris}");
                }
            }
        }
    }

    #[test]
    fn pass_cache_clusters_reuse_invalidation_and_bounded_eviction() {
        let mut cache = PassCache::default();
        let verts_a = tri_verts(200, 1.0);
        let verts_b = tri_verts(200, 4.0);
        let d_a = Digest::from_bytes([1u8; 32]);
        let d_b = Digest::from_bytes([2u8; 32]);

        let first = cache.clusters_for(Some((d_a, false, 0)), &verts_a);
        let hit = cache.clusters_for(Some((d_a, false, 0)), &verts_a);
        assert!(std::sync::Arc::ptr_eq(&first, &hit), "expected Arc cache hit on identical key");
        assert_eq!(first.len(), 2);

        // Changing control flag, batch ordinal, or digest must miss and build fresh clusters.
        let diff_ctrl = cache.clusters_for(Some((d_a, true, 0)), &verts_a);
        assert!(!std::sync::Arc::ptr_eq(&first, &diff_ctrl));
        let diff_ord = cache.clusters_for(Some((d_a, false, 1)), &verts_a);
        assert!(!std::sync::Arc::ptr_eq(&first, &diff_ord));
        let diff_digest = cache.clusters_for(Some((d_b, false, 0)), &verts_b);
        assert!(!std::sync::Arc::ptr_eq(&first, &diff_digest));
        assert!(diff_digest[0].cone[3] >= 1.0);

        // Unkeyed batches bypass cache safely without error.
        let unkeyed = cache.clusters_for(None, &verts_a);
        assert_eq!(&*unkeyed, &*first);

        // Bounded eviction at 64 entries prevents unbounded growth.
        for i in 0u32..80 {
            let mut bytes = [0u8; 32];
            bytes[..4].copy_from_slice(&i.to_le_bytes());
            let _ = cache.clusters_for(Some((Digest::from_bytes(bytes), false, 0)), &verts_a);
        }
        assert!(cache.meshlet_clusters.len() <= 64);
    }

    #[test]
    fn use_multi_draw_indexed_indirect_excludes_dx12_and_trivial_counts() {
        for groups in [0usize, 1, 2, 16] {
            assert!(
                !use_multi_draw_indexed_indirect(g::Backend::Dx12, groups),
                "DX12 (hardware and Windows WARP) must fall back to per-cluster draw_indexed_indirect"
            );
        }
        for backend in [g::Backend::Vulkan, g::Backend::Metal, g::Backend::Gl, g::Backend::BrowserWebGpu] {
            assert!(!use_multi_draw_indexed_indirect(backend, 0));
            assert!(!use_multi_draw_indexed_indirect(backend, 1));
            assert!(use_multi_draw_indexed_indirect(backend, 2));
            assert!(use_multi_draw_indexed_indirect(backend, 16));
        }
    }
}
