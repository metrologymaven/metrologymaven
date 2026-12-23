//! Resolve actors on each presented frame. A missing transform has no fallback pose.
use super::{
    bind, empty, offset,
    path::{line, Stroke},
    sub, Screen,
};
use crate::scene::idtab::{IdError, IdTable, Identity};
use fid_geo_frame::{FrameId, FrameTree, Transform};
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{Mesh, Scene, Triangle, Vertex},
    state::ViewState,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Instrument,
    Station,
    Machine,
    Fixture,
}
pub struct Node<'a> {
    pub entity: Uuid,
    pub frame: FrameId,
    pub kind: Kind,
    pub size_px: u16,
    pub axes: bool,
    /// Local, metre-valued geometry. None requests a parametric symbol.
    pub mesh: Option<&'a Mesh>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Diagnostic {
    UnresolvedFrame { entity: Uuid, frame: FrameId },
    InvalidMesh { entity: Uuid },
}

pub fn draw(
    nodes: &[Node<'_>],
    tree: &FrameTree,
    view: &ViewState,
    ids: &mut IdTable,
    scene: &mut Scene,
) -> Result<Vec<Diagnostic>, IdError> {
    let screen = Screen::new(view);
    let mut diagnostics = Vec::new();
    for node in nodes {
        let Node { entity, frame, .. } = *node;
        let Ok(pose) = tree.resolve(frame, tree.world()) else {
            diagnostics.push(Diagnostic::UnresolvedFrame { entity, frame });
            continue;
        };
        let id = bind(ids, Identity::Entity(entity))?;
        match project(node, &pose, id, &screen) {
            Some(mesh) if !mesh.triangles.is_empty() => scene.meshes.push(mesh),
            None => diagnostics.push(Diagnostic::InvalidMesh { entity }),
            _ => {}
        }
    }
    Ok(diagnostics)
}

fn project(node: &Node<'_>, pose: &Transform, id: u32, screen: &Screen) -> Option<Mesh> {
    let mut mesh = empty(node.entity);
    let p = pose.apply_point(&[0.; 3]).ok()?;
    let radius = 0.5 * f64::from(node.size_px.max(24));
    if let Some(source) = node.mesh {
        mesh.mode = source.mode;
        for vertex in &source.vertices {
            mesh.vertices.push(Vertex {
                position: pose.apply_point(&vertex.position).ok()?,
                normal: pose.apply_dir(&vertex.normal).ok()?,
                deviation_m: vertex.deviation_m,
            });
        }
        for t in &source.triangles {
            source.triangle(t)?;
            mesh.triangles.push(Triangle { id: [id, t.id[1]], ..*t });
        }
    } else if screen.visible(p) {
        // A faceted sunburst, chamfered square, cog and diamond respectively.
        let (sides, inner, colour) = match node.kind {
            Kind::Instrument => (12, 0.65, [0.21, 0.58, 0.93]),
            Kind::Station => (8, 1.2, [0.94, 0.55, 0.24]),
            Kind::Machine => (24, 0.78, [0.65, 0.50, 0.91]),
            Kind::Fixture => (4, 1., [0.37, 0.74, 0.79]),
        };
        let normal = sub([0.; 3], screen.dir);
        mesh.vertices.push(Vertex::at(p, normal));
        for i in 0..sides {
            let angle = f64::from(i) * std::f64::consts::TAU / f64::from(sides);
            let r = radius * if i % 2 == 0 { 1. } else { inner };
            mesh.vertices.push(Vertex::at(screen.shift(p, [angle.cos() * r, angle.sin() * r]), normal));
            mesh.triangles.push(Triangle {
                id: [id, 0],
                corners: [0, 1 + i, 1 + (i + 1) % sides],
                colour,
                paint: Default::default(),
            });
        }
    }
    if node.axes && screen.visible(p) {
        for (axis, colour) in [[0.95, 0.2, 0.1], [0.2, 0.95, 0.4], [0.2, 0.45, 1.]].into_iter().enumerate() {
            let mut d = [0.; 3];
            d[axis] = 1.;
            let tip = offset(p, pose.apply_dir(&d).ok()?, 2. * radius * screen.scale(p));
            let stroke = Stroke { token: "actor.axis", colour, run_px: 1e6, gap_px: 0. };
            line(&mut mesh, screen, [p, tip], 2., stroke, [id, 1 + axis as u32]);
        }
    }
    Some(mesh)
}
