//! `mesh.close@1` (spec node `SCAN.MESHOP.HOLES.CLOSE`): fix the topology, fill every loop, and
//! deliver a mesh without boundary and non-manifold edges, or say what stands in the way and where.
//! No measured triangle is removed for a fill.
use super::{Origin, Repaired, TopoStats};
use crate::defects::{detect_defects_asking, half_edges, split_fans, DefectOptions};
use crate::edit::{add, area, norm, positive, scale, sub, Result, Tri, BAD, V};
use crate::holes::fair::fair_patch;
use crate::holes::flat::{boundary, loops, triangulate_loop, Hole, Shape};
use crate::{
    MeshOp, MeshOpBuilder, MeshOpError, MeshOpOutput, OpParams, ParamsWriter, Registered, VerifiedMeshView,
    DEFAULT_DEGENERATE_AREA,
};
use fid_types::Determinism;

/// What keeps a mesh from closing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Obstacle {
    SelfIntersectingFill,
    NonManifoldVertex,
    NonManifoldEdge,
    NonOrientable,
}
impl Obstacle {
    pub fn as_str(self) -> &'static str {
        match self {
            Obstacle::SelfIntersectingFill => "self_intersecting_fill",
            Obstacle::NonManifoldVertex => "non_manifold_vertex",
            Obstacle::NonManifoldEdge => "non_manifold_edge",
            Obstacle::NonOrientable => "non_orientable",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CloseError {
    Op(MeshOpError),
    Obstructed {
        kind: Obstacle,
        /// The loop whose fill is in the way: its lowest vertex after the topology repair.
        loop_id: Option<u64>,
        /// A point there in metres.
        location: V,
    },
}
impl CloseError {
    pub fn code(&self) -> &'static str {
        match self {
            CloseError::Op(e) => e.code(),
            CloseError::Obstructed { .. } => "scan.mesh.close_obstructed",
        }
    }
}
impl From<MeshOpError> for CloseError {
    fn from(e: MeshOpError) -> Self {
        CloseError::Op(e)
    }
}

struct Params(Shape);
impl OpParams for Params {
    fn write(&self, w: &mut ParamsWriter) -> Result<()> {
        self.0.write(w)
    }
}
struct Close<'a>(&'a Repaired);
impl MeshOp for Close<'_> {
    const ID: &'static str = "mesh.close@1";
    const DETERMINISM: Determinism = Determinism::D0;
    type Params = Params;
    fn run(&self, i: &[VerifiedMeshView<'_>], _: &Params, out: &mut MeshOpBuilder<'_, '_>) -> Result<()> {
        self.0.write(i, out)
    }
}

/// The closed mesh, one row per filled loop and what the topology repair did.
pub fn close(
    input: VerifiedMeshView<'_>,
    shape: Shape,
) -> std::result::Result<(MeshOpOutput, Vec<Hole>, TopoStats), CloseError> {
    if matches!(shape, Shape::Curvature { max_edge_length: Some(l) } if !positive(l)) {
        return Err(BAD.into());
    }
    let frame = input.mesh().frame();
    let mut mesh = Repaired::new(&input)?.fix_topology(DEFAULT_DEGENERATE_AREA)?;
    if let Some(seam) = mesh.stats.non_orientable.first() {
        return Err(CloseError::Obstructed { kind: Obstacle::NonOrientable, loop_id: None, location: seam.location });
    }
    let open = mesh.mesh(frame)?;
    let measured = mesh.triangles.len();
    let mut holes: Vec<Hole> = Vec::new();
    // The loop each new triangle belongs to.
    let mut patch_of: Vec<u64> = Vec::new();
    for ring in loops(&open)? {
        input.poll()?;
        let id = ring[0];
        let at = |v: u64| mesh.points.get(v as usize).copied().ok_or(BAD);
        let mut perimeter = 0.;
        for (a, b) in boundary(&ring) {
            perimeter += norm(sub(at(a)?, at(b)?))?;
        }
        let mut patch = triangulate_loop(&ring, &open)?;
        if let Shape::Curvature { max_edge_length } = shape {
            let length = max_edge_length.unwrap_or(perimeter / ring.len() as f64);
            fair_patch(&open, &mut patch, length, &mut mesh.points)?;
            mesh.rows.resize(mesh.points.len(), None);
        }
        let mut total = 0.;
        for &t in &patch {
            total += area(&mesh.points, t)?;
        }
        holes.push(Hole { id, perimeter, area: total, triangles: patch.len() as u64, shape });
        patch_of.extend(patch.iter().map(|_| id));
        mesh.triangles.extend(patch.into_iter().map(|t| (t, Origin::Created)));
    }
    let blocked = |kind, i: usize, location| CloseError::Obstructed {
        kind,
        loop_id: i.checked_sub(measured).and_then(|k| patch_of.get(k).copied()),
        location,
    };
    let triangles: Vec<Tri> = mesh.triangles.iter().map(|t| t.0).collect();
    let options = DefectOptions { max_locations: usize::MAX, ..Default::default() };
    // The higher triangle of a pair is the new one if any is.
    input.poll()?;
    let crossing = detect_defects_asking(&mesh.mesh(frame)?, &options, &|| input.view().is_cancelled())?
        .self_intersections
        .locations;
    if let Some(l) = crossing.iter().find(|l| l.ids[1] as usize >= measured) {
        return Err(blocked(Obstacle::SelfIntersectingFill, l.ids[1] as usize, l.point));
    }
    if let Some(g) = half_edges(&triangles).chunk_by(|a, b| a.0 == b.0).find(|g| g.len() != 2) {
        let [a, b] = g[0].0.map(|v| mesh.points[v as usize]);
        let last = g.last().map_or(0, |e| e.1);
        return Err(blocked(Obstacle::NonManifoldEdge, last, scale(add(a, b), 0.5)));
    }
    if let Some((v, fans)) = split_fans(&triangles).first() {
        let last = fans.iter().flatten().copied().fold(0, usize::max);
        return Err(blocked(Obstacle::NonManifoldVertex, last, mesh.points[*v as usize]));
    }
    let out = Registered::new(Close(&mesh))?.run(&[input], &Params(shape))?;
    Ok((out, holes, mesh.stats))
}
