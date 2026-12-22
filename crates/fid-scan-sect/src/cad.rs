//! The nominal section of a CAD body (REQ-SCAN.SECT.CUT-004): the curves of the KRN.CONS section
//! construction with the outward in-plane normal of every segment.
use crate::cut::{Curve, CutError, Nominal};
use crate::def::Plane;
use crate::vec3::{reject, unit, V3};
use fid_construct::contract::{ConstructError, UndefinedReason};
use fid_construct::deriv_sect::{
    cut_cad_body, SectionParams, SectionPlane, DEFAULT_DISTANCE_THRESHOLD_M, DEFAULT_GRAZE_ANGLE_RAD,
    DEFAULT_MAX_BISECT_DEPTH,
};
use fid_geo_cad::{Body, Face, Sense};
use fid_geo_nurbs::Surface as _;

/// The algorithm of a section curve through a CAD nominal.
pub const CAD_ALGORITHM: &str = "construct.cut_section.cad@1.0.0";

/// The outward unit normal of a face at a point on it.
fn outward(face: &Face, p: V3) -> Option<V3> {
    let s = face.surface().as_analytic()?;
    let foot = s.invert(p).ok()?;
    let n = s.normal(foot.u, foot.v).ok()??;
    Some(if face.sense() == Sense::Reversed { n.map(|x| 0.0 - x) } else { n })
}

/// Cuts all faces of `body` with chords within `tolerance` metres of the exact curves. No curve when the
/// plane misses the body.
pub fn cut_cad(body: &Body, plane: &Plane, tolerance: f64) -> Result<Nominal, CutError> {
    let failed = |e: ConstructError| {
        CutError::Nominal(match e {
            ConstructError::InvalidFeature { code, .. } => code,
            ConstructError::IllConditioned(_) => "the plane lies in a face or meets one too flatly; move it a little",
            e => e.code(),
        })
    };
    let mut size = 0.0;
    for v in body.vertices() {
        for x in v.point() {
            size = if x.abs() > size { x.abs() } else { size };
        }
    }
    let size = if size > 0.0 { size } else { 1.0 };
    let section = SectionPlane::new(plane.point(), plane.normal(), None).map_err(failed)?;
    let params = SectionParams::new(
        tolerance,
        DEFAULT_GRAZE_ANGLE_RAD,
        DEFAULT_DISTANCE_THRESHOLD_M,
        DEFAULT_MAX_BISECT_DEPTH,
        size,
    )
    .map_err(failed)?;
    let (branches, construction) = match cut_cad_body(body, None, &section, &params) {
        Ok(r) => {
            let digest = r.digest();
            (r.branches, digest.as_str().to_owned())
        }
        Err(ConstructError::Undefined { reason: UndefinedReason::PlaneMissesSurface }) => (Vec::new(), "none".into()),
        Err(e) => return Err(failed(e)),
    };
    let mut curves = Vec::new();
    for b in branches {
        let mut curve = Curve { closed: b.closed, points: b.xyz, normals: Vec::new(), sources: b.source_ids };
        for (i, id) in curve.sources.iter().enumerate() {
            let normal = curve.segment(i).and_then(|(p, q)| {
                let face = body.faces().get(usize::try_from(*id).ok()?)?;
                let middle = std::array::from_fn(|k| 0.5 * (p[k] + q[k]));
                unit(&reject(&outward(face, middle)?, &plane.normal()))
            });
            curve.normals.push(normal.unwrap_or([0.0; 3]));
        }
        curves.push(curve);
    }
    Ok(Nominal { curves, construction, algorithm: CAD_ALGORITHM.into() })
}
