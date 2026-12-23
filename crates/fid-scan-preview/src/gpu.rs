//! One nominal upload, then bounded point batches. Assemble WGSL layouts
//! explicitly in little endian, with no Rust struct padding or pointer casts.
use crate::{
    command::{Input, Points},
    display::GpuDisplay,
    Error, PreviewField, Result,
};
use fid_geo_dist::{PseudoNormals, SignUndefined};
use fid_geo_index::PrimitiveBvh;
use fid_render::frame::graph::FrameGraph;
use fid_scan_cmp::{DevStatus, Method};
use std::sync::mpsc;
use wgpu::{util::DeviceExt, Buffer, BufferUsages as Usage, Device};

#[derive(Clone)]
pub(crate) struct Batch {
    pub count: u32,
    pub ramp: Buffer,
}
struct Tree {
    nodes: Vec<u8>,
    tris: Vec<u8>,
    origin: [f64; 3],
}
fn xyz(out: &mut Vec<u8>, p: [f64; 3], origin: [f64; 3]) -> Result<()> {
    for (v, o) in p.into_iter().zip(origin) {
        let f = (v - o) as f32;
        if !f.is_finite() {
            return Err(Error::InvalidInput);
        }
        out.extend_from_slice(&f.to_le_bytes());
    }
    Ok(())
}
fn pack_tree(input: &Input<'_>, limit: usize) -> Result<Tree> {
    let mesh = input.nominal;
    if mesh.triangle_count() > limit as u64 / 48 {
        return Err(Error::OOM);
    }
    let b = PrimitiveBvh::build(mesh, &(0..mesh.triangle_count()).collect::<Vec<_>>(), 1)
        .map_err(|_| Error::InvalidInput)?;
    if b.nodes().len() > limit / 32 {
        return Err(Error::OOM);
    }
    let bounds = b.bounds().map_err(|_| Error::InvalidInput)?;
    let origin = std::array::from_fn(|i| bounds.min()[i] * 0.5 + bounds.max()[i] * 0.5);
    let mut nodes = Vec::with_capacity(b.nodes().len() * 32);
    for node in b.nodes() {
        xyz(&mut nodes, node.aabb().min(), origin)?;
        nodes.extend_from_slice(&node.left_or_first().to_le_bytes());
        xyz(&mut nodes, node.aabb().max(), origin)?;
        nodes.extend_from_slice(&u32::from(node.count()).to_le_bytes());
    }
    let borders = (mesh.facts().boundary_edges > 0)
        .then(|| PseudoNormals::of_surface(mesh))
        .transpose()
        .map_err(|_| Error::InvalidInput)?;
    let mut tris = Vec::with_capacity(b.prim_order().len() * 48);
    for &i in b.prim_order() {
        let [a, b, c] = mesh.triangle(u64::from(i)).ok_or(Error::InvalidInput)?;
        for (v, w) in [(a, b), (b, c), (c, a)] {
            xyz(&mut tris, mesh.vertex(v).ok_or(Error::InvalidInput)?, origin)?;
            let edge = borders
                .as_ref()
                .and_then(|s| s.edge(v, w))
                .is_some_and(|e| e.feature.status == Some(SignUndefined::Boundary));
            tris.extend_from_slice(&f32::from(u8::from(edge)).to_le_bytes());
        }
    }
    Ok(Tree { nodes, tris, origin })
}

fn pack_points(input: &Input<'_>, origin: [f64; 3], start: u32, count: u32) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(count as usize * 32);
    for k in start..start + count {
        // The same index for all batches and both paths, including a capped LOD.
        let i = (u128::from(k) * u128::from(input.total) / u128::from(input.count)) as u64;
        let (p, n) = match &input.actual {
            Points::Mesh(m) => (m.vertex(i), m.vertex_attrs().normal_at(i)),
            Points::Cloud(c) => (
                c.data.point(i),
                match &c.sparse {
                    Some(n) => n.vectors.get(i as usize).copied().flatten(),
                    None => c.data.attributes().normal_at(i),
                },
            ),
        };
        let p = input.alignment.apply_point(&p.ok_or(Error::InvalidInput)?).map_err(|_| Error::InvalidInput)?;
        xyz(&mut bytes, p, origin)?;
        bytes.extend_from_slice(&1f32.to_le_bytes());
        let normal = n.map(|v| input.alignment.apply_dir(&v)).transpose().map_err(|_| Error::InvalidInput)?;
        xyz(&mut bytes, normal.unwrap_or([0.; 3]), [0.; 3])?;
        bytes.extend_from_slice(&f32::from(u8::from(normal.is_some())).to_le_bytes());
    }
    Ok(bytes)
}
pub(crate) fn upload(device: &Device, bytes: &[u8], usage: Usage) -> Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("preview input"),
        contents: bytes,
        usage,
    })
}
pub(crate) fn bind(device: &Device, layout: &wgpu::BindGroupLayout, buffers: &[&Buffer]) -> wgpu::BindGroup {
    let entries = buffers
        .iter()
        .enumerate()
        .map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() })
        .collect::<Vec<_>>();
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("preview bindings"), layout, entries: &entries })
}

pub(crate) fn checked<T>(device: &Device, run: impl FnOnce() -> Result<T>) -> Result<T> {
    device.push_error_scope(wgpu::ErrorFilter::Internal);
    device.push_error_scope(wgpu::ErrorFilter::Validation);
    device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let result = run();
    let oom = pollster::block_on(device.pop_error_scope());
    let validation = pollster::block_on(device.pop_error_scope());
    let internal = pollster::block_on(device.pop_error_scope());
    if oom.is_some() {
        return Err(Error::OOM);
    }
    if validation.is_some() || internal.is_some() {
        return Err(Error::DEVICE_LOST);
    }
    result
}

fn dispatch(graph: &FrameGraph, input: &Input<'_>, readable: bool) -> Result<Vec<Batch>> {
    let device = graph.device();
    let limits = device.limits();
    let cap = (limits.max_storage_buffer_binding_size / 32)
        .min(limits.max_compute_workgroups_per_dimension.saturating_mul(64));
    if cap == 0 || limits.max_storage_buffers_per_shader_stage < 4 || limits.max_compute_invocations_per_workgroup < 64
    {
        return Err(Error::NO_ADAPTER);
    }
    let tree = pack_tree(input, limits.max_storage_buffer_binding_size as usize)?;
    checked(device, || {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("surface preview"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/preview.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("surface preview"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let layout = pipeline.get_bind_group_layout(0);
        let nodes = upload(device, &tree.nodes, Usage::STORAGE);
        let triangles = upload(device, &tree.tris, Usage::STORAGE);
        let cfg = [
            input.params.max_distance as f32,
            input.params.max_angle.cos() as f32,
            f32::from(u8::from(input.params.method == Method::Normal)),
            0.,
        ];
        let params = upload(device, &cfg.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>(), Usage::UNIFORM);
        let mut batches = Vec::new();
        let mut start = 0;
        while start < input.count {
            let count = (input.count - start).min(cap);
            let points = upload(device, &pack_points(input, tree.origin, start, count)?, Usage::STORAGE);
            let ramp = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("signed LUT coordinate and validity alpha"),
                size: u64::from(count) * 8,
                usage: if readable { Usage::STORAGE | Usage::COPY_SRC } else { Usage::STORAGE },
                mapped_at_creation: false,
            });
            let group = bind(device, &layout, &[&nodes, &triangles, &points, &ramp, &params]);
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(count.div_ceil(64), 1, 1);
            }
            graph.queue().submit([encoder.finish()]);
            batches.push(Batch { count, ramp });
            start += count;
        }
        Ok(batches)
    })
}

pub(crate) fn display(graph: &FrameGraph, input: &Input<'_>) -> Result<GpuDisplay> {
    Ok(GpuDisplay { batches: dispatch(graph, input, false)?, count: input.count })
}

pub(crate) fn readback(graph: &FrameGraph, input: &Input<'_>) -> Result<PreviewField> {
    let batches = dispatch(graph, input, true)?;
    let device = graph.device();
    checked(device, || {
        let size = u64::from(input.count) * 8;
        let colour_readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("explicit preview readback"),
            size,
            usage: Usage::COPY_DST | Usage::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut offset = 0;
        for b in batches {
            let n = u64::from(b.count) * 8;
            encoder.copy_buffer_to_buffer(&b.ramp, 0, &colour_readback, offset, n);
            offset += n;
        }
        graph.queue().submit([encoder.finish()]);
        let (tx, rx) = mpsc::channel();
        colour_readback.map_async(wgpu::MapMode::Read, .., move |r| {
            let _ = tx.send(r);
        });
        device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).map_err(|_| Error::DEVICE_LOST)?;
        rx.recv().map_err(|_| Error::DEVICE_LOST)?.map_err(|_| Error::DEVICE_LOST)?;
        let mut values = Vec::with_capacity(input.count as usize);
        let mut status = Vec::with_capacity(input.count as usize);
        let mapped = colour_readback.get_mapped_range(..);
        for pixel in mapped.chunks_exact(8) {
            let (coord, alpha) = pixel.split_at(4);
            let channel = |b: &[u8]| b.try_into().map(f32::from_le_bytes).map_err(|_| Error::DEVICE_LOST);
            let value = channel(coord)? * input.params.max_distance as f32;
            if !value.is_finite() {
                return Err(Error::DEVICE_LOST);
            }
            values.push(value);
            status.push(if channel(alpha)? > 0.0 { DevStatus::Valid } else { DevStatus::NoMatch });
        }
        drop(mapped);
        colour_readback.unmap();
        Ok(PreviewField {
            values,
            status,
            params: input.params,
            actual_digest: input.actual_digest,
            nominal_digest: input.nominal_digest,
        })
    })
}
