//! KRN.CONS.AUTO.FACE. Pure face selection and deterministic point assignment.
use crate::{
    auto_pair::{pair, NominalPrimitive as N, NormalSense, PairParams, PairStatus, Pairing},
    compound::{bad, numbers, wrong, Geometry, Kind},
    contract::*,
};
pub use fid_fit::contract::PointsView;
use std::{collections::BTreeMap, fmt::Write as _};

pub const ALGORITHM: &str = "construct.auto_from_cad.gated@1.0.0";
pub type FaceId = [u8; 16];
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Recognition {
    Recognised(N),
    NotRecognised,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct NominalFaceView {
    pub face_id: FaceId,
    pub recognition: Recognition,
    pub merged_group: Option<u32>,
    pub area_m2: f64,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reason {
    NotRecognised,
    KindNotRequested,
    BelowMinArea,
    MergedInto(FaceId),
    Created(usize),
}
/// A created element's point count after conflict resolution. An unpaired
/// element reports how many points it released for falling below the minimum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PairingSummary {
    Paired { count: u32 },
    Unpaired { count: u32 },
    NoActualData,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub elements: Vec<(FaceId, N)>,
    pub faces: Vec<(FaceId, Reason)>,
    pub pairing: Option<Pairing>,
}
fn hex(s: &mut String, id: &[u8]) {
    for x in id {
        let _ = write!(s, "{x:02x}");
    }
}
fn primitive(s: &mut String, p: N) {
    s.push_str(p.kind_str());
    s.push(':');
    let vecs = |s: &mut String, a: [f64; 3], b: [f64; 3], dims: &[f64], sense: NormalSense| {
        numbers(s, &a);
        numbers(s, &b);
        numbers(s, dims);
        s.push(if sense == NormalSense::Outward { '+' } else { '-' })
    };
    match p {
        N::Plane { origin, normal } => {
            numbers(s, &origin);
            numbers(s, &normal)
        }
        N::Sphere { centre, radius, sense } => vecs(s, centre, [0.; 3], &[radius], sense),
        N::Cylinder { axis_point, axis, radius, sense } => vecs(s, axis_point, axis, &[radius], sense),
        N::Cone { apex, axis, half_angle_rad, sense } => vecs(s, apex, axis, &[half_angle_rad], sense),
        N::Torus { centre, axis, major_radius, minor_radius, sense } => {
            vecs(s, centre, axis, &[major_radius, minor_radius], sense)
        }
        N::CircleInPlane { centre, plane_normal, radius, sense } => vecs(s, centre, plane_normal, &[radius], sense),
        N::SlotInPlane { centre, plane_normal, slot_axis, half_length, radius, sense } => {
            vecs(s, centre, plane_normal, &[half_length, radius], sense);
            numbers(s, &slot_axis)
        }
    }
}
impl NominalFaceView {
    pub(crate) fn encode(&self, s: &mut String) {
        hex(s, &self.face_id);
        numbers(s, &[self.area_m2]);
        if let Some(g) = self.merged_group {
            let _ = write!(s, "g{g:08x}");
        } else {
            s.push('-')
        }
        if let Recognition::Recognised(n) = self.recognition {
            primitive(s, n)
        } else {
            s.push('-')
        }
    }
}
impl Report {
    /// Look up the element index returned by [`Reason::Created`].
    pub fn pairing_summary(&self, element_index: usize) -> Option<PairingSummary> {
        let pairing = self.pairing.as_ref()?;
        let element = pairing.per_element().get(element_index)?;
        Some(match element.status() {
            _ if pairing.points() == 0 => PairingSummary::NoActualData,
            PairStatus::Paired => PairingSummary::Paired { count: element.count() },
            PairStatus::Unpaired { count } => PairingSummary::Unpaired { count },
        })
    }

    pub(crate) fn encode(&self, s: &mut String) {
        for (id, reason) in &self.faces {
            hex(s, id);
            match reason {
                Reason::NotRecognised => s.push('n'),
                Reason::KindNotRequested => s.push('k'),
                Reason::BelowMinArea => s.push('a'),
                Reason::MergedInto(parent) => {
                    s.push('m');
                    hex(s, parent)
                }
                Reason::Created(i) => {
                    let _ = write!(s, "c{i}:");
                    if let Some((_, p)) = self.elements.get(*i) {
                        primitive(s, *p)
                    }
                }
            }
        }
        if let Some(p) = &self.pairing {
            s.push_str(p.digest().as_str())
        }
    }
}
const KINDS: [&str; 7] = ["plane", "cylinder", "cone", "sphere", "torus", "circle_in_plane", "slot_in_plane"];
#[derive(Clone)]
pub struct AutoFace {
    declared: Declared,
    params: ConstructParams,
    pairing: PairParams,
    min_area: f64,
    kinds: Vec<&'static str>,
}
impl AutoFace {
    pub fn new(
        cad: ElementId,
        cloud: ElementId,
        selected: &[&str],
        min_area: f64,
        pairing: PairParams,
    ) -> Result<Self, ConstructError> {
        if selected.is_empty() || !min_area.is_finite() || min_area < 0.0 {
            return Err(bad("area_or_kinds"));
        }
        let mut params = pairing.construct_params().clone().with("area_m2", QuantityKind::Dimensionless, min_area)?;
        let mut kinds = vec![];
        for k in KINDS {
            if selected.contains(&k) {
                kinds.push(k);
                params = params.with(k, QuantityKind::Count, 1.0)?
            }
        }
        if kinds.len() != selected.len() {
            return Err(bad("kinds"));
        }
        let declared = Declared::new(
            ConstructAlgorithmId::parse(ALGORITHM)?,
            &[ElementRef::new(cad, Role::new("faces")?), ElementRef::new(cloud, Role::new("points")?)],
        )?;
        Ok(Self { declared, params, pairing, min_area, kinds })
    }
    pub fn params(&self) -> &ConstructParams {
        &self.params
    }
    pub fn select(&self, faces: &[NominalFaceView], points: &PointsView<'_>) -> Result<Report, ConstructError> {
        if faces.len() > crate::auto_pair::MAX_ELEMENTS {
            return Err(bad("faces"));
        }
        let mut rows = faces.to_vec();
        rows.sort_by_key(|r| r.face_id);
        let mut groups = BTreeMap::new();
        let mut report = Report { elements: vec![], faces: vec![], pairing: None };
        for r in rows {
            let id = r.face_id;
            let invalid = ConstructError::InvalidInput { face_id: id };
            if !r.area_m2.is_finite() || r.area_m2 < 0.0 || report.faces.last().is_some_and(|(f, _)| *f == id) {
                return Err(invalid);
            }
            let reason = match r.recognition {
                Recognition::NotRecognised => Reason::NotRecognised,
                Recognition::Recognised(n) => {
                    n.validate().map_err(|_| invalid)?;
                    if !self.kinds.contains(&n.kind_str()) {
                        Reason::KindNotRequested
                    } else if r.area_m2 < self.min_area {
                        Reason::BelowMinArea
                    } else if let Some(&parent) = r.merged_group.and_then(|g| groups.get(&g)) {
                        Reason::MergedInto(parent)
                    } else {
                        if let Some(g) = r.merged_group {
                            groups.insert(g, id);
                        }
                        let ix = report.elements.len();
                        report.elements.push((id, n));
                        Reason::Created(ix)
                    }
                }
            };
            report.faces.push((id, reason));
        }
        if !report.elements.is_empty() {
            let primitives: Vec<_> = report.elements.iter().map(|(_, n)| *n).collect();
            report.pairing = Some(pair(points, points.normals().is_some(), &primitives, None, &self.pairing)?);
        }
        Ok(report)
    }
}
impl Construction for AutoFace {
    fn declare(&self, p: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, p)
    }
    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        if params != &self.params {
            return Err(bad("parameters"));
        }
        let mut it = inputs.iter();
        let (_, a) = it.next().ok_or_else(|| bad("faces"))?;
        let (_, b) = it.next().ok_or_else(|| bad("points"))?;
        let ElementGeom::Compound(v) = a else { return Err(wrong(Kind::Faces, a.kind(), 0)) };
        let Geometry::Faces(faces) = v.as_ref() else { return Err(wrong(Kind::Faces, a.kind(), 0)) };
        let ElementGeom::Points(points) = b else {
            return Err(ConstructError::WrongInputKind { index: 1, expected: InputKind::Points, got: b.kind() });
        };
        Ok(ConstructedElement::compound(Geometry::Report(self.select(faces, points)?)))
    }
}
