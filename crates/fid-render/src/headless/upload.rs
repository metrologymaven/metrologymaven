//! Stable chunk-local vertex and uniform packing.
use super::pass::transition::{self, Segment};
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
}
pub(super) struct Draw {
    pub batches: Vec<Batch>,
    pub caps: Vec<Vec<Batch>>,
    pub stats: ShadeStats,
    pub points: u64,
    pub transparent: bool,
    /// The render IDs of the opaque bodies whose contour is drawn, sorted.
    pub contours: Vec<u32>,
    /// How deep a step in the picture must be for a contour: a part that is the same everywhere and
    /// one that grows with the device depth.
    pub contour_step: [f32; 2],
    /// The lines of nominal shapes on opaque bodies.
    pub lines: Vec<Segment>,
    pub line_view: transition::Uniform,
}
/// The view for lines whose points are given from the eye.
fn line_view(view: &ViewState, size: [u32; 2]) -> transition::Uniform {
    let camera = camera(view, size, view.camera.eye_m, false);
    let [w, h, perspective, _] = camera.screen;
    transition::Uniform {
        right: camera.right,
        up: camera.up,
        forward: camera.forward,
        eye: [0., 0., 0., perspective],
        projection: camera.projection,
        size: [w, h, nominal_line_width(size[1]), NOMINAL_LINE_STRENGTH],
    }
}
fn lines(scene: &Scene, view: &ViewState) -> Result<Vec<Segment>, HeadlessError> {
    let eye = view.camera.eye_m;
    let mut out = Vec::new();
    for l in scene.lines.iter().filter(|l| opacity(view, l.entity) == 1.) {
        let Some(t) = scene.meshes.iter().find(|m| m.entity == l.entity).and_then(|m| m.triangles.first()) else {
            continue;
        };
        for line in l.segments.iter().filter(|s| s.is_turned_to(&view.camera)) {
            let [a, b] = &line.ends;
            if a.iter().chain(b).any(|x| !x.is_finite()) || !l.within_m.is_finite() {
                return Err(HeadlessError::NonFiniteVertex);
            }
            out.push(Segment {
                a: vector(sub(*a, eye), l.within_m as f32),
                b: vector(sub(*b, eye), NOMINAL_LINE_NEAR_PX),
                body: t.id[0],
            });
        }
    }
    Ok(out)
}
/// [`CONTOUR_STEP_PX`] pixels in device depth, as [`Draw::contour_step`].
fn contour_step(view: &ViewState, height: u32) -> [f32; 2] {
    let c = view.camera;
    let step = match c.projection {
        // The depth is near / z, and a pixel grows with z.
        Projection::Perspective { fov_y_rad } => [0., 2. * (fov_y_rad * 0.5).tan()],
        Projection::Ortho { height_m } => [height_m / (c.far_m - c.near_m), 0.],
    };
    step.map(|v| (v * CONTOUR_STEP_PX / f64::from(height)) as f32)
}
fn vector(p: Point, w: f32) -> [f32; 4] {
    [p[0] as f32, p[1] as f32, p[2] as f32, w]
}
/// Half the width of a level line of `Paint::Below` in rendered pixels; the lines are 3.5 widths apart. In a picture that
/// is printed 16 cm wide that is about 0.6 mm, and in one of 1600 pixels a dent of 20 has at least two. A line is never
/// narrower than a pixel of the picture.
fn level_px(rendered: u32, picture: u32) -> u32 {
    const WIDTH_PX: u32 = 1600;
    let by_width = rendered.saturating_add(WIDTH_PX / 2) / WIDTH_PX;
    by_width.max((rendered / picture.max(1)).div_ceil(2)).max(1)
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
        eye_offset: [eye_offset[0], eye_offset[1], eye_offset[2], level_px(size[0], view.viewport.width_px) as f32],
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
    edges: &mut EdgeCache,
) -> Result<Draw, HeadlessError> {
    let mut draw = Draw {
        batches: vec![],
        caps: vec![],
        stats: ShadeStats::default(),
        points: 0,
        transparent: false,
        contours: vec![],
        contour_step: contour_step(view, size[1]),
        lines: lines(scene, view)?,
        line_view: line_view(view, size),
    };
    for (place, mesh) in scene.meshes.iter().enumerate() {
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
        let lines = matches!(mode, MeshDisplayMode::ShadedEdges | MeshDisplayMode::HiddenLine);
        // Unlit colours show no shape, so their outline is drawn, with the other lines or alone.
        let unlit = mesh.triangles.iter().any(|t| !t.paint.is_lit());
        let outlined = unlit && matches!(mode, MeshDisplayMode::Shaded | MeshDisplayMode::ShadedEdges);
        // The cap of a cut body is drawn after the contour, so such a body has none.
        let capped = mesh.cap_id.is_some() && !view.clips.is_empty();
        if outlined && alpha == 1. && !capped {
            for t in &mesh.triangles {
                if draw.contours.last() != Some(&t.id[0]) {
                    draw.contours.push(t.id[0]);
                }
            }
            draw.contours.sort_unstable();
            draw.contours.dedup();
        }
        let edges = if lines || outlined { Some(edges.edges_at(place, mesh)?) } else { None };
        let features = edges.filter(|_| lines).map(|e| e.features.as_slice()).unwrap_or_default();
        let outline = edges.filter(|_| outlined).map(|e| e.outline(mesh, &view.camera)).unwrap_or_default();
        let mut verts = Vec::new();
        let mut current = centre;
        for (at, t) in mesh.triangles.iter().enumerate() {
            let tri = mesh.triangle(t).ok_or(HeadlessError::InvalidGeometry)?;
            let mut mask = outline.get(at).copied().filter(|_| !t.paint.is_lit()).unwrap_or(0);
            for k in 0..3 {
                let mut pair = [t.corners[(k + 1) % 3], t.corners[(k + 2) % 3]];
                pair.sort();
                if features.binary_search(&pair).is_ok() || mode == MeshDisplayMode::Wireframe {
                    mask |= 1 << k;
                }
            }
            // Subdivision changes only the chunk-local coordinates. Carry the
            // original triangle's barycentrics through every split so its
            // three edge bits never describe internal subdivision seams.
            let mut groups = vec![(tri, [[1.0_f32, 0., 0.], [0., 1., 0.], [0., 0., 1.]])];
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
                        });
                    }
                    current = mid;
                }
                if verts.len() >= 196608 {
                    draw.batches.push(Batch {
                        camera: camera(view, size, current, opts.absolute_f32_control),
                        vertices: std::mem::take(&mut verts),
                        points: false,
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
                        rgb: colour(t.colour, alpha)?,
                        meta: [t.id[0], t.id[1], mode as u32, mask | (t.paint as u32) << 3],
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
            });
        }
    }
    for (entity, points) in &scene.points {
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
            ordered.push(Batch { points: b.points, camera: b.camera, vertices: vec![] });
            previous = Some(i);
        }
        let chunk = b.vertices.get(j..j + step).ok_or(HeadlessError::InvalidGeometry)?;
        ordered.last_mut().ok_or(HeadlessError::InvalidGeometry)?.vertices.extend_from_slice(chunk);
    }
    *batches = ordered;
    Ok(())
}

fn caps(mesh: &Mesh, view: &ViewState, size: [u32; 2], id: u32, draw: &mut Draw) -> Result<(), HeadlessError> {
    for (index, plane) in view.clips.iter().enumerate() {
        let mut segments = Vec::new();
        for tri in &mesh.triangles {
            let p = mesh.triangle(tri).ok_or(HeadlessError::InvalidGeometry)?.map(|v| v.position);
            let d = p.map(|v| dot(v, plane.normal) - plane.offset_m);
            let mut crossing = Vec::new();
            for i in 0..3 {
                let j = (i + 1) % 3;
                if (d[i] >= 0.) != (d[j] >= 0.) {
                    let t = d[i] / (d[i] - d[j]);
                    crossing.push(std::array::from_fn::<_, 3, _>(|k| p[i][k] + t * (p[j][k] - p[i][k])));
                }
            }
            if let [a, b] = crossing.as_slice() {
                segments.push([*a, *b]);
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
        let mut vertices = Vec::new();
        let mut flush = |at, vertices: &mut Vec<GpuVertex>| {
            if !vertices.is_empty() {
                let mut c = camera(view, size, at, false);
                c.planes[index] = [0., 0., 0., 1.];
                batches.push(Batch { camera: c, vertices: std::mem::take(vertices), points: false });
            }
        };
        for [a, b] in segments {
            let mut fan = vec![[anchor, a, b]];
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
mod tests {
    /// Lines are 7 of these apart and 2 wide, and any 20 pixels of a picture as a report has it hold two of them.
    #[test]
    fn level_lines_fit_the_picture() {
        let at = |rendered, picture| super::level_px(rendered, picture);
        assert_eq!([at(320, 320), at(1600, 1600), at(1890, 1890), at(4096, 4096), at(8192, 8192)], [1, 1, 1, 3, 5]);
        // Twice as large and averaged down, the lines are as wide as before or a pixel at least.
        assert_eq!([at(640, 320), at(3200, 1600), at(1280, 320), at(0, 0)], [1, 2, 2, 1]);
        for first in 0..7 {
            let begins = (first..first + 20).filter(|y| y % 7 == 0).count();
            let whole = (first..first + 19).filter(|y| y % 7 == 0).count();
            assert!(begins >= 2 && whole >= 2, "{first}");
        }
    }
}
