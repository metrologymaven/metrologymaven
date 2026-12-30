//! Stable chunk-local vertex and uniform packing.
use super::*;
use crate::shade::clipr;
use bytemuck::{Pod, Zeroable};
use fid_view_state::{draw::*, state::Projection};

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(super) struct GpuVertex {
    pub pos: [f32; 4],    // local position, deviation
    pub normal: [f32; 4], // normal, exaggeration
    pub rgb: [f32; 4],
    pub meta: [u32; 4],  // render ID, primitive, mode, feature-edge bit mask
    pub coord: [f32; 4], // barycentrics or point size
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct Uniform {
    pub eye_offset: [f32; 4],
    pub right: [f32; 4],
    pub up: [f32; 4],
    pub forward: [f32; 4],
    pub projection: [f32; 4],
    pub screen: [f32; 4],
    pub planes: [[f32; 4]; 8],
}
pub(super) struct Batch {
    pub camera: Uniform,
    pub vertices: Vec<GpuVertex>,
    pub points: bool,
    pub cluster_key: Option<(Digest, bool, u32)>,
}
pub(super) struct Draw {
    pub batches: Vec<Batch>,
    pub caps: Vec<Vec<Batch>>,
    pub stats: ShadeStats,
    pub points: u64,
    pub points_total: u64,
    pub transparent: bool,
}
fn vector(p: Point, w: f32) -> [f32; 4] {
    [p[0] as f32, p[1] as f32, p[2] as f32, w]
}
pub(crate) fn camera(view: &ViewState, size: [u32; 2], origin: Point, control: bool) -> Uniform {
    let c = view.camera;
    let forward = unit(sub(c.target_m, c.eye_m));
    let right = unit(cross(forward, c.up));
    let up = cross(right, forward);
    let [w, h] = size.map(|v| v as f32);
    let (scale, persp) = match c.projection {
        Projection::Perspective { fov_y_rad } => (1.0 / (fov_y_rad * 0.5).tan(), 1.0),
        Projection::Ortho { height_m } => (2.0 / height_m, 0.0),
    };
    let mut planes = [[0., 0., 0., 1.]; 8];
    for (out, plane) in planes.iter_mut().zip(&view.clips) {
        *out = clipr::local_plane(plane, origin);
    }
    let eye_offset = if control { c.eye_m.map(|v| -(v as f32)) } else { prec::relative(origin, c.eye_m) };
    Uniform {
        eye_offset: [eye_offset[0], eye_offset[1], eye_offset[2], 0.],
        right: vector(right, 0.),
        up: vector(up, 0.),
        forward: vector(forward, 0.),
        projection: [scale as f32 * h / w, scale as f32, c.near_m as f32, c.far_m as f32],
        screen: [w, h, persp, view.clips.len() as f32],
        planes,
    }
}
fn colour(c: Rgb, a: f64) -> Result<[f32; 4], HeadlessError> {
    if c.iter().any(|v| !v.is_finite()) {
        return Err(HeadlessError::InvalidGeometry);
    }
    Ok([c[0], c[1], c[2], a as f32])
}
fn origin(points: impl Iterator<Item = Point>) -> Result<Point, HeadlessError> {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in points {
        for i in 0..3 {
            if !p[i].is_finite() {
                return Err(HeadlessError::NonFiniteVertex);
            }
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    Ok(std::array::from_fn(|i| lo[i] * 0.5 + hi[i] * 0.5))
}

pub(super) fn prepare(
    scene: &Scene,
    view: &ViewState,
    size: [u32; 2],
    opts: Options,
    studio_ggx: bool,
    edges: &mut EdgeCache,
) -> Result<Draw, HeadlessError> {
    let mut draw = Draw {
        batches: vec![],
        caps: vec![],
        stats: ShadeStats::default(),
        points: 0,
        points_total: 0,
        transparent: false,
    };
    for mesh in &scene.meshes {
        draw.stats.tri_total += mesh.triangles.len() as u64;
        let alpha = opacity(view, mesh.entity);
        if alpha == 0.0 || mesh.triangles.is_empty() {
            continue;
        }
        draw.transparent |= alpha < 1.;
        if !(1..=500).contains(&mesh.exaggeration) {
            return Err(HeadlessError::InvalidGeometry);
        }
        if mesh.exaggeration > 1 {
            draw.stats.exaggerated = Some(mesh.exaggeration);
        }
        let centre = origin(mesh.vertices.iter().map(|v| v.position))?;
        if let Some(id) = mesh.cap_id {
            caps(mesh, view, size, id, &mut draw)?;
        }
        let mode = mesh.mode;
        let shader_mode = match (mode, studio_ggx) {
            (MeshDisplayMode::Shaded, true) => 9u32,
            (MeshDisplayMode::ShadedEdges, true) => 10u32,
            _ => mode as u32,
        };
        let features = if matches!(mode, MeshDisplayMode::ShadedEdges | MeshDisplayMode::HiddenLine) {
            edges.features(mesh)?
        } else {
            &[]
        };
        let mesh_digest = if alpha == 1.0 && mesh.triangles.len() >= 128 { Some(mesh.digest()) } else { None };
        let mut batch_ord: Option<u32> = Some(0);
        let mut next_key = || {
            let d = mesh_digest?;
            let ord = batch_ord?;
            batch_ord = ord.checked_add(1);
            Some((d, opts.absolute_f32_control, ord))
        };
        let mut verts = Vec::with_capacity(mesh.triangles.len().saturating_mul(3).min(196_608));
        let mut current = centre;
        let mut groups = Vec::with_capacity(16);
        for t in &mesh.triangles {
            let tri = mesh.triangle(t).ok_or(HeadlessError::InvalidGeometry)?;
            let tri_rgb = colour(t.colour, alpha)?;
            let mask = if mode == MeshDisplayMode::Wireframe {
                0b111
            } else if features.is_empty() {
                0
            } else {
                let mut m = 0u32;
                for k in 0..3 {
                    let a = t.corners[(k + 1) % 3];
                    let b = t.corners[(k + 2) % 3];
                    let pair = if a <= b { [a, b] } else { [b, a] };
                    if features.binary_search(&pair).is_ok() {
                        m |= 1 << k;
                    }
                }
                m
            };
            // Subdivision changes only the chunk-local coordinates. Carry the
            // original triangle's barycentrics through every split so its
            // three edge bits never describe internal subdivision seams.
            groups.clear();
            groups.push((tri, [[1.0_f32, 0., 0.], [0., 1., 0.], [0., 0., 1.]]));
            let mut subdivisions = 0usize;
            while let Some((triangle, bary)) = groups.pop() {
                let mut p = triangle.map(|v| v.position);
                if p.iter().any(|&v| sub(v, current).iter().any(|x| x.abs() > 1.)) {
                    let mid = origin(p.into_iter())?;
                    if p.iter().any(|&v| sub(v, mid).iter().any(|x| x.abs() > 1.)) {
                        subdivisions += 1;
                        if groups.len() > 128 || subdivisions > 16384 {
                            return Err(HeadlessError::MeshTooLarge);
                        }
                        let mut m = triangle;
                        for i in 0..3 {
                            let a = triangle[i];
                            let b = triangle[(i + 1) % 3];
                            m[i] = Vertex {
                                position: std::array::from_fn(|k| a.position[k] * 0.5 + b.position[k] * 0.5),
                                normal: unit(std::array::from_fn(|k| a.normal[k] + b.normal[k])),
                                deviation_m: (a.deviation_m + b.deviation_m) * 0.5,
                            };
                        }
                        let [a, b, c] = triangle;
                        let [u, v, w] = bary;
                        let mid = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|i| (a[i] + b[i]) * 0.5);
                        let (uv, vw, wu) = (mid(u, v), mid(v, w), mid(w, u));
                        groups.extend([
                            ([a, m[0], m[2]], [u, uv, wu]),
                            ([m[0], b, m[1]], [uv, v, vw]),
                            ([m[2], m[1], c], [wu, vw, w]),
                            (m, [uv, vw, wu]),
                        ]);
                        continue;
                    }
                    if !verts.is_empty() {
                        draw.batches.push(Batch {
                            camera: camera(view, size, current, opts.absolute_f32_control),
                            vertices: std::mem::take(&mut verts),
                            points: false,
                            cluster_key: next_key(),
                        });
                    }
                    current = mid;
                }
                if verts.len() >= 196608 {
                    draw.batches.push(Batch {
                        camera: camera(view, size, current, opts.absolute_f32_control),
                        vertices: std::mem::take(&mut verts),
                        points: false,
                        cluster_key: next_key(),
                    });
                }
                if !opts.absolute_f32_control {
                    p = p.map(|v| sub(v, current));
                }
                for (k, v) in triangle.iter().enumerate() {
                    if !v.deviation_m.is_finite() || v.normal.iter().any(|x| !x.is_finite()) {
                        return Err(HeadlessError::NonFiniteVertex);
                    }
                    let mut coord = [0.; 4];
                    coord[..3].copy_from_slice(&bary[k]);
                    verts.push(GpuVertex {
                        pos: vector(p[k], v.deviation_m as f32),
                        normal: vector(v.normal, mesh.exaggeration as f32),
                        rgb: tri_rgb,
                        meta: [t.id[0], t.id[1], shader_mode, mask],
                        coord,
                    });
                }
            }
            draw.stats.tri_displayed += 1;
        }
        if !verts.is_empty() {
            draw.batches.push(Batch {
                camera: camera(view, size, current, opts.absolute_f32_control),
                vertices: verts,
                points: false,
                cluster_key: next_key(),
            });
        }
    }
    for (entity, points) in &scene.points {
        draw.points_total = draw.points_total.saturating_add(points.len() as u64);
        let alpha = opacity(view, *entity);
        if alpha == 0. {
            continue;
        }
        draw.transparent |= alpha < 1.;
        let positions: Vec<_> = points.iter().map(|p| p.position).collect();
        let mut start = 0;
        for chunk in prec::chunks(&positions)? {
            let mut vertices = Vec::with_capacity(chunk.offsets.len());
            for (d, p) in chunk.offsets.iter().zip(&points[start..]) {
                let pos = if opts.absolute_f32_control { vector(p.position, 0.) } else { [d[0], d[1], d[2], 0.] };
                vertices.push(GpuVertex {
                    pos,
                    normal: [0., 0., 1., 1.],
                    rgb: colour(p.colour, alpha)?,
                    meta: [p.id[0], p.id[1], 7, 0],
                    coord: [0., 0., 0., f32::from(p.size_px)],
                });
            }
            draw.points += vertices.len() as u64;
            start += vertices.len();
            draw.batches.push(Batch {
                camera: camera(view, size, chunk.origin, opts.absolute_f32_control),
                vertices,
                points: true,
                cluster_key: None,
            });
        }
    }
    if draw.transparent {
        order_translucent(&mut draw.batches)?;
    }
    Ok(draw)
}

// Greater depth wins. At equal depth hardware keeps the first passing
// primitive, hence draw in ascending (render ID, sub-ID) order. Retain
// chunk-local coordinates even when ranges from two chunks interleave.
fn order_translucent(batches: &mut Vec<Batch>) -> Result<(), HeadlessError> {
    let (alpha, mut ordered): (Vec<_>, Vec<_>) =
        std::mem::take(batches).into_iter().partition(|b| b.vertices.first().is_some_and(|v| v.rgb[3] < 1.));
    let mut order = Vec::new();
    for (i, b) in alpha.iter().enumerate() {
        let step = if b.points { 1 } else { 3 };
        for j in (0..b.vertices.len()).step_by(step) {
            let [id, sub, ..] = b.vertices[j].meta;
            order.push(((id, sub), i, j, step));
        }
    }
    order.sort_unstable();
    let mut previous = None;
    for (_, i, j, step) in order {
        let b = &alpha[i];
        if previous != Some(i) {
            ordered.push(Batch { points: b.points, camera: b.camera, vertices: vec![], cluster_key: None });
            previous = Some(i);
        }
        let chunk = b.vertices.get(j..j + step).ok_or(HeadlessError::InvalidGeometry)?;
        ordered.last_mut().ok_or(HeadlessError::InvalidGeometry)?.vertices.extend_from_slice(chunk);
    }
    *batches = ordered;
    Ok(())
}

fn caps(mesh: &Mesh, view: &ViewState, size: [u32; 2], id: u32, draw: &mut Draw) -> Result<(), HeadlessError> {
    let mut fan = Vec::with_capacity(16);
    for (index, plane) in view.clips.iter().enumerate() {
        let mut segments = Vec::new();
        for tri in &mesh.triangles {
            let p = mesh.triangle(tri).ok_or(HeadlessError::InvalidGeometry)?.map(|v| v.position);
            let d = p.map(|v| dot(v, plane.normal) - plane.offset_m);
            let mut crossing = [[0.0_f64; 3]; 3];
            let mut cross_n = 0usize;
            for i in 0..3 {
                let j = (i + 1) % 3;
                if (d[i] >= 0.) != (d[j] >= 0.) {
                    let t = d[i] / (d[i] - d[j]);
                    crossing[cross_n] = std::array::from_fn(|k| p[i][k] + t * (p[j][k] - p[i][k]));
                    cross_n += 1;
                }
            }
            if cross_n == 2 {
                segments.push([crossing[0], crossing[1]]);
            }
        }
        if segments.is_empty() {
            continue;
        }
        let centre = origin(segments.iter().flatten().copied())?;
        let distance = dot(plane.normal, centre) - plane.offset_m;
        let anchor = std::array::from_fn(|k| centre[k] - distance * plane.normal[k]);
        // Keep every fan of the same cut in ONE stencil parity operation,
        // even when it spans chunks with separate f64 origins.
        let mut batches = Vec::new();
        let mut current = centre;
        let mut vertices = Vec::with_capacity(segments.len().saturating_mul(3).min(196_608));
        let mut flush = |at, vertices: &mut Vec<GpuVertex>| {
            if !vertices.is_empty() {
                let mut c = camera(view, size, at, false);
                c.planes[index] = [0., 0., 0., 1.];
                batches.push(Batch { camera: c, vertices: std::mem::take(vertices), points: false, cluster_key: None });
            }
        };
        for [a, b] in segments {
            fan.clear();
            fan.push([anchor, a, b]);
            let mut subdivisions = 0;
            while let Some(triangle) = fan.pop() {
                let fits = |origin| triangle.iter().all(|&p| sub(p, origin).iter().all(|x| x.abs() <= 1.));
                if !fits(current) {
                    let mid = origin(triangle.into_iter())?;
                    if !fits(mid) {
                        subdivisions += 1;
                        if fan.len() > 128 || subdivisions > 16384 {
                            return Err(HeadlessError::MeshTooLarge);
                        }
                        let [a, b, c] = triangle;
                        let half = |x: Point, y: Point| std::array::from_fn(|k| x[k] * 0.5 + y[k] * 0.5);
                        let (ab, bc, ca) = (half(a, b), half(b, c), half(c, a));
                        fan.extend([[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]);
                        continue;
                    }
                    flush(current, &mut vertices);
                    current = mid;
                }
                if vertices.len() >= 196608 {
                    flush(current, &mut vertices);
                }
                for p in triangle {
                    vertices.push(GpuVertex {
                        pos: vector(sub(p, current), 0.),
                        normal: vector(plane.normal, 1.),
                        rgb: [1.; 4],
                        meta: [id, plane.id, 8, 0],
                        coord: [0.; 4],
                    });
                }
            }
        }
        flush(current, &mut vertices);
        draw.caps.push(batches);
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use fid_uuid::Uuid;
    use fid_view_state::state::{default_view_state, ClipPlane, TransparencyEntry};

    fn wedge(mode: MeshDisplayMode, angle_deg: f64, scale: f64) -> Mesh {
        let rad = angle_deg.to_radians();
        Mesh {
            entity: Uuid::from_u128(42),
            vertices: vec![
                Vertex::at([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
                Vertex::at([scale, 0.0, 0.0], [0.0, 0.0, 1.0]),
                Vertex::at([0.5 * scale, scale, 0.0], [0.0, 0.0, 1.0]),
                Vertex::at([0.5 * scale, -scale * rad.cos(), scale * rad.sin()], [0.0, rad.sin(), rad.cos()]),
            ],
            triangles: vec![
                Triangle { id: [10, 1], corners: [0, 1, 2], colour: [0.4, 0.5, 0.6] },
                Triangle { id: [10, 0], corners: [1, 0, 3], colour: [0.4, 0.5, 0.6] },
            ],
            mode,
            cap_id: Some(99),
            exaggeration: 1,
        }
    }

    #[test]
    fn prepare_edge_masks_subdivision_caps_and_translucent_order() {
        let mut cache = EdgeCache::default();
        let mut view = default_view_state(128, 128);
        view.clips.push(ClipPlane { id: 1, normal: [1.0, 0.0, 0.0], offset_m: 0.4 });
        let opts = Options::default();

        // Shaded skips feature lookup (mask == 0), Wireframe sets all 3 edge bits (0b111),
        // ShadedEdges sets only sharp/boundary edges (smooth 20 deg shared edge [0,1] excluded).
        for (mode, expected_mask) in [
            (MeshDisplayMode::Shaded, 0u32),
            (MeshDisplayMode::Wireframe, 0b111),
            (MeshDisplayMode::ShadedEdges, 0b011),
        ] {
            let scene = Scene { meshes: vec![wedge(mode, 20.0, 0.8)], points: vec![] };
            let draw = prepare(&scene, &view, [128, 128], opts, false, &mut cache).unwrap();
            assert_eq!(draw.stats.tri_displayed, 2);
            assert_eq!(draw.batches.len(), 1);
            assert_eq!(draw.batches[0].vertices.len(), 6);
            assert_eq!(draw.batches[0].vertices[0].meta[2], mode as u32);
            assert_eq!(draw.batches[0].vertices[0].meta[3], expected_mask);
            assert_eq!(draw.caps.len(), 1);
            assert!(!draw.caps[0].is_empty());

            // Studio GGX maps Shaded -> 9u and ShadedEdges -> 10u, leaving Wireframe -> 2u intact.
            let draw_ggx = prepare(&scene, &view, [128, 128], opts, true, &mut cache).unwrap();
            let expected_ggx_mode = match mode {
                MeshDisplayMode::Shaded => 9u32,
                MeshDisplayMode::ShadedEdges => 10u32,
                other => other as u32,
            };
            assert_eq!(draw_ggx.batches[0].vertices[0].meta[2], expected_ggx_mode);
        }

        // Oversized triangle (> 2m extent) triggers subdivision while preserving barycentric sum == 1.
        let big = Scene { meshes: vec![wedge(MeshDisplayMode::Wireframe, 45.0, 4.0)], points: vec![] };
        let draw_big = prepare(&big, &view, [128, 128], opts, false, &mut cache).unwrap();
        let total_verts: usize = draw_big.batches.iter().map(|b| b.vertices.len()).sum();
        assert!(total_verts > 6, "expected subdivision for 4m mesh, got {total_verts} verts");
        for b in &draw_big.batches {
            for v in &b.vertices {
                let s = v.coord[0] + v.coord[1] + v.coord[2];
                assert!((s - 1.0).abs() <= 1e-5, "subdivided barycentric drift: {s}");
                assert_eq!(v.meta[3], 0b111);
            }
        }

        // Translucent ordering sorts triangles ascending by (render_id, sub_id).
        view.transparency.push(TransparencyEntry { entity: Uuid::from_u128(42), alpha: 0.5 });
        let transp = Scene { meshes: vec![wedge(MeshDisplayMode::Shaded, 45.0, 0.8)], points: vec![] };
        let draw_t = prepare(&transp, &view, [128, 128], opts, false, &mut cache).unwrap();
        assert!(draw_t.transparent);
        let subs: Vec<u32> =
            draw_t.batches.iter().flat_map(|b| b.vertices.as_chunks::<3>().0.iter().map(|c| c[0].meta[1])).collect();
        assert_eq!(subs, vec![0, 1]);
    }
}
