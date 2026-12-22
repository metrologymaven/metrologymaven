//! Cloud slabs around section planes (spec node `SCAN.SECT.SLICE`).
//!
//! A slab holds exactly the points with `|n . (p - p0)| <= thickness / 2`, evaluated as
//! `((dx nx) + (dy ny)) + (dz nz)` in binary64 without FMA, in ascending original index. The
//! points are read through [`PointSource`], so a chunked cloud gives the same bytes as one in
//! memory (REQ-SCAN.SECT.SLICE-007). All planes of a definition are served in one pass.
//!
//! # The 2D frame (REQ-SCAN.SECT.SLICE-002)
//!
//! - origin: the orthogonal projection of the definition's base point onto the plane. The base
//!   point is the point of a single plane, the base plane's point of a parallel series, the axis
//!   point of a radial series, and the plane's own point for a plane taken from an element;
//! - `x`: the unit projection of the reference direction. Without one it is the coordinate axis
//!   whose component of the normal is smallest in magnitude, ties `X` before `Y` before `Z`;
//! - `y = n x x`.
//!
//! # Digest
//!
//! SHA-256 of `"FIDSLICE" | 1 | cloud digest | definition digest | thickness | plane point,
//! normal | frame origin, x, y | n | n x (index u64, a f64, b f64)`, little-endian.

use crate::bytes::Layout;
use crate::def::{Plane, SectionDef, SectionKind};
use crate::vec3::{along, cross, dot, reject, sub, unit, V3};
use fid_geo_types::PointSource;
use fid_types::Digest;

/// The smallest length of a projected unit reference direction.
const MIN_REFERENCE: f64 = 1e-6;

/// Failures of a cut or a slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutError {
    /// The slab thickness is not finite and positive.
    BadThickness,
    /// The reference direction is not a unit vector or is normal to a plane.
    BadReference,
    /// The point source is inconsistent or failed.
    Source,
    /// A coordinate or a distance is not finite.
    NonFinite,
    /// A mesh index is out of range.
    Mesh,
    /// The construction of the nominal curves refused, and why.
    Nominal(&'static str),
    Cancelled,
}

impl CutError {
    pub fn code(&self) -> &'static str {
        match self {
            CutError::BadThickness => "scan.sect.bad_thickness",
            CutError::BadReference => "scan.sect.bad_definition",
            CutError::Source => "scan.sect.bad_source",
            CutError::NonFinite => "scan.sect.non_finite",
            CutError::Mesh => "scan.sect.bad_mesh",
            CutError::Nominal(_) => "scan.sect.nominal_refused",
            CutError::Cancelled => "scan.sect.cancelled",
        }
    }
}

impl std::fmt::Display for CutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())?;
        match self {
            CutError::Nominal(why) => write!(f, ": {why}"),
            _ => Ok(()),
        }
    }
}
impl std::error::Error for CutError {}

/// The in-plane coordinate system of a section plane, right-handed with the plane normal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame2d {
    pub origin: V3,
    pub x: V3,
    pub y: V3,
}

impl Frame2d {
    /// See the module documentation. A given `reference` must have unit length.
    pub fn new(plane: &Plane, base: V3, reference: Option<V3>) -> Result<Frame2d, CutError> {
        let n = plane.normal();
        let dir = match reference {
            Some(r) => {
                let len = fid_num::red::norm2(&r).map_err(|_| CutError::BadReference)?;
                if (len - 1.0).abs() > crate::def::UNIT_TOL {
                    return Err(CutError::BadReference);
                }
                r
            }
            None => {
                let mut k = 0;
                for i in 1..3 {
                    if n[i].abs() < n[k].abs() {
                        k = i;
                    }
                }
                let mut axis = [0.0; 3];
                axis[k] = 1.0;
                axis
            }
        };
        let flat = reject(&dir, &n);
        if fid_num::red::norm2(&flat).map_err(|_| CutError::BadReference)? < MIN_REFERENCE {
            return Err(CutError::BadReference);
        }
        let x = unit(&flat).ok_or(CutError::BadReference)?;
        let y = unit(&cross(&n, &x)).ok_or(CutError::BadReference)?;
        let origin = along(&base, -dot(&n, &sub(&base, &plane.point())), &n);
        if !origin.iter().all(|v| v.is_finite()) {
            return Err(CutError::NonFinite);
        }
        Ok(Frame2d { origin, x, y })
    }

    /// The plane coordinates of `p`.
    pub fn to_2d(&self, p: &V3) -> [f64; 2] {
        let d = sub(p, &self.origin);
        [dot(&d, &self.x), dot(&d, &self.y)]
    }

    /// The point with plane coordinates `q`.
    pub fn to_3d(&self, q: [f64; 2]) -> V3 {
        along(&along(&self.origin, q[0], &self.x), q[1], &self.y)
    }
}

/// The base point of a definition (module documentation); `plane` is one of its planes.
pub fn base_point(def: &SectionDef, plane: &Plane) -> V3 {
    match def.kind() {
        SectionKind::Single(p) => p.point(),
        SectionKind::Parallel(p) => p.base().point(),
        SectionKind::Radial(r) => r.axis_point(),
        SectionKind::FromElement(_) => plane.point(),
    }
}

/// The points of one slab: original indexes, ascending, and their plane coordinates in metres.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Slab {
    pub indices: Vec<u64>,
    pub points: Vec<[f64; 2]>,
    /// One per point when the cloud has normals: the outward unit normal in the plane, in the frame
    /// of the plane; zero when a point has none or it is along the plane normal.
    pub normals: Option<Vec<V3>>,
}

impl Slab {
    pub fn len(&self) -> usize {
        self.indices.len()
    }
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
    /// Takes the in-plane part of `normal(index)`, the outward normal of a point in the frame of
    /// `plane`.
    pub fn set_normals(&mut self, plane: &Plane, normal: &dyn Fn(u64) -> Option<V3>) {
        let flat = |i: &u64| normal(*i).and_then(|n| unit(&reject(&n, &plane.normal()))).unwrap_or([0.0; 3]);
        self.normals = Some(self.indices.iter().map(flat).collect());
    }
}

/// The signed distance of `p` from `plane` in metres.
pub fn signed_distance(plane: &Plane, p: &V3) -> f64 {
    dot(&sub(p, &plane.point()), &plane.normal())
}

/// Moves a source point into the frame of the planes; `None` when the result is not finite.
pub type Place<'a> = &'a dyn Fn(&V3) -> Option<V3>;

/// The slab of every plane, in one pass over the cloud (REQ-SCAN.SECT.SLICE-001).
pub fn slabs(
    cloud: &mut dyn PointSource,
    planes: &[(Plane, Frame2d)],
    thickness: f64,
    place: Place<'_>,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<Slab>, CutError> {
    if !(thickness.is_finite() && thickness > 0.0) {
        return Err(CutError::BadThickness);
    }
    let half = thickness / 2.0;
    let mut out = vec![Slab::default(); planes.len()];
    let mut next = 0u64;
    let total = cloud.len();
    while let Some(block) = cloud.next_block() {
        if cancel() {
            return Err(CutError::Cancelled);
        }
        let b = block.map_err(|_| CutError::Source)?;
        let n = b.original_index.len();
        if n == 0 || b.x.len() != n || b.y.len() != n || b.z.len() != n {
            return Err(CutError::Source);
        }
        for (((&i, &x), &y), &z) in b.original_index.iter().zip(&b.x).zip(&b.y).zip(&b.z) {
            if i != next || i >= total {
                return Err(CutError::Source);
            }
            next += 1;
            let p = place(&[x, y, z]).ok_or(CutError::NonFinite)?;
            for ((plane, frame), slab) in planes.iter().zip(&mut out) {
                let d = signed_distance(plane, &p);
                if !d.is_finite() {
                    return Err(CutError::NonFinite);
                }
                if d.abs() <= half {
                    slab.indices.push(i);
                    slab.points.push(frame.to_2d(&along(&p, -d, &plane.normal())));
                }
            }
        }
    }
    if next == total {
        Ok(out)
    } else {
        Err(CutError::Source)
    }
}

/// The slab of one plane, in the plane's default frame (origin at the plane's point).
pub fn slab_points(cloud: &mut dyn PointSource, plane: &Plane, thickness: f64) -> Result<Slab, CutError> {
    let frame = Frame2d::new(plane, plane.point(), None)?;
    let mut all = slabs(cloud, &[(*plane, frame)], thickness, &|p| Some(*p), &|| false)?;
    all.pop().ok_or(CutError::Source)
}

/// A stored slice of a cloud (REQ-SCAN.SECT.SLICE-002, -003).
#[derive(Debug, Clone, PartialEq)]
pub struct SliceElement {
    pub plane: Plane,
    pub frame: Frame2d,
    /// Slab thickness in metres.
    pub thickness: f64,
    pub slab: Slab,
    pub cloud_digest: Digest,
    pub def_digest: Digest,
}

impl SliceElement {
    pub fn digest(&self) -> Digest {
        let mut h = Layout::new(b"FIDSLICE", 1);
        h.digest(&self.cloud_digest);
        h.digest(&self.def_digest);
        h.f64(self.thickness);
        write_frame(&mut h, &self.plane, &self.frame);
        write_slab(&mut h, &self.slab);
        h.finish()
    }

    /// The slice points in metres in the frame of the definition.
    pub fn points_3d(&self) -> Vec<V3> {
        self.slab.points.iter().map(|q| self.frame.to_3d(*q)).collect()
    }
}

pub(crate) fn write_frame(h: &mut Layout, plane: &Plane, frame: &Frame2d) {
    for v in [plane.point(), plane.normal(), frame.origin, frame.x, frame.y] {
        h.all(&v);
    }
}

pub(crate) fn write_slab(h: &mut Layout, slab: &Slab) {
    h.len(slab.len());
    for (i, p) in slab.indices.iter().zip(&slab.points) {
        h.u64(*i);
        h.all(p);
    }
    // A slab without normals keeps the bytes it always had.
    if let Some(normals) = &slab.normals {
        h.bytes(b"normals");
        for n in normals {
            h.all(n);
        }
    }
}
