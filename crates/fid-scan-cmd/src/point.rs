//! What a comparison point reads (spec node `SCAN.CMP.CPT`): places on a nominal or in a field, and
//! the deviation of actual data there. The points themselves, their tolerances and results belong to
//! `fid-scan-cpt`.
use super::*;
use fid_geo_cad::{Sense, SurfaceDef};
use fid_geo_frame::{Transform, XformError};
use fid_geo_index::PointTree;
use fid_geo_nurbs::Surface as _;
use fid_geo_types::FrameRef;
use fid_scan_cmp::dev::{deviation_vector, DevParams};
use fid_scan_cmp::Method;

type V3 = [f64; 3];
/// The kind of the record that holds the latest result of a comparison point. Its element ID is that
/// of the characteristic.
pub const POINT_RESULT: &str = "comparison_point";

/// One nominal place to look from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Probe {
    pub position: V3,
    /// Unit vector out of the nominal material.
    pub direction: V3,
    /// How far to look, in metres.
    pub search_radius: f64,
    /// Largest angle between `direction` and the normal of the actual surface, in radians.
    pub max_angle: f64,
}

fn invalid() -> Error {
    Error::new("scan.cmp.invalid_parameter")
}

impl Project {
    /// The algorithm ID of [`Project::read_probes`].
    pub fn probe_algorithm() -> &'static str {
        Method::Normal.algorithm()
    }

    /// The frame of a CAD body, mesh or cloud.
    pub fn frame_of(&self, id: Uuid) -> Result<FrameRef> {
        match self.elements.get(&id) {
            Some(Element::Cad { frame, .. }) => Ok(*frame),
            Some(Element::Cloud(c)) => Ok(c.data.frame()),
            _ => Ok(self.mesh(id)?.mesh().frame()),
        }
    }

    /// The point of a CAD face at the surface parameters `uv` and the normal out of the material.
    pub fn face_point(&self, cad: Uuid, face: &str, [u, v]: [f64; 2]) -> Result<(V3, V3)> {
        let Some(Element::Cad { body, .. }) = self.elements.get(&cad) else { return Err(invalid()) };
        let named = edge::entity(body.faces().iter().map(|f| f.id()), face)?;
        let face = body.faces().iter().find(|f| *f.id() == named).ok_or_else(invalid)?;
        let read = |s: &SurfaceDef| -> Option<(V3, V3)> {
            if let Some(a) = s.as_analytic() {
                Some((a.eval(u, v, 0).ok()?.p, a.normal(u, v).ok()??))
            } else {
                let n = s.as_nurbs()?;
                Some((n.eval(u, v, 0).ok()?.p, n.normal(u, v).ok()??))
            }
        };
        let (at, n) = read(face.surface()).ok_or_else(|| Error::new("scan.cmp.bad_direction"))?;
        Ok((at, if face.sense() == Sense::Reversed { n.map(|x| 0. - x) } else { n }))
    }

    /// Where the actual surface lies from every probe, as vectors in the probes' frame `frame`, or
    /// `None` without a match. A mesh is read where it was measured, not where a hole was filled.
    pub fn read_probes(
        &self,
        actual: Uuid,
        alignment: Option<Uuid>,
        frame: FrameRef,
        probes: &[Probe],
    ) -> Result<Vec<Option<V3>>> {
        let (from, pose) = match alignment {
            None => (frame, None),
            Some(id) => match self.elements.get(&id) {
                Some(Element::Alignment { from, to, pose }) if *to == frame => (*from, Some(*pose)),
                Some(Element::Alignment { .. }) => return Err(Error::new("geo.frame.mismatch")),
                _ => return Err(invalid()),
            },
        };
        if self.frame_of(actual)? != from {
            return Err(Error::new("geo.frame.mismatch"));
        }
        let turn = |_: XformError| invalid();
        let back = pose.map(|p| Transform::Rigid(p).inverse().map_err(turn)).transpose()?;
        let measured: Option<Vec<bool>> = match self.elements.get(&actual) {
            Some(Element::DerivedMesh(_)) => {
                let view = self.mesh(actual)?;
                view.has_attribute()
                    .then(|| (0..view.mesh().triangle_count()).map(|t| view.synthesized(t) == Some(false)).collect())
            }
            _ => None,
        };
        compare::run_target(self, actual, measured.as_deref(), true, compare::MIN_NORMALS, |surface| {
            let read = |p: &Probe| {
                let (mut at, mut n) = (p.position, p.direction);
                if let Some(t) = &back {
                    at = t.apply_point(&at).map_err(turn)?;
                    n = t.apply_dir(&n).map_err(turn)?;
                }
                let params =
                    DevParams { method: Method::Normal, max_distance: p.search_radius, max_angle: p.max_angle };
                let found =
                    deviation_vector(at, n, surface, &params).map_err(|e| Error::with(e.code(), e.to_string()))?.ok();
                match (found, pose) {
                    (Some(v), Some(p)) => Transform::Rigid(p).apply_dir(&v).map(Some).map_err(turn),
                    (found, _) => Ok(found),
                }
            };
            probes.iter().map(read).collect()
        })
    }

    /// The point of a field at an index, or the one nearest to a position within `snap`.
    pub fn field_point(&self, field: Uuid, at: FieldPlace) -> Result<(u64, V3)> {
        let missing = || Error::new("scan.cmp.field_not_found");
        let scalar = self.scalar(field).ok_or_else(missing)?;
        let points = label::points(self, scalar.source, scalar.values.len())?;
        let index = match at {
            FieldPlace::Index(i) => i,
            FieldPlace::Near(q, snap) => {
                let tree = PointTree::build(points, 1).map_err(|_| invalid())?;
                let near = tree.knn(points, q, 1).map_err(|_| invalid())?;
                near.first().filter(|n| n.dist2 <= snap * snap).ok_or_else(invalid)?.index
            }
        };
        Ok((index, points.point(index).ok_or_else(invalid)?))
    }

    /// Keeps `value` as the latest result of the comparison point `id`.
    pub fn set_point_result(&mut self, id: Uuid, value: CValue) -> Result<()> {
        if self.elements.contains_key(&id) && self.record(id, POINT_RESULT).is_none() {
            return Err(Error::new("scan.id_collision"));
        }
        self.elements.insert(id, Record::element(POINT_RESULT, id, value)?);
        Ok(())
    }
}

/// How a point of a field is named.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldPlace {
    Index(u64),
    Near(V3, f64),
}
