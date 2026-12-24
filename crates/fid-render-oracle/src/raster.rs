//! Independent scalar rasterization. Pixel centres, top-left edge ownership,
//! f64 perspective interpolation, exact sorting of all transparent fragments.
use fid_view_state::{
    draw::*,
    state::{Camera, ClipPlane, Projection, ViewState},
};
use std::{collections::BTreeMap, sync::OnceLock};

fn srgb_to_linear_lut() -> &'static [f64; 256] {
    static LUT: OnceLock<[f64; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let p = i as f64 / 255.;
            if p <= 0.04045 {
                p / 12.92
            } else {
                ((p + 0.055) / 1.055).powf(2.4)
            }
        })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Path {
    Points,
    Mesh,
    Edges,
    Transp,
    Weighted,
    Stochastic,
    Clipcap,
    Glyph,
    Lut,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub rgba: Vec<[u8; 4]>,
    pub depth: Vec<f64>,
    pub ids: Vec<Id>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Size,
    InvalidScene,
    TooManyFragments,
}
struct CameraMap {
    c: Camera,
    basis: [Point; 3],
    w: usize,
    h: usize,
    scale: f64,
}
impl CameraMap {
    fn new(c: Camera, w: usize, h: usize) -> Self {
        let f = unit(sub(c.target_m, c.eye_m));
        let r = unit(cross(f, c.up));
        let u = cross(r, f);
        let scale = match c.projection {
            Projection::Perspective { fov_y_rad } => 0.5 * h as f64 / (0.5 * fov_y_rad).tan(),
            Projection::Ortho { height_m } => h as f64 / height_m,
        };
        Self { c, basis: [r, u, f], w, h, scale }
    }
    fn perspective(&self) -> bool {
        matches!(self.c.projection, Projection::Perspective { .. })
    }
    fn project(&self, p: Point) -> Point {
        let [x, y, z] = self.basis.map(|a| dot(a, sub(p, self.c.eye_m)));
        let scale = if self.perspective() { self.scale / z } else { self.scale };
        [self.w as f64 * 0.5 + x * scale, self.h as f64 * 0.5 - y * scale, z]
    }
    fn depth(&self, z: f64) -> f64 {
        if self.perspective() {
            self.c.near_m / z
        } else {
            (self.c.far_m - z) / (self.c.far_m - self.c.near_m)
        }
    }
    fn intersection(&self, x: usize, y: usize, plane: &ClipPlane) -> Option<(Point, f64)> {
        let sx = (x as f64 + 0.5 - self.w as f64 * 0.5) / self.scale;
        let sy = (self.h as f64 * 0.5 - y as f64 - 0.5) / self.scale;
        let off: Point = std::array::from_fn(|k| self.basis[0][k] * sx + self.basis[1][k] * sy);
        let mut p = self.c.eye_m;
        let mut d = self.basis[2];
        for i in 0..3 {
            if self.perspective() {
                d[i] += off[i];
            } else {
                p[i] += off[i];
            }
        }
        let den = dot(plane.normal, d);
        if den.abs() < 1e-12 {
            return None;
        }
        let z = (plane.offset_m - dot(plane.normal, p)) / den;
        Some((std::array::from_fn(|k| p[k] + z * d[k]), z))
    }
}

pub fn srgb(c: f64) -> u8 {
    let x = c.clamp(0., 1.);
    ((if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1. / 2.4) - 0.055 }) * 255.).round() as u8
}
fn rgba(c: Point) -> [u8; 4] {
    [srgb(c[0]), srgb(c[1]), srgb(c[2]), 255]
}
#[derive(Debug, Clone, Copy)]
struct Fragment {
    depth: f64,
    id: Id,
    c: Point,
    alpha: f64,
}
struct Buffer {
    image: Image,
    blend: BTreeMap<usize, Vec<Fragment>>,
    count: usize,
}
impl Buffer {
    fn put(&mut self, i: usize, f: Fragment) -> Result<(), Error> {
        if !(f.depth > 0. && f.depth <= 1.) || f.alpha <= 0. {
            return Ok(());
        }
        if f.alpha < 1. {
            if self.count >= 8_000_000 {
                return Err(Error::TooManyFragments);
            }
            self.blend.entry(i).or_default().push(f);
            self.count += 1;
        } else if f.depth > self.image.depth[i] || (f.depth == self.image.depth[i] && f.id < self.image.ids[i]) {
            self.image.rgba[i] = rgba(f.c);
            self.image.depth[i] = f.depth;
            self.image.ids[i] = f.id;
        }
        Ok(())
    }
    fn finish(mut self, path: Path, width: usize) -> Image {
        if self.blend.is_empty() {
            return self.image;
        }
        let lin = srgb_to_linear_lut();
        for (i, mut samples) in self.blend {
            samples.sort_by(|a, b| a.depth.total_cmp(&b.depth).then(b.id.cmp(&a.id)));
            let opaque = self.image.depth[i];
            let base = self.image.rgba[i];
            let mut rgb: Point = [lin[usize::from(base[0])], lin[usize::from(base[1])], lin[usize::from(base[2])]];
            let mut reveal = 1.;
            let mut weighted = [0.; 3];
            let mut sum = 0.;
            for f in samples {
                if f.depth <= opaque {
                    continue;
                }
                match path {
                    Path::Weighted => {
                        let w = f.alpha * (0.1 + 100. * f.depth.powi(2)).clamp(0.1, 100.);
                        for (ch, &v) in weighted.iter_mut().zip(&f.c) {
                            *ch += v * w;
                        }
                        sum += w;
                        reveal *= 1. - f.alpha;
                    }
                    Path::Stochastic => {
                        // Published toroidal 8x8 test pattern. Sample in
                        // far-to-near order, independent of the GPU depth buffer.
                        const RANK: [[u8; 8]; 8] = [
                            [43, 2, 33, 8, 42, 1, 32, 13],
                            [19, 51, 24, 49, 23, 50, 16, 62],
                            [47, 15, 37, 6, 44, 9, 36, 4],
                            [31, 63, 25, 45, 18, 60, 22, 41],
                            [58, 0, 34, 10, 57, 3, 53, 14],
                            [27, 56, 26, 52, 30, 38, 20, 61],
                            [39, 11, 59, 7, 35, 12, 48, 5],
                            [21, 54, 29, 46, 17, 55, 28, 40],
                        ];
                        let phase = (f.id[0] % 8) as usize;
                        let x = (i % width + phase * 3) % 8;
                        let y = (i / width + phase * 5) % 8;
                        if f.alpha * 64. > f64::from(RANK[y][x]) {
                            rgb = f.c;
                        }
                    }
                    _ => {
                        for (ch, &v) in rgb.iter_mut().zip(&f.c) {
                            *ch = v * f.alpha + *ch * (1. - f.alpha);
                        }
                    }
                }
                if f.alpha >= 0.1 {
                    self.image.ids[i] = f.id;
                    self.image.depth[i] = f.depth;
                }
            }
            if sum > 0. {
                for (ch, v) in rgb.iter_mut().zip(weighted) {
                    *ch = *ch * reveal + (v / sum) * (1. - reveal);
                }
            }
            self.image.rgba[i] = rgba(rgb);
        }
        self.image
    }
}

fn edge(a: Point, b: Point, q: Point) -> f64 {
    (b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0])
}
fn top_left(a: Point, b: Point) -> bool {
    b[1] < a[1] || (a[1] == b[1] && b[0] > a[0])
}
fn inside(clips: &[ClipPlane], p: Point) -> bool {
    clips.iter().all(|c| dot(c.normal, p) >= c.offset_m - 1e-12)
}
fn interp(v: [Point; 3], b: Point) -> Point {
    std::array::from_fn(|k| b[0] * v[0][k] + b[1] * v[1][k] + b[2] * v[2][k])
}
fn shaded(mode: MeshDisplayMode, colour: Rgb, normal: Point, edge_dist: f64, curve: f64) -> Point {
    let base = colour.map(f64::from);
    let s = ((edge_dist - 0.1) / 1.15).clamp(0., 1.);
    let t = s * s * (3. - 2. * s);
    let lit = base.map(|v| v * (0.35 + 0.65 * normal[2].max(0.)));
    match mode {
        MeshDisplayMode::Shaded => lit,
        MeshDisplayMode::ShadedEdges => lit.map(|v| 0.02 * (1. - t) + v * t),
        MeshDisplayMode::Wireframe => base.map(|v| v * (1. - t)),
        MeshDisplayMode::HiddenLine => [0.02 + 0.87 * t; 3],
        MeshDisplayMode::MatCap => [0.18, 0.3, 0.55].map(|v| v * (1. + normal[1]) + normal[2].max(0.).powi(8)),
        MeshDisplayMode::Zebra => {
            let v = (((30. * normal[0] + 10. * normal[1]).sin() + 0.15) / 0.3).clamp(0., 1.);
            [0.025 + 0.925 * v * v * (3. - 2. * v); 3]
        }
        MeshDisplayMode::Curvature => [curve, 0.3, 1. - curve],
    }
}

fn render_mesh(map: &CameraMap, mesh: &Mesh, view: &ViewState, out: &mut Buffer) -> Result<(), Error> {
    let alpha = opacity(view, mesh.entity);
    if alpha == 0. {
        return Ok(());
    }
    let mut caps = BTreeMap::new();
    let mut feature_edges: Vec<u64> = Vec::new();
    if matches!(mesh.mode, MeshDisplayMode::ShadedEdges | MeshDisplayMode::HiddenLine) {
        let cos_thresh = 30f64.to_radians().cos();
        let tri_n = mesh.triangles.len();
        let mut normals = Vec::with_capacity(tri_n);
        let mut half_edges = Vec::with_capacity(tri_n.saturating_mul(3));
        for (ti, t) in mesh.triangles.iter().enumerate() {
            let [a, b, c] = mesh.triangle(t).ok_or(Error::InvalidScene)?.map(|v| v.position);
            normals.push(unit(cross(sub(b, a), sub(c, a))));
            let ti = u32::try_from(ti).map_err(|_| Error::InvalidScene)?;
            for i in 0..3 {
                let u = t.corners[i];
                let v = t.corners[(i + 1) % 3];
                let (lo, hi) = if u <= v { (u, v) } else { (v, u) };
                half_edges.push(((u64::from(lo) << 32) | u64::from(hi), ti));
            }
        }
        half_edges.sort_unstable();
        let mut i = 0;
        while i < half_edges.len() {
            let key = half_edges[i].0;
            let first_n = normals[half_edges[i].1 as usize];
            let mut j = i;
            let mut sharp = false;
            while j < half_edges.len() && half_edges[j].0 == key {
                sharp |= dot(first_n, normals[half_edges[j].1 as usize]) <= cos_thresh;
                j += 1;
            }
            if (j - i) == 1 || sharp {
                feature_edges.push(key);
            }
            i = j;
        }
    }
    let persp = map.perspective();
    let has_clips = !view.clips.is_empty();
    let need_dist_mode =
        matches!(mesh.mode, MeshDisplayMode::ShadedEdges | MeshDisplayMode::Wireframe | MeshDisplayMode::HiddenLine);
    let need_curve_mode = mesh.mode == MeshDisplayMode::Curvature;
    let opaque = alpha >= 1.;
    for t in &mesh.triangles {
        let v = mesh.triangle(t).ok_or(Error::InvalidScene)?;
        let world = v.map(|p| {
            std::array::from_fn(|k| p.position[k] + p.normal[k] * p.deviation_m * (f64::from(mesh.exaggeration) - 1.))
        });
        let screen = world.map(|p| map.project(p));
        let [a, b, c] = screen;
        let area = edge(a, b, c);
        if area == 0. || !area.is_finite() {
            continue;
        }
        let limits = |k: usize, max: usize| {
            let lo = a[k].min(b[k]).min(c[k]).floor() as usize;
            let hi = a[k].max(b[k]).max(c[k]).ceil() as usize;
            lo.min(max)..hi.min(max)
        };
        let y_range = limits(1, map.h);
        let x_range = limits(0, map.w);
        if y_range.is_empty() || x_range.is_empty() {
            continue;
        }
        let edx = [c[0] - b[0], a[0] - c[0], b[0] - a[0]];
        let edy = [c[1] - b[1], a[1] - c[1], b[1] - a[1]];
        let pos_area = area > 0.;
        let tl = [
            if pos_area { top_left(b, c) } else { top_left(c, b) },
            if pos_area { top_left(c, a) } else { top_left(a, c) },
            if pos_area { top_left(a, b) } else { top_left(b, a) },
        ];
        let inv_area = 1.0 / area;
        let inv_z = [1.0 / a[2], 1.0 / b[2], 1.0 / c[2]];
        let normal =
            v.map(|p| [dot(p.normal, map.basis[0]), dot(p.normal, map.basis[1]), -dot(p.normal, map.basis[2])]);
        let weights_from_edges = |e0: f64, e1: f64, e2: f64| -> Point {
            let mut w = [e0 * inv_area, e1 * inv_area, e2 * inv_area];
            if persp {
                w[0] *= inv_z[0];
                w[1] *= inv_z[1];
                w[2] *= inv_z[2];
                let inv_sum = 1.0 / (w[0] + w[1] + w[2]);
                w = [w[0] * inv_sum, w[1] * inv_sum, w[2] * inv_sum];
            }
            w
        };
        let features: [bool; 3] = if mesh.mode == MeshDisplayMode::Wireframe {
            [true; 3]
        } else if feature_edges.is_empty() {
            [false; 3]
        } else {
            std::array::from_fn(|i| {
                let u = t.corners[(i + 1) % 3];
                let w = t.corners[(i + 2) % 3];
                let (lo, hi) = if u <= w { (u, w) } else { (w, u) };
                feature_edges.binary_search(&((u64::from(lo) << 32) | u64::from(hi))).is_ok()
            })
        };
        let need_dist = need_dist_mode && (features[0] || features[1] || features[2]);
        let need_deriv = need_dist || need_curve_mode;
        for y in y_range {
            let py = y as f64 + 0.5;
            let r0 = edx[0] * (py - b[1]);
            let r1 = edx[1] * (py - c[1]);
            let r2 = edx[2] * (py - a[1]);
            let row_off = y * map.w;
            let sy = if y % 2 == 0 { 1. } else { -1. };
            for x in x_range.clone() {
                let px = x as f64 + 0.5;
                let e0 = r0 - edy[0] * (px - b[0]);
                let e1 = r1 - edy[1] * (px - c[0]);
                let e2 = r2 - edy[2] * (px - a[0]);
                if pos_area {
                    if e0 < 0.
                        || e1 < 0.
                        || e2 < 0.
                        || (e0 == 0. && !tl[0])
                        || (e1 == 0. && !tl[1])
                        || (e2 == 0. && !tl[2])
                    {
                        continue;
                    }
                } else if e0 > 0.
                    || e1 > 0.
                    || e2 > 0.
                    || (e0 == 0. && !tl[0])
                    || (e1 == 0. && !tl[1])
                    || (e2 == 0. && !tl[2])
                {
                    continue;
                }
                let w = weights_from_edges(e0, e1, e2);
                let i = row_off + x;
                let z = if has_clips {
                    let q = interp(world, w);
                    let z = dot(map.basis[2], sub(q, map.c.eye_m));
                    if let Some(cap_id) = mesh.cap_id {
                        for plane in &view.clips {
                            if let Some((cut, cz)) = map.intersection(x, y, plane) {
                                if z > cz && inside(&view.clips, cut) {
                                    let key = (i, plane.id);
                                    if caps.remove(&key).is_none() {
                                        let c = if (x + y) % 8 < 2 { [0.25, 0.12, 0.04] } else { [0.7, 0.4, 0.1] };
                                        caps.insert(
                                            key,
                                            Fragment { depth: map.depth(cz), alpha: 1., id: [cap_id, plane.id], c },
                                        );
                                    }
                                }
                            }
                        }
                    }
                    if !inside(&view.clips, q) {
                        continue;
                    }
                    z
                } else {
                    w[0] * a[2] + w[1] * b[2] + w[2] * c[2]
                };
                let frag_depth = map.depth(z);
                if !(frag_depth > 0. && frag_depth <= 1.) {
                    continue;
                }
                if opaque
                    && !(frag_depth > out.image.depth[i]
                        || (frag_depth == out.image.depth[i] && t.id < out.image.ids[i]))
                {
                    continue;
                }
                let n = unit(interp(normal, w));
                let mut curve = 0.;
                let mut dist = f64::INFINITY;
                if need_deriv {
                    let sx = if x % 2 == 0 { 1. } else { -1. };
                    let dx = weights_from_edges(e0 - edy[0] * sx, e1 - edy[1] * sx, e2 - edy[2] * sx);
                    let dy = weights_from_edges(e0 + edx[0] * sy, e1 + edx[1] * sy, e2 + edx[2] * sy);
                    if need_dist {
                        for k in 0..3 {
                            if features[k] {
                                dist = dist.min(w[k] / ((w[k] - dx[k]).abs() + (w[k] - dy[k]).abs()).max(1e-7));
                            }
                        }
                    }
                    if need_curve_mode {
                        for dw in [dx, dy] {
                            let d = sub(unit(interp(normal, dw)), n);
                            curve += 30. * dot(d, d).sqrt();
                        }
                    }
                }
                out.put(
                    i,
                    Fragment {
                        id: t.id,
                        c: shaded(mesh.mode, t.colour, n, dist, curve.min(1.)),
                        depth: frag_depth,
                        alpha,
                    },
                )?;
            }
        }
    }
    for ((i, _), f) in caps {
        out.put(i, f)?;
    }
    Ok(())
}

/// DDA for an edge-only reference. Filled meshes with feature-edge overlays
/// use the analytical edge distance in render_mesh instead.
fn lines(cam: &CameraMap, mesh: &Mesh, view: &ViewState, buffer: &mut Buffer) -> Result<(), Error> {
    let alpha = opacity(view, mesh.entity);
    for t in &mesh.triangles {
        let positions = mesh.triangle(t).ok_or(Error::InvalidScene)?.map(|v| v.position);
        for i in 0..3 {
            let a = positions[i];
            let b = positions[(i + 1) % 3];
            let u = cam.project(a);
            let v = cam.project(b);
            let steps = ((u[0] - v[0]).abs().max((u[1] - v[1]).abs()).ceil() as usize).clamp(1, 32768);
            for j in 0..=steps {
                let f = j as f64 / steps as f64;
                let g = if cam.perspective() { f * u[2] / ((1. - f) * v[2] + f * u[2]) } else { f };
                let p = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * g);
                if !inside(&view.clips, p) {
                    continue;
                }
                let [x, y, z] = cam.project(p);
                if x >= 0. && y >= 0. && x < cam.w as f64 && y < cam.h as f64 {
                    buffer.put(
                        y as usize * cam.w + x as usize,
                        Fragment { depth: cam.depth(z), id: t.id, c: t.colour.map(f64::from), alpha },
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub fn render(scene: &Scene, view: &ViewState, size: [u32; 2], path: Path) -> Result<Image, Error> {
    let [w, h] = size.map(|v| v as usize);
    if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) || w * h > 16_777_216 {
        return Err(Error::Size);
    }
    view.validate().map_err(|_| Error::InvalidScene)?;
    let map = CameraMap::new(view.camera, w, h);
    let image = Image { rgba: vec![[0, 0, 0, 255]; w * h], ids: vec![[0, 0]; w * h], depth: vec![0.; w * h] };
    let mut buffer = Buffer { image, blend: BTreeMap::new(), count: 0 };
    for m in &scene.meshes {
        if path == Path::Edges && m.mode == MeshDisplayMode::Shaded {
            lines(&map, m, view, &mut buffer)?;
        } else {
            render_mesh(&map, m, view, &mut buffer)?;
        }
    }
    let anchor_eps = f64::EPSILON * w.max(h) as f64;
    let is_glyph = path == Path::Glyph;
    for (entity, points) in &scene.points {
        let alpha = opacity(view, *entity);
        if alpha <= 0. {
            continue;
        }
        let opaque = alpha >= 1.;
        for p in points {
            if !inside(&view.clips, p.position) {
                continue;
            }
            let [x, y, z] = map.project(p.position);
            let p_depth = map.depth(z);
            if !(p_depth > 0. && p_depth <= 1.) {
                continue;
            }
            let half = f64::from(p.size_px) * 0.5;
            let span = |v: f64, limit: usize| {
                ((v - half - 0.5).ceil() as usize).min(limit)..((v + half - 0.5).ceil() as usize).min(limit)
            };
            let y_span = span(y, h);
            let x_span = span(x, w);
            if y_span.is_empty() || x_span.is_empty() {
                continue;
            }
            // The glyph reference is a one-pixel crosshair centred on each anchor.
            // Stabilise the lower/right tie at integral pixel boundaries
            // against a one-ulp projection error in the viewport scale.
            let ax = (x + anchor_eps).floor() as usize;
            let ay = (y + anchor_eps).floor() as usize;
            let c = p.colour.map(f64::from);
            if opaque {
                let px_rgba = rgba(c);
                for row in y_span {
                    let row_off = row * w;
                    let on_ay = row == ay;
                    for col in x_span.clone() {
                        if is_glyph && col != ax && !on_ay {
                            continue;
                        }
                        let idx = row_off + col;
                        if p_depth > buffer.image.depth[idx]
                            || (p_depth == buffer.image.depth[idx] && p.id < buffer.image.ids[idx])
                        {
                            buffer.image.rgba[idx] = px_rgba;
                            buffer.image.depth[idx] = p_depth;
                            buffer.image.ids[idx] = p.id;
                        }
                    }
                }
            } else {
                for row in y_span {
                    let row_off = row * w;
                    let on_ay = row == ay;
                    for col in x_span.clone() {
                        if is_glyph && col != ax && !on_ay {
                            continue;
                        }
                        buffer.put(row_off + col, Fragment { depth: p_depth, id: p.id, c, alpha })?;
                    }
                }
            }
        }
    }
    Ok(buffer.finish(path, w))
}
