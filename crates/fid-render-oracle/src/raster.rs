//! Independent scalar rasterization. Pixel centres, top-left edge ownership,
//! f64 perspective interpolation, exact sorting of all transparent fragments.
use fid_view_state::{
    draw::*,
    state::{Camera, ClipPlane, Projection, ViewState},
};
use std::collections::BTreeMap;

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
fn linear(c: u8) -> f64 {
    let p = f64::from(c) / 255.;
    if p <= 0.04045 {
        p / 12.92
    } else {
        ((p + 0.055) / 1.055).powf(2.4)
    }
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
        for (i, mut samples) in self.blend {
            samples.sort_by(|a, b| a.depth.total_cmp(&b.depth).then(b.id.cmp(&a.id)));
            let opaque = self.image.depth[i];
            let base = self.image.rgba[i];
            let mut rgb: Point = std::array::from_fn(|k| linear(base[k]));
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
fn shaded(
    mode: MeshDisplayMode,
    colour: Rgb,
    paint: Paint,
    normal: Point,
    [edge_dist, rim]: [f64; 2],
    curve: f64,
    back: Option<bool>,
) -> Point {
    let base = colour.map(f64::from);
    let (from, over) = if paint.is_lit() { (0.1, 1.15) } else { (0.3, 1.1) };
    let s = ((edge_dist - from) / over).clamp(0., 1.);
    let t = s * s * (3. - 2. * s);
    let r = if paint.is_lit() { 1. } else { ((rim - 0.5) / 2.5).clamp(0., 1.) };
    let outlined = t.min(r * r * (3. - 2. * r));
    let light = if paint.is_lit() { 0.35 + 0.65 * normal[2].max(0.) } else { 1. };
    let lit = match back {
        None => base.map(|v| v * light),
        // The back of a surface: duller, and no colour of a legend but hatched grey.
        Some(hatch) => {
            let grey = dot(base, [0.2126, 0.7152, 0.0722]);
            let own = base.map(|v| 0.25 * (v + grey));
            let plain = [if hatch { 0.12 } else { 0.3 }; 3];
            let shape = 0.35 + 0.65 * normal[2].abs();
            (if paint == Paint::Lit { own } else { plain }).map(|v| v * shape)
        }
    };
    match mode {
        // A lit surface has no lines unless they are asked for.
        MeshDisplayMode::Shaded | MeshDisplayMode::ShadedEdges => lit.map(|v| 0.02 * (1. - outlined) + v * outlined),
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
    let mut neighbours: BTreeMap<[u32; 2], Vec<Point>> = BTreeMap::new();
    // Whether the triangles at an edge face the viewer, by the place of its ends.
    // With it the direction along the edge, and whether the triangle has any area.
    type Side = (bool, bool, bool);
    let mut fronts: BTreeMap<[[u64; 3]; 2], Vec<Side>> = BTreeMap::new();
    let place = |v: Vertex| v.position.map(|x| (x + 0.).to_bits());
    let lines = matches!(mesh.mode, MeshDisplayMode::ShadedEdges | MeshDisplayMode::HiddenLine);
    if lines || mesh.mode == MeshDisplayMode::Shaded {
        for t in &mesh.triangles {
            let v = mesh.triangle(t).ok_or(Error::InvalidScene)?;
            let [a, b, c] = v.map(|v| v.position);
            let n = unit(cross(sub(b, a), sub(c, a)));
            let to_eye = if map.perspective() { sub(map.c.eye_m, a) } else { map.basis[2].map(|v| -v) };
            let front = dot(n, to_eye) > 0.;
            for i in 0..3 {
                let mut k = [t.corners[i], t.corners[(i + 1) % 3]];
                k.sort();
                neighbours.entry(k).or_default().push(n);
                let mut at = [place(v[i]), place(v[(i + 1) % 3])];
                let along = at[0] < at[1];
                at.sort();
                fronts.entry(at).or_default().push((front, along, n != [0.; 3]));
            }
        }
    }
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
        let edges = [(b, c), (c, a), (a, b)];
        let normal =
            v.map(|p| [dot(p.normal, map.basis[0]), dot(p.normal, map.basis[1]), -dot(p.normal, map.basis[2])]);
        let weights = |p: Point| {
            let mut w = edges.map(|(x, y)| edge(x, y, p) / area);
            if map.perspective() {
                for i in 0..3 {
                    w[i] /= screen[i][2];
                }
                let sum = w.iter().sum::<f64>();
                w = w.map(|v| v / sum);
            }
            w
        };
        let limits = |k: usize, max: usize| {
            let lo = a[k].min(b[k]).min(c[k]).floor() as usize;
            let hi = a[k].max(b[k]).max(c[k]).ceil() as usize;
            lo.min(max)..hi.min(max)
        };
        let features: [bool; 3] = std::array::from_fn(|i| {
            if mesh.mode == MeshDisplayMode::Wireframe {
                return true;
            }
            let mut key = [t.corners[(i + 1) % 3], t.corners[(i + 2) % 3]];
            key.sort();
            let mut at = [place(v[(i + 1) % 3]), place(v[(i + 2) % 3])];
            at.sort();
            let turns = fronts.get(&at).is_some_and(|f| match f.as_slice() {
                // Two triangles of one orientation and some area.
                [(a, one, true), (b, other, true)] => a != b && one != other,
                _ => false,
            });
            if turns && !t.paint.is_lit() && mesh.mode != MeshDisplayMode::HiddenLine {
                return true;
            }
            lines
                && neighbours
                    .get(&key)
                    .is_some_and(|n| n.len() == 1 || n.iter().any(|&u| dot(u, n[0]) <= 30f64.to_radians().cos()))
        });
        for y in limits(1, map.h) {
            for x in limits(0, map.w) {
                let p = [x as f64 + 0.5, y as f64 + 0.5, 0.];
                if edges.iter().any(|&(a, b)| {
                    let d = edge(a, b, p) / area;
                    d < 0. || d == 0. && !if area > 0. { top_left(a, b) } else { top_left(b, a) }
                }) {
                    continue;
                }
                let w = weights(p);
                let q = interp(world, w);
                let z = map.project(q)[2];
                let i = y * map.w + x;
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
                let n = unit(interp(normal, w));
                let line = t.paint == Paint::Hatched && (x + y) % 8 < 2;
                let blank = t.paint == Paint::NoData && (x / 4 + y / 4) % 2 == 0;
                let colour = match (line, blank) {
                    (true, _) => t.colour.map(|v| v * 0.2),
                    (_, true) => [NO_DATA_SECOND; 3],
                    _ => t.colour,
                };
                // The front of a triangle runs against the clock, and rows count downwards.
                let back = (area > 0.).then_some((x + 8 - y % 8) % 8 < 2);
                // Pictures of tests are small, so a line has its least width.
                let level = matches!(t.paint, Paint::Below | Paint::OutsideBelow);
                let mark = level.then(|| level_mark(y as u32, 1, t.colour)).flatten();
                let colour = mark.map_or(colour, |grey| [grey; 3]);
                let crossed = matches!(t.paint, Paint::Outside | Paint::OutsideBelow);
                let mark = crossed.then(|| outside_mark(x as u32, y as u32)).flatten();
                let colour = mark.map_or(colour, |grey| [grey; 3]);
                let mut curve = 0.;
                let mut dist = f64::INFINITY;
                let mut rim = f64::INFINITY;
                if mesh.mode != MeshDisplayMode::Shaded || !t.paint.is_lit() {
                    let dx = weights([p[0] + if x % 2 == 0 { 1. } else { -1. }, p[1], 0.]);
                    let dy = weights([p[0], p[1] + if y % 2 == 0 { 1. } else { -1. }, 0.]);
                    for k in 0..3 {
                        if features[k] {
                            dist = dist.min(w[k] / ((w[k] - dx[k]).abs() + (w[k] - dy[k]).abs()).max(1e-7));
                        }
                    }
                    // How much the surface faces the viewer, and how fast that changes.
                    let facing = |w: [f64; 3]| {
                        let n = unit(interp(normal, w));
                        if !map.perspective() {
                            return n[2];
                        }
                        let d = sub(map.c.eye_m, interp(world, w));
                        let [x, y, z] = map.basis.map(|axis| dot(axis, d));
                        dot(n, unit([x, y, -z]))
                    };
                    let here = facing(w);
                    let change = (facing(dx) - here).abs() + (facing(dy) - here).abs();
                    // The face itself must be seen nearly edge-on.
                    let to_eye = if map.perspective() { unit(sub(map.c.eye_m, q)) } else { map.basis[2] };
                    let face = unit(cross(sub(world[1], world[0]), sub(world[2], world[0])));
                    if dot(face, to_eye).abs() <= 0.2 {
                        rim = here.abs() / change.max(1e-7);
                    }
                    for dw in [dx, dy] {
                        let d = sub(unit(interp(normal, dw)), n);
                        curve += 30. * dot(d, d).sqrt();
                    }
                }
                out.put(
                    i,
                    Fragment {
                        id: t.id,
                        c: shaded(mesh.mode, colour, t.paint, n, [dist, rim], curve.min(1.), back),
                        depth: map.depth(z),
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
    render_over(scene, view, size, path, [0, 0, 0])
}

/// [`render`] over a background of one colour, which shows through transparent surfaces.
pub fn render_over(
    scene: &Scene,
    view: &ViewState,
    size: [u32; 2],
    path: Path,
    [r, g, b]: [u8; 3],
) -> Result<Image, Error> {
    let [w, h] = size.map(|v| v as usize);
    if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) || w * h > 16_777_216 {
        return Err(Error::Size);
    }
    view.validate().map_err(|_| Error::InvalidScene)?;
    let map = CameraMap::new(view.camera, w, h);
    let image = Image { rgba: vec![[r, g, b, 255]; w * h], ids: vec![[0, 0]; w * h], depth: vec![0.; w * h] };
    let mut buffer = Buffer { image, blend: BTreeMap::new(), count: 0 };
    for m in &scene.meshes {
        if path == Path::Edges && m.mode == MeshDisplayMode::Shaded {
            lines(&map, m, view, &mut buffer)?;
        } else {
            render_mesh(&map, m, view, &mut buffer)?;
        }
    }
    for (entity, points) in &scene.points {
        let alpha = opacity(view, *entity);
        for p in points {
            if !inside(&view.clips, p.position) {
                continue;
            }
            let [x, y, z] = map.project(p.position);
            let half = f64::from(p.size_px) * 0.5;
            let span = |v: f64, limit: usize| {
                ((v - half - 0.5).ceil() as usize).min(limit)..((v + half - 0.5).ceil() as usize).min(limit)
            };
            for row in span(y, h) {
                for col in span(x, w) {
                    // The glyph reference is a one-pixel crosshair centred on each anchor.
                    // Stabilise the lower/right tie at integral pixel boundaries
                    // against a one-ulp projection error in the viewport scale.
                    let anchor = |v: f64| (v + f64::EPSILON * w.max(h) as f64).floor() as usize;
                    if path == Path::Glyph && col != anchor(x) && row != anchor(y) {
                        continue;
                    }
                    buffer.put(
                        row * w + col,
                        Fragment { depth: map.depth(z), id: p.id, c: p.colour.map(f64::from), alpha },
                    )?;
                }
            }
        }
    }
    contours(&map, scene, view, &mut buffer.image);
    nominal_lines(&map, scene, view, &mut buffer.image);
    Ok(buffer.finish(path, w))
}

/// The neighbours of a pixel: right, left, below, above.
const WAYS: [[i64; 2]; 4] = [[1, 0], [-1, 0], [0, 1], [0, -1]];

/// The contour of the opaque bodies in colours of a legend, on the pixels of a surface near its end.
fn contours(map: &CameraMap, scene: &Scene, view: &ViewState, image: &mut Image) {
    let legend = |m: &&Mesh| {
        opacity(view, m.entity) == 1.
            && (m.cap_id.is_none() || view.clips.is_empty())
            && matches!(m.mode, MeshDisplayMode::Shaded | MeshDisplayMode::ShadedEdges)
            && m.triangles.iter().any(|t| t.paint != Paint::Lit)
    };
    let bodies: std::collections::BTreeSet<u32> =
        scene.meshes.iter().filter(legend).flat_map(|m| m.triangles.iter().map(|t| t.id[0])).collect();
    if bodies.is_empty() {
        return;
    }
    let place = |[x, y]: [i64; 2]| {
        let inside = (0..map.w as i64).contains(&x) && (0..map.h as i64).contains(&y);
        inside.then(|| y as usize * map.w + x as usize)
    };
    let step = |[x, y]: [i64; 2], [dx, dy]: [i64; 2]| [x + dx, y + dy];
    let depth = |p: [i64; 2]| place(p).map(|i| image.depth[i]);
    // Where the surface at p ends towards its neighbour: that is deeper by more than the surface
    // falls on either side of the two, and by the least step. Nothing drawn is endlessly deep.
    let ends = |p: [i64; 2], way: [i64; 2]| {
        let back = way.map(|v| -v);
        let (q, Some(here)) = (step(p, way), depth(p)) else { return false };
        let Some(there) = depth(q).filter(|_| here > 0.) else { return false };
        if there <= 0. {
            return true;
        }
        let before = depth(step(p, back)).map_or(0., |d| d - here).max(0.);
        let fall = match depth(step(q, way)) {
            // The last pixel of a round surface: it falls there up to 1 + sqrt(2) times as far as one
            // pixel before.
            Some(d) if d <= 0. => 2.5 * before,
            Some(d) => before.max(there - d),
            None => before,
        };
        // A pixel in metres at this depth, and what that is in device depth.
        let pixel = if map.perspective() { here } else { 1. / (map.c.far_m - map.c.near_m) } / map.scale;
        here - there > fall + CONTOUR_STEP_PX * pixel
    };
    let all = (0..map.h as i64).flat_map(|y| (0..map.w as i64).map(move |x| [x, y]));
    let marks: Vec<[bool; 4]> = all.clone().map(|p| WAYS.map(|way| ends(p, way))).collect();
    let apart = |p: [i64; 2], k: usize| {
        let (here, there) = (place(p), place(step(p, WAYS[k])));
        here.is_some_and(|i| marks[i][k]) || there.is_some_and(|i| marks[i][k ^ 1])
    };
    let joined = |mut p: [i64; 2], q: [i64; 2]| {
        while p != q {
            let [x, y] = [q[0] - p[0], q[1] - p[1]];
            let k = if x.abs() >= y.abs() { usize::from(x < 0) } else { 2 + usize::from(y < 0) };
            if apart(p, k) {
                return false;
            }
            p = step(p, WAYS[k]);
        }
        true
    };
    let width = f64::from(contour_width(map.h as u32));
    let most = (width * 6.).ceil() as i64;
    // The pixels of the surface from an end inwards, up to `most`.
    let breadth = |p: [i64; 2], k: usize| {
        let at = |i: i64| WAYS[k].map(|v| v * i);
        let end = (0..most).find(|&i| place(step(p, at(i + 1))).is_none() || apart(step(p, at(i)), k));
        end.filter(|i| place(step(p, at(i + 1))).is_some()).map_or(most, |i| i + 1)
    };
    // Colours whose hues differ by more than this in a channel are different values. A dark pixel, as on
    // the outline of a round body or in a hatching, tells no hue.
    let hue = |i: usize| {
        let c = image.rgba[i].map(linear);
        let most = c[0].max(c[1]).max(c[2]);
        (most >= 0.12).then(|| [c[0] / most, c[1] / most, c[2] / most])
    };
    let band = |p: [i64; 2], k: usize| {
        let mut own: Option<[f64; 3]> = None;
        for i in 0..most {
            let Some(at) = place(step(p, WAYS[k].map(|v| v * i))) else { return most };
            let Some(here) = hue(at) else { continue };
            let own = *own.get_or_insert(here);
            if (0..3).any(|c| (here[c] - own[c]).abs() > 0.15) {
                return i;
            }
        }
        most
    };
    let reach = width.ceil() as i64 - 1;
    let mut lines = Vec::new();
    for (i, p) in all.enumerate().filter(|(i, _)| bodies.contains(&image.ids[*i][0])) {
        let mut cover = 0_f64;
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let q = step(p, [dx, dy]);
                let Some(m) = place(q).map(|i| marks[i]).filter(|m| m.contains(&true)) else { continue };
                if !joined(p, q) {
                    continue;
                }
                // A line takes at most a sixth of a strip of surface, or of a band of one colour on it: the
                // rest shows the data.
                let strip =
                    (0..4).filter(|&k| m[k]).map(|k| breadth(q, k ^ 1).min(band(q, k ^ 1))).fold(most, i64::min);
                cover = cover.max(width.min(strip as f64 / 6.) - (dx as f64).hypot(dy as f64));
            }
        }
        if cover > 0. {
            lines.push((i, cover.min(1.)));
        }
    }
    for (i, cover) in lines {
        let under = image.rgba[i].map(linear);
        image.rgba[i] = rgba(std::array::from_fn(|k| 0.02 * cover + under[k] * (1. - cover)));
    }
}

/// The lines of nominal shapes, where the surface of their body is seen near them.
fn nominal_lines(map: &CameraMap, scene: &Scene, view: &ViewState, image: &mut Image) {
    let half = f64::from(nominal_line_width(map.h as u32)) / 2. + 0.5;
    // Each pixel is darkened once, by the line that covers most of it: joints are not darker.
    let mut covered: BTreeMap<usize, f64> = BTreeMap::new();
    for l in scene.lines.iter().filter(|l| opacity(view, l.entity) == 1.) {
        let body = scene.meshes.iter().find(|m| m.entity == l.entity).and_then(|m| m.triangles.first());
        let Some(body) = body.map(|t| t.id[0]) else { continue };
        for line in l.segments.iter().filter(|s| s.is_turned_to(&view.camera)) {
            let [a, b] = line.ends.map(|p| map.project(p));
            if a[2].min(b[2]) <= map.c.near_m {
                continue;
            }
            let way = [b[0] - a[0], b[1] - a[1]];
            let span = |k: usize, limit: usize| {
                let (lo, hi) = (a[k].min(b[k]) - half, a[k].max(b[k]) + half);
                (lo.floor().max(0.) as usize).min(limit)..(hi.ceil().max(0.) as usize).min(limit)
            };
            for y in span(1, map.h) {
                for x in span(0, map.w) {
                    let i = y * map.w + x;
                    if image.ids[i][0] != body {
                        continue;
                    }
                    let p = [x as f64 + 0.5 - a[0], y as f64 + 0.5 - a[1]];
                    let t = (p[0] * way[0] + p[1] * way[1]) / (way[0] * way[0] + way[1] * way[1]).max(1e-6);
                    let t = t.clamp(0., 1.);
                    let cover = (half - (p[0] - way[0] * t).hypot(p[1] - way[1] * t)).clamp(0., 1.);
                    // Device depth is linear in the picture; a step in it is a distance along the view.
                    let depth = map.depth(a[2]) + (map.depth(b[2]) - map.depth(a[2])) * t;
                    let [metre, pixel] = if map.perspective() {
                        [depth * depth / map.c.near_m, map.c.near_m / depth / map.scale]
                    } else {
                        [1. / (map.c.far_m - map.c.near_m), 1. / map.scale]
                    };
                    let near = metre * (l.within_m + f64::from(NOMINAL_LINE_NEAR_PX) * pixel);
                    if cover > 0. && (image.depth[i] - depth).abs() <= near {
                        let c = covered.entry(i).or_default();
                        *c = c.max(cover);
                    }
                }
            }
        }
    }
    for (i, cover) in covered {
        let (cover, under) = (cover * f64::from(NOMINAL_LINE_STRENGTH), image.rgba[i].map(linear));
        image.rgba[i] = rgba(std::array::from_fn(|k| 0.02 * cover + under[k] * (1. - cover)));
    }
}
