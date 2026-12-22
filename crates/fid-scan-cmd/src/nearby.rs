//! The measured points beside a place, whatever later steps made of them (spec node `SCAN.CMP.CPT`,
//! REQ-014).
use super::*;
use fid_geo_frame::{Rigid, Transform, XformError};
use fid_geo_index::PointIndex;
use fid_geo_types::PointBuffer;
use fid_scan_cmp::dev::{deviation, DevParams, DevResult};
use fid_scan_cmp::Method;

type V3 = [f64; 3];

/// Points of an element that its user left out, first and last index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Excluded {
    pub element: Uuid,
    pub first: u64,
    pub last: u64,
}

/// What a value is allowed to be, along `along`, a unit vector in the frame of the nominal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Allowed {
    pub lower: f64,
    pub upper: f64,
    pub along: V3,
}

/// Measured points beside a place that deviate from the nominal by more than is allowed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outside {
    pub count: u64,
    /// Those with the largest deviations: element, index and deviation in metres.
    pub worst: Vec<(Uuid, u64, f64)>,
    /// Points left out by name.
    pub excluded: u64,
}
/// Most points named for one place.
const NAMED: usize = 10;

fn invalid() -> Error {
    Error::new("scan.cmp.invalid_parameter")
}
fn turn(_: XformError) -> Error {
    invalid()
}

impl Project {
    /// The clouds and meshes that no command made and that `id` was made from, each with the pose that
    /// takes its points into the frame of `id`.
    pub fn measured(&self, id: Uuid) -> Result<Vec<(Uuid, Rigid)>> {
        let mut out: Vec<(Uuid, Rigid)> = Vec::new();
        let mut seen = vec![(id, Rigid::IDENTITY)];
        let mut next = 0;
        while let Some(&(at, pose)) = seen.get(next) {
            next += 1;
            let element = self.elements.get(&at);
            let holds =
                |e: Option<&Element>| matches!(e, Some(Element::Cloud(_) | Element::Mesh(_) | Element::DerivedMesh(_)));
            let inputs: Vec<Uuid> = self.inputs_of(at).into_iter().filter(|i| holds(self.elements.get(i))).collect();
            if inputs.is_empty() {
                if holds(element) && !out.contains(&(at, pose)) {
                    out.push((at, pose));
                }
                continue;
            }
            // A registered scan is a version of one of the inputs, moved.
            let registration = match element {
                Some(Element::Cloud(c)) if self.is_registered(at) => c.registration.as_ref(),
                _ => None,
            };
            for i in inputs {
                let step = match registration {
                    None => (i, pose),
                    Some(r) if self.elements.get(&i).is_some_and(|e| e.digest() == r.source_digest) => {
                        let both = Transform::Rigid(pose).compose(&Transform::Rigid(r.marker.pose())).map_err(turn)?;
                        let Transform::Rigid(both) = both else { return Err(invalid()) };
                        (i, both)
                    }
                    Some(_) => continue,
                };
                if !seen.contains(&step) {
                    seen.push(step);
                }
            }
        }
        Ok(out)
    }

    /// For every probe the measured points within its search radius that face its direction and
    /// deviate from `nominal` by more than allowed. Fails when an exclusion names no measured point.
    pub fn outside(
        &self,
        actual: Uuid,
        alignment: Option<Uuid>,
        nominal: Uuid,
        probes: &[(Probe, Allowed)],
        excluded: &[Excluded],
    ) -> Result<Vec<Outside>> {
        let placed = match alignment.map(|id| self.elements.get(&id)) {
            None => Rigid::IDENTITY,
            Some(Some(Element::Alignment { pose, .. })) => *pose,
            Some(_) => return Err(invalid()),
        };
        let roots = self.measured(actual)?;
        for e in excluded {
            let points = match self.elements.get(&e.element) {
                Some(Element::Cloud(c)) => c.data.len(),
                Some(Element::Mesh(m)) => m.vertex_count(),
                _ => 0,
            };
            if e.first > e.last || e.last >= points || !roots.iter().any(|(id, _)| *id == e.element) {
                return Err(Error::with("scan.cmp.unknown_exclusion", format!("{}:{}-{}", e.element, e.first, e.last)));
            }
        }
        let mut out = vec![Outside::default(); probes.len()];
        compare::run_target(self, nominal, None, false, compare::MIN_NORMALS, |surface| {
            for (root, pose) in &roots {
                let vertices;
                let points: &PointBuffer = match self.elements.get(root) {
                    Some(Element::Cloud(c)) => c.data.buffer(),
                    Some(Element::Mesh(m)) => m.vertices(),
                    _ => {
                        vertices = self.mesh(*root)?.mesh().vertices().clone();
                        &vertices
                    }
                };
                let to = Transform::Rigid(placed).compose(&Transform::Rigid(*pose)).map_err(turn)?;
                let back = to.inverse().map_err(turn)?;
                let index = PointIndex::build(points, 1).map_err(|e| Error::new(e.code()))?;
                for ((probe, allowed), found) in probes.iter().zip(&mut out) {
                    if self.cancel.is_cancelled() {
                        return Err(Error::new("scan.cloud.cancelled"));
                    }
                    let centre = back.apply_point(&probe.position).map_err(turn)?;
                    let share = (0..3).map(|k| probe.direction[k] * allowed.along[k]).sum::<f64>();
                    let params = DevParams {
                        method: Method::Normal,
                        max_distance: probe.search_radius,
                        max_angle: probe.max_angle,
                    };
                    for near in index.radius(centre, probe.search_radius).map_err(|e| Error::new(e.code()))? {
                        let q = points.point(near.index).ok_or_else(invalid)?;
                        let q = to.apply_point(&q).map_err(turn)?;
                        let value = deviation(q, Some(probe.direction), surface, &params)
                            .map_err(|e| Error::with(e.code(), e.to_string()))?;
                        let DevResult::Valid(d) = value else { continue };
                        let d = d * share;
                        if (allowed.lower..=allowed.upper).contains(&d) {
                            continue;
                        }
                        let named = |e: &&Excluded| e.element == *root && (e.first..=e.last).contains(&near.index);
                        if excluded.iter().any(|e| named(&e)) {
                            found.excluded += 1;
                            continue;
                        }
                        found.count += 1;
                        let at = found.worst.partition_point(|w| w.2.abs() >= d.abs());
                        found.worst.insert(at, (*root, near.index, d));
                        found.worst.truncate(NAMED);
                    }
                }
            }
            Ok(())
        })?;
        Ok(out)
    }
}
