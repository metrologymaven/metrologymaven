//! Reverse the directed boundary half-edges, so every new triangle meets
//! each existing neighbour with opposite winding.
use crate::{edit::*, MeshOpError, MeshOpOutput, ParamsWriter, VerifiedMeshView};
use fid_geo_types::Mesh;
use std::collections::{BTreeMap, BTreeSet};
const UNKNOWN: MeshOpError = MeshOpError::Op { code: "scan.mesh.unknown_loop" };

#[derive(Debug, Clone, Copy)]
pub enum Which {
    Below(f64),
    Loop(u64),
    Edge([u64; 2]),
}
impl Which {
    pub(crate) fn write(self, w: &mut ParamsWriter) -> Result<()> {
        match self {
            Self::Below(x) => w.f64("max_perimeter", x),
            Self::Loop(id) => w.u64("loop_id", id),
            Self::Edge([a, b]) => {
                w.u64("edge_a", a)?;
                w.u64("edge_b", b)
            }
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub enum Shape {
    Flat,
    Curvature { max_edge_length: Option<f64> },
}
impl Shape {
    pub fn name(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Curvature { .. } => "curvature",
        }
    }
    pub(crate) fn write(self, w: &mut ParamsWriter) -> Result<()> {
        w.str("shape", self.name())?;
        if let Self::Curvature { max_edge_length: Some(l) } = self {
            w.f64("max_edge_length", l)?;
        }
        Ok(())
    }
}
#[derive(Debug)]
pub struct Hole {
    pub id: u64,
    pub perimeter: f64,
    pub area: f64,
    pub triangles: u64,
    pub shape: Shape,
}

/// The boundary loops, each against the winding of its triangles and from its lowest vertex.
pub(crate) fn loops(mesh: &Mesh) -> Result<Vec<Vec<u64>>> {
    let counts = edges(mesh);
    let mut next = BTreeMap::new();
    for t in mesh.triangles() {
        for [a, b, _] in sides(t) {
            if counts.get(&edge(a, b)).is_some_and(|e| e.len() == 1) && next.insert(b, a).is_some() {
                return Err(BAD);
            }
        }
    }
    let mut out = Vec::new();
    while let Some((&first, _)) = next.first_key_value() {
        let mut ring = Vec::new();
        let mut j = first;
        loop {
            ring.push(j);
            j = next.remove(&j).ok_or(BAD)?;
            if j == first {
                break;
            }
        }
        if ring.len() < 3 {
            return Err(BAD);
        }
        out.push(ring);
    }
    Ok(out)
}
pub(crate) fn boundary(r: &[u64]) -> impl Iterator<Item = (u64, u64)> + '_ {
    r.iter().copied().zip(r.iter().copied().cycle().skip(1))
}
/// The external edge normals are also used for the maximum dihedral cost.
pub fn triangulate_loop(ring: &[u64], mesh: &Mesh) -> Result<Vec<Tri>> {
    if ring.len() < 3
        || ring.iter().copied().collect::<BTreeSet<_>>().len() != ring.len()
        || ring.iter().any(|&i| i >= mesh.vertex_count())
    {
        return Err(BAD);
    }
    let v = vertices(mesh)?;
    let mut faces = BTreeMap::new();
    for t in mesh.triangles() {
        for [a, b, _] in sides(t) {
            faces.insert(edge(a, b), normal(&v, t)?);
        }
    }
    triangulate(ring, &v, &faces)
}
#[derive(Clone, Copy)]
struct Cost {
    area: f64,
    bend: f64,
    pivot: usize,
    n: V,
}
fn triangulate(r: &[u64], v: &[V], faces: &BTreeMap<[u64; 2], V>) -> Result<Vec<Tri>> {
    let n = r.len();
    if n > 2000 {
        let mut chord = None;
        for i in 0..n {
            for j in i + n / 4..n.min(i + n - n / 4 + 1) {
                let d = norm(sub(point(v, r[i])?, point(v, r[j])?))?;
                if chord.is_none_or(|(best, _, _)| d.total_cmp(&best).is_lt()) {
                    chord = Some((d, i, j));
                }
            }
        }
        let (_, i, j) = chord.ok_or(BAD)?;
        let other = r[j..].iter().chain(&r[..=i]).copied().collect::<Vec<_>>();
        let mut result = triangulate(&r[i..=j], v, faces)?;
        result.extend(triangulate(&other, v, faces)?);
        return Ok(result);
    }
    let blank = Cost { area: f64::INFINITY, bend: 0., pivot: 0, n: [0.; 3] };
    let mut dp = vec![blank; n * n];
    for i in 0..n - 1 {
        dp[i * n + i + 1] = Cost { area: 0., n: faces.get(&edge(r[i], r[i + 1])).copied().unwrap_or([0.; 3]), ..blank };
    }
    let bend = |a: V, b: V| -> Result<f64> {
        let d = norm(a)? * norm(b)?;
        if d > 0. {
            let c = dot(a, b) / d;
            let c = if c < -1. { -1. } else { c };
            return Ok(1. - if c > 1. { 1. } else { c });
        }
        Ok(0.)
    };
    for len in 2..n {
        for i in 0..n - len {
            let j = i + len;
            for k in i + 1..j {
                let (l, u) = (dp[i * n + k], dp[k * n + j]);
                let normal = normal(v, [r[i], r[k], r[j]])?;
                let size = norm(normal)? * 0.5;
                let area = size + l.area + u.area;
                if size == 0. || !area.is_finite() {
                    continue;
                }
                let mut worst = l.bend;
                let end = if len == n - 1 { faces.get(&edge(r[i], r[j])).copied().unwrap_or([0.; 3]) } else { [0.; 3] };
                for cost in [u.bend, bend(normal, l.n)?, bend(normal, u.n)?, bend(normal, end)?] {
                    if cost.total_cmp(&worst).is_gt() {
                        worst = cost;
                    }
                }
                let cur = &mut dp[i * n + j];
                let better = area.total_cmp(&cur.area).then(worst.total_cmp(&cur.bend)).then(r[k].cmp(&r[cur.pivot]));
                if better.is_lt() {
                    *cur = Cost { area, bend: worst, pivot: k, n: normal };
                }
            }
        }
    }
    let mut stack = vec![(0, n - 1)];
    let mut out = Vec::new();
    while let Some((i, j)) = stack.pop() {
        if j <= i + 1 {
            continue;
        }
        let k = dp[i * n + j].pivot;
        if k <= i || k >= j {
            return Err(BAD);
        }
        out.push([r[i], r[k], r[j]]);
        stack.extend([(k, j), (i, k)]);
    }
    Ok(out)
}

pub fn fill(input: VerifiedMeshView<'_>, params: &Params) -> Result<(MeshOpOutput, Vec<Hole>)> {
    let Action::Fill { which, shape } = params.action else { return Err(BAD) };
    if matches!(which,Which::Below(x) if !positive(x))
        || matches!(shape,Shape::Curvature{max_edge_length:Some(x)} if !positive(x))
    {
        return Err(BAD);
    }
    let mesh = input.mesh();
    let mut plan = Plan::new(mesh)?;
    let mut report = Vec::new();
    for ring in loops(mesh)? {
        let id = ring[0];
        let mut perimeter = 0.;
        for (a, b) in boundary(&ring) {
            perimeter += norm(sub(point(&plan.vertices, a)?, point(&plan.vertices, b)?))?;
        }
        let take = match which {
            Which::Loop(i) => i == id,
            Which::Below(x) => perimeter < x,
            Which::Edge([a, b]) => boundary(&ring).any(|(x, y)| edge(a, b) == edge(x, y)),
        };
        if !take {
            continue;
        }
        let mut patch = triangulate_loop(&ring, mesh)?;
        if let Shape::Curvature { max_edge_length } = shape {
            let l = max_edge_length.unwrap_or(perimeter / ring.len() as f64);
            super::fair::fair_patch(mesh, &mut patch, l, &mut plan.vertices)?;
        }
        let mut total = 0.;
        for &t in &patch {
            total += area(&plan.vertices, t)?;
        }
        if !total.is_finite() {
            return Err(MeshOpError::NonFinite);
        }
        report.push(Hole { id, perimeter, area: total, triangles: patch.len() as u64, shape });
        plan.patches.extend(patch);
    }
    if report.is_empty() && !matches!(which, Which::Below(_)) {
        return Err(UNKNOWN);
    }
    Ok((publish(input, params, &plan)?, report))
}
