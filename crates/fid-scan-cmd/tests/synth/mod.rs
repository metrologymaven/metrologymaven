//! Synthetic parts with known truth, generated from closed-form surfaces and a seed. Nothing here
//! calls the code under test.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_canon::CValue as V;
use fid_geo_cad::{Body, BodyBuilder, CurveDef, CurveParams, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_types::{AttributeSet, FrameRef, Mesh, PointBuffer, PointCloud};
use fid_scan_cmd::{Cloud, Element, Error, Project, Selection};
use fid_uuid::Uuid;
use std::f64::consts::TAU;

pub const FRAME: FrameRef = FrameRef::from_bytes([1; 16]);

/// SplitMix64, and a normal deviate from twelve uniforms.
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn uniform(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn normal(&mut self) -> f64 {
        (0..12).map(|_| self.uniform()).sum::<f64>() - 6.
    }
}

pub fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

/// An open tube along z, outward normals, `n` facets around and `rows` along. `radius(angle)` is
/// the radius at a vertex; `None` leaves out the facets that start there. The heights of the inner
/// rows are shifted by the seed so that no two triangles are alike; the vertices stay on the surface.
pub fn tube(
    n: usize,
    rows: usize,
    height: f64,
    seed: u64,
    scale: [f64; 3],
    radius: impl Fn(f64) -> Option<f64>,
) -> Mesh {
    let mut rng = Rng(seed);
    let mut points = Vec::new();
    for j in 0..=rows {
        for i in 0..n {
            let a = TAU * i as f64 / n as f64;
            let r = radius(a).unwrap_or(0.02);
            let shift = if j == 0 || j == rows { 0. } else { 0.4 * (rng.uniform() - 0.5) };
            let z = height * (j as f64 + shift) / rows as f64;
            points.push([scale[0] * r * a.cos(), scale[1] * r * a.sin(), scale[2] * z]);
        }
    }
    let at = |j: usize, i: usize| (j * n + i % n) as u64;
    let mut triangles = Vec::new();
    for j in 0..rows {
        for i in 0..n {
            if radius(TAU * i as f64 / n as f64).is_none() {
                continue;
            }
            triangles.push([at(j, i), at(j, i + 1), at(j + 1, i + 1)]);
            triangles.push([at(j, i), at(j + 1, i + 1), at(j + 1, i)]);
        }
    }
    Mesh::from_points(FRAME, &points, &triangles).unwrap()
}

pub fn mesh(m: Mesh) -> Element {
    Element::Mesh(Box::new(m))
}
pub fn cloud(points: &[[f64; 3]]) -> Element {
    Element::Cloud(Box::new(Cloud::new(PointCloud::from_points(FRAME, points).unwrap())))
}

/// A command line: `command` is `compare section-create`, then flags; the outputs' IDs and report.
pub fn cli(p: &mut Project, line: &str) -> Result<(Vec<Uuid>, V), Error> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let out = p.invoke_cli(words[0], words[1], &words[2..])?;
    let V::Arr(rows) = field(&out, "outputs") else { panic!() };
    let ids = rows.iter().map(|r| Uuid::parse(string(field(r, "element"))).unwrap()).collect();
    quantities(&fid_scan_cmd::command_defs().unwrap(), &words, &out);
    Ok((ids, field(&out, "report").clone()))
}

/// Members whose numbers are neither lengths nor angles.
const PLAIN: &str = "above added_points added_triangles against actual_points b below beside_or_behind bin bins boundary_edges cell \
    components components_removed condition_number count created degenerate_triangles degenerates_removed \
    discarded duplicates_removed edge_limited edge_limited_count excluded fins_removed flipped fraction ids index \
    indices input_points invalid inverted_triangles inward kept labels layers left_out left_out_outside_limits leverage loop_id n negated_normals \
    negative no_answer no_data_count no_match nonmanifold_edges normal not_near_the_nominal of other_faces output_points outside_limits overlap persistence point points \
    points_far_from_mesh positive relocated removed removed_points removed_triangles rings scan scan_id scan_in_doubt share \
    shared_scan_ids side_not_known skipped_triangles t triangles triangles_after triangles_before triangles_removed turned u \
    unscored_cells v valid vertices vertices_split welded_vertices within within_limits";

/// Whether the result of a command line has the members that its schema requires, and every number in it
/// is a length or an angle by the schema or is known to have no unit.
pub fn quantities(defs: &[fid_registry::CommandDef], words: &[&str], result: &V) {
    let id = format!("{}.{}", words[0], words[1].replace('-', "_"));
    let named = |d: &&fid_registry::CommandDef| {
        let own = d.id.to_string();
        own == id
    };
    let schema = &defs.iter().find(named).unwrap().result_schema;
    let V::Obj(members) = result else { panic!() };
    assert_eq!(string(field(schema, "type")), "object");
    if let V::Obj(o) = schema {
        if let Some(required) = o.get("required") {
            assert!(list(required).iter().all(|k| members.contains_key(string(k))), "{id}: {result:?}");
        }
        if o.get("additionalProperties") == Some(&V::Bool(false)) {
            let V::Obj(known) = field(schema, "properties") else { panic!() };
            assert!(members.keys().all(|k| known.contains_key(k)), "{id}: {result:?}");
        }
    }
    fn walk(id: &str, name: &str, v: &V, schema: Option<&V>) {
        let get = |v: Option<&V>, k: &str| if let Some(V::Obj(o)) = v { o.get(k).cloned() } else { None };
        match v {
            V::Obj(o) => {
                let known = get(schema, "properties");
                o.iter().for_each(|(k, v)| walk(id, k, v, get(known.as_ref(), k).as_ref()));
            }
            V::Arr(a) => a.iter().for_each(|v| walk(id, name, v, get(schema, "items").as_ref())),
            V::Num(x) => {
                // An area has no quantity of its own in the registry; its name says the unit.
                let said = get(schema, "x-quantity").is_some() || name.ends_with("_m2");
                assert!(said || PLAIN.split_whitespace().any(|p| p == name), "{id}: what is {name} = {x}?");
            }
            _ => {}
        }
    }
    walk(&id, "", result, Some(schema));
    // Only `fid-scan-cpt` can decide anything about a scan, and its own tests look at that.
    let bytes = String::from_utf8(fid_canon::to_canonical_bytes(result).unwrap()).unwrap();
    assert!(!bytes.contains("CONFORMS"), "{id}: {bytes}");
}
pub fn field<'a>(v: &'a V, k: &str) -> &'a V {
    let V::Obj(o) = v else { panic!("{k} of {v:?}") };
    o.get(k).unwrap_or_else(|| panic!("no {k} in {v:?}"))
}
pub fn string(v: &V) -> &str {
    let V::Str(s) = v else { panic!("{v:?}") };
    s
}
pub fn num(v: &V) -> f64 {
    let V::Num(x) = v else { panic!("{v:?}") };
    *x
}
pub fn list(v: &V) -> &[V] {
    let V::Arr(a) = v else { panic!("{v:?}") };
    a
}

/// Replays the journal of `p` on a fresh project and compares every element digest.
pub fn replays(p: &Project, mut fresh: Project) {
    for e in &p.journal {
        fresh.replay(e).unwrap();
    }
    assert_eq!(fresh.journal, p.journal);
    for (id, el) in &p.elements {
        assert_eq!(fresh.elements[id].digest(), el.digest());
    }
}

pub fn oriented(points: &[[f64; 3]], normals: &[[f64; 3]]) -> Element {
    let normal = std::array::from_fn(|k| normals.iter().map(|n| n[k]).collect());
    let attrs = AttributeSet { normal: Some(normal), ..Default::default() };
    Element::Cloud(Box::new(Cloud::new(PointCloud::new(FRAME, PointBuffer::from_points(points), attrs).unwrap())))
}

/// Selects rows of element `target` under the ID `key`.
pub fn select(p: &mut Project, key: u128, target: Uuid, mask: Vec<bool>) -> Uuid {
    let digest = p.elements[&target].digest();
    p.selections.insert(id(key), Selection { target, digest, mask });
    id(key)
}

// ------------------------------------------------------------------ the stepped plate

/// Thickness of the three 20 mm wide regions along x in metres; the plate is 30 mm deep (y) and its
/// bottom is z = 0.
pub const STEPS: [f64; 3] = [0.002, 0.003, 0.004];
pub const WIDTH: f64 = 0.02;
pub const DEPTH: f64 = 0.03;

/// The region of a point by x.
pub fn region(x: f64) -> usize {
    ((x / WIDTH) as usize).min(2)
}
/// Distance of `x` from the nearest step.
pub fn from_step(x: f64) -> f64 {
    (x - WIDTH).abs().min((x - 2. * WIDTH).abs())
}

/// The plate as a mesh with 1 mm cells whose inner vertices are shifted in their plane by the seed.
/// Returns it with the number of leading vertices that lie on the top. `hole(x, y)` leaves out
/// cells of the bottom.
pub fn step_plate(seed: u64, steps: [f64; 3], hole: impl Fn(f64, f64) -> bool) -> (Mesh, usize) {
    let mut rng = Rng(seed);
    let (nx, ny) = (20, 30);
    let mut points: Vec<[f64; 3]> = Vec::new();
    let mut triangles: Vec<[u64; 3]> = Vec::new();
    let mut patch = |points: &mut Vec<[f64; 3]>, k: usize, z: f64, up: bool| {
        let first = points.len();
        for j in 0..=ny {
            for i in 0..=nx {
                let inner = i > 0 && i < nx && j > 0 && j < ny;
                let mut shift = || if inner { 0.3 * (rng.uniform() - 0.5) } else { 0. };
                let x = WIDTH * (k as f64 + (i as f64 + shift()) / nx as f64);
                points.push([x, DEPTH * (j as f64 + shift()) / ny as f64, z]);
            }
        }
        for j in 0..ny {
            for i in 0..nx {
                let at = |i: usize, j: usize| (first + j * (nx + 1) + i) as u64;
                let cell = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                if up {
                    triangles.extend([[cell[0], cell[1], cell[2]], [cell[0], cell[2], cell[3]]]);
                } else if !hole(WIDTH * (k as f64 + i as f64 / nx as f64), DEPTH * j as f64 / ny as f64) {
                    triangles.extend([[cell[0], cell[2], cell[1]], [cell[0], cell[3], cell[2]]]);
                }
            }
        }
        first
    };
    let top = steps.iter().enumerate().map(|(k, z)| patch(&mut points, k, *z, true)).collect::<Vec<_>>();
    let tops = points.len();
    let bottom = (0..3).map(|k| patch(&mut points, k, 0., false)).collect::<Vec<_>>();
    let wall = |a: usize, b: usize, c: usize, d: usize, triangles: &mut Vec<[u64; 3]>| {
        let [a, b, c, d] = [a, b, c, d].map(|v| v as u64);
        triangles.extend([[a, b, c], [a, c, d]]);
    };
    for k in 0..3 {
        for i in 0..nx {
            let far = ny * (nx + 1);
            wall(bottom[k] + i, bottom[k] + i + 1, top[k] + i + 1, top[k] + i, &mut triangles);
            wall(bottom[k] + far + i + 1, bottom[k] + far + i, top[k] + far + i, top[k] + far + i + 1, &mut triangles);
        }
    }
    for j in 0..ny {
        let (l, r) = (j * (nx + 1), j * (nx + 1) + nx);
        let up = nx + 1;
        wall(bottom[0] + l + up, bottom[0] + l, top[0] + l, top[0] + l + up, &mut triangles);
        wall(bottom[2] + r, bottom[2] + r + up, top[2] + r + up, top[2] + r, &mut triangles);
        for k in 0..2 {
            if steps[k] != steps[k + 1] {
                wall(top[k] + r + up, top[k] + r, top[k + 1] + l, top[k + 1] + l + up, &mut triangles);
            }
        }
    }
    (Mesh::from_points(FRAME, &points, &triangles).unwrap(), tops)
}

/// A body with straight edges and planar faces: each face lists its corners counter-clockwise seen
/// from outside.
pub fn planar_body(corners: &[[f64; 3]], faces: &[Vec<usize>]) -> Body {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let unit = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        (v.map(|x| x / l + 0.), l)
    };
    let mut b = BodyBuilder::new([0x51; 16]);
    for c in corners {
        b.add_vertex(*c, None);
    }
    let mut edges = std::collections::BTreeMap::new();
    let mut made = Vec::new();
    let mut coedges = 0;
    for face in faces {
        let [p, q, r] = [corners[face[0]], corners[face[1]], corners[face[2]]];
        let (x, _) = unit(sub(q, p));
        let y = sub(r, q);
        let (axis, _) = unit([x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]]);
        let mut loop_edges = Vec::new();
        for (i, &from) in face.iter().enumerate() {
            let to = face[(i + 1) % face.len()];
            let (lo, hi) = (from.min(to), from.max(to));
            let next = edges.len();
            let edge = *edges.entry((lo, hi)).or_insert_with(|| {
                let (dir, length) = unit(sub(corners[hi], corners[lo]));
                let line =
                    CurveDef::analytic(CurveParams::Line { frame: Frame { origin: corners[lo], axis, ref_dir: dir } })
                        .unwrap();
                b.add_edge(Some(line), lo, hi, [0., length], None);
                next
            });
            b.add_coedge(edge, if from == lo { Sense::Same } else { Sense::Reversed }, None, None);
            loop_edges.push(coedges);
            coedges += 1;
        }
        let l = b.add_loop(loop_edges, true, None);
        let plane = SurfaceParams::Plane { frame: Frame { origin: p, axis, ref_dir: x } };
        made.push(b.add_face(SurfaceDef::analytic(plane).unwrap(), Sense::Same, vec![l], None));
    }
    b.add_shell(made, true);
    b.build().unwrap()
}

/// The stepped plate as a body. Faces 0, 1 and 2 are the bottom of its three regions.
pub fn step_plate_body() -> Body {
    step_plate_body_at(|q| q)
}
/// No axis stays along another one, and no entry is exact in binary.
pub fn turned([x, y, z]: [f64; 3]) -> [f64; 3] {
    let (s, c) = (40. / 41., 9. / 41.);
    let (x, y) = (c * x - s * y, s * x + c * y);
    [x, 0.6 * y - 0.8 * z, 0.8 * y + 0.6 * z]
}
/// The body moved by `put`, a rotation.
pub fn step_plate_body_at(put: impl Fn([f64; 3]) -> [f64; 3]) -> Body {
    let mut corners = Vec::new();
    let mut at = |x: f64, y: f64, z: f64| {
        let p = [x * WIDTH, y * DEPTH, z];
        corners.iter().position(|c| *c == p).unwrap_or_else(|| {
            corners.push(p);
            corners.len() - 1
        })
    };
    let [a, b, c] = STEPS;
    let mut faces: Vec<Vec<usize>> = Vec::new();
    for k in 0..3 {
        let x = k as f64;
        faces.push(vec![at(x, 0., 0.), at(x, 1., 0.), at(x + 1., 1., 0.), at(x + 1., 0., 0.)]);
    }
    for (k, z) in STEPS.into_iter().enumerate() {
        let x = k as f64;
        faces.push(vec![at(x, 0., z), at(x + 1., 0., z), at(x + 1., 1., z), at(x, 1., z)]);
    }
    let sides = [
        vec![(0., 0.), (1., 0.), (1., a), (0., a)],
        vec![(1., 0.), (2., 0.), (2., b), (1., b), (1., a)],
        vec![(2., 0.), (3., 0.), (3., c), (2., c), (2., b)],
    ];
    for side in &sides {
        faces.push(side.iter().map(|&(x, z)| at(x, 0., z)).collect());
        faces.push(side.iter().rev().map(|&(x, z)| at(x, 1., z)).collect());
    }
    for (x, lo, hi) in [(0., 0., a), (1., a, b), (2., b, c)] {
        faces.push(vec![at(x, 1., lo), at(x, 0., lo), at(x, 0., hi), at(x, 1., hi)]);
    }
    faces.push(vec![at(3., 0., 0.), at(3., 1., 0.), at(3., 1., c), at(3., 0., c)]);
    let corners: Vec<[f64; 3]> = corners.into_iter().map(put).collect();
    planar_body(&corners, &faces)
}

/// An icosahedron with radius `r` whose faces are halved `depth` times, every vertex on the sphere.
pub fn icosphere(r: f64, depth: usize) -> Mesh {
    let g = (1. + 5f64.sqrt()) / 2.;
    let on = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        v.map(|x| r * x / l)
    };
    let mut points: Vec<[f64; 3]> = [
        [-1., g, 0.],
        [1., g, 0.],
        [-1., -g, 0.],
        [1., -g, 0.],
        [0., -1., g],
        [0., 1., g],
        [0., -1., -g],
        [0., 1., -g],
        [g, 0., -1.],
        [g, 0., 1.],
        [-g, 0., -1.],
        [-g, 0., 1.],
    ]
    .map(on)
    .to_vec();
    let mut faces: Vec<[u64; 3]> = vec![
        [0, 11, 5],
        [0, 5, 1],
        [0, 1, 7],
        [0, 7, 10],
        [0, 10, 11],
        [1, 5, 9],
        [5, 11, 4],
        [11, 10, 2],
        [10, 7, 6],
        [7, 1, 8],
        [3, 9, 4],
        [3, 4, 2],
        [3, 2, 6],
        [3, 6, 8],
        [3, 8, 9],
        [4, 9, 5],
        [2, 4, 11],
        [6, 2, 10],
        [8, 6, 7],
        [9, 8, 1],
    ];
    for _ in 0..depth {
        let mut mid = std::collections::BTreeMap::new();
        let mut half = |a: u64, b: u64, points: &mut Vec<[f64; 3]>| {
            *mid.entry((a.min(b), a.max(b))).or_insert_with(|| {
                let (p, q) = (points[a as usize], points[b as usize]);
                points.push(on([p[0] + q[0], p[1] + q[1], p[2] + q[2]]));
                points.len() as u64 - 1
            })
        };
        faces = faces
            .iter()
            .flat_map(|&[a, b, c]| {
                let (x, y, z) = (half(a, b, &mut points), half(b, c, &mut points), half(c, a, &mut points));
                [[a, x, z], [x, b, y], [z, y, c], [x, y, z]]
            })
            .collect();
    }
    Mesh::from_points(FRAME, &points, &faces).unwrap()
}

pub fn area(m: &Mesh) -> f64 {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    m.triangles()
        .map(|t| {
            let [a, b, c] = t.map(|i| m.vertex(i).unwrap());
            let (u, v) = (sub(b, a), sub(c, a));
            let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() / 2.
        })
        .sum()
}

// ------------------------------------------------------------------ the edge plate

/// A 200 mm by 100 mm plate at z = 0 whose edge `e2` runs along y at x = 100 mm.
pub fn plate_body() -> Body {
    let corners = [[-0.1, -0.05, 0.], [0.1, -0.05, 0.], [0.1, 0.05, 0.], [-0.1, 0.05, 0.]];
    let mut b = BodyBuilder::new([9; 16]);
    let v: Vec<usize> =
        corners.iter().enumerate().map(|(i, p)| b.add_vertex(*p, Some(&format!("v{}", i + 1)))).collect();
    let up = [0., 0., 1.];
    let along = [[1., 0., 0.], [0., 1., 0.], [-1., 0., 0.], [0., -1., 0.]];
    let coedges = (0..4)
        .map(|i| {
            let frame = Frame { origin: corners[i], axis: up, ref_dir: along[i] };
            let curve = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
            let length = if i % 2 == 0 { 0.2 } else { 0.1 };
            let e = b.add_edge(Some(curve), v[i], v[(i + 1) % 4], [0., length], Some(&format!("e{}", i + 1)));
            b.add_coedge(e, Sense::Same, None, None)
        })
        .collect();
    let outer = b.add_loop(coedges, true, None);
    let frame = Frame { origin: [0.; 3], axis: up, ref_dir: [1., 0., 0.] };
    let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap();
    let face = b.add_face(plane, Sense::Same, vec![outer], Some("top"));
    b.add_shell(vec![face], false);
    b.build().unwrap()
}

/// A mesh fixture of SCAN.EDGE.MESHBND, in the frame `FRAME`.
pub fn edge_fixture(name: &str) -> Mesh {
    let path = format!("{}/../../fixtures/scan/{name}/mesh.txt", env!("CARGO_MANIFEST_DIR"));
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let words: Vec<&str> = line.split(' ').collect();
        match words[0] {
            "v" => points.push([1, 2, 3].map(|k| words[k].parse::<f64>().unwrap())),
            "t" => triangles.push([1, 2, 3].map(|k| words[k].parse::<u64>().unwrap())),
            _ => {}
        }
    }
    Mesh::from_points(FRAME, &points, &triangles).unwrap()
}

/// A capped cylinder about z from 0 to `height`, moved by the rotation `put`.
pub fn cylinder_body(radius: f64, height: f64, put: impl Fn([f64; 3]) -> [f64; 3]) -> Body {
    let frame = |origin, axis, ref_dir| Frame { origin: put(origin), axis: put(axis), ref_dir: put(ref_dir) };
    let (up, x) = ([0., 0., 1.], [1., 0., 0.]);
    let mut b = BodyBuilder::new([0x52; 16]);
    let ends = [0., height].map(|z| {
        let v = b.add_vertex(put([radius, 0., z]), None);
        let circle = CurveDef::analytic(CurveParams::Circle { frame: frame([0., 0., z], up, x), radius }).unwrap();
        (v, b.add_edge(Some(circle), v, v, [0., TAU], None))
    });
    let line = CurveDef::analytic(CurveParams::Line { frame: frame([radius, 0., 0.], x, up) }).unwrap();
    let seam = b.add_edge(Some(line), ends[0].0, ends[1].0, [0., height], None);
    let side = [(ends[0].1, Sense::Same), (seam, Sense::Same), (ends[1].1, Sense::Reversed), (seam, Sense::Reversed)]
        .map(|(e, s)| b.add_coedge(e, s, None, None));
    let side = b.add_loop(side.to_vec(), true, None);
    let round = SurfaceDef::analytic(SurfaceParams::Cylinder { frame: frame([0.; 3], up, x), radius }).unwrap();
    let mut faces = vec![b.add_face(round, Sense::Same, vec![side], None)];
    for (e, s, z, axis) in [(ends[0].1, Sense::Reversed, 0., [0., 0., -1.]), (ends[1].1, Sense::Same, height, up)] {
        let c = b.add_coedge(e, s, None, None);
        let l = b.add_loop(vec![c], true, None);
        let flat = SurfaceDef::analytic(SurfaceParams::Plane { frame: frame([0., 0., z], axis, x) }).unwrap();
        faces.push(b.add_face(flat, Sense::Same, vec![l], None));
    }
    b.add_shell(faces, true);
    b.build().unwrap()
}
