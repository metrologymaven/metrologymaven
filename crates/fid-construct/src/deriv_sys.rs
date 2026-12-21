//! KRN.CONS.DERIV.SYS. Extract a system feature directly, without fitting.
use crate::{
    compound::{bad, numbers, wrong, Geometry, Kind},
    contract::*,
};
pub const ALGORITHM: &str = "construct.create_system_element.frame@1.0.0";
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub origin: [f64; 3],
    pub columns: [[f64; 3]; 3],
}
impl Frame {
    pub(crate) fn encode(&self, out: &mut String) {
        numbers(out, &self.origin);
        for axis in self.columns {
            numbers(out, &axis)
        }
    }
    pub fn defect(&self) -> Result<f64, ConstructError> {
        if self.origin.iter().chain(self.columns.iter().flatten()).any(|x| !x.is_finite()) {
            return Err(bad("frame"));
        }
        let mut sum = 0.0;
        for (i, a) in self.columns.iter().enumerate() {
            for (j, b) in self.columns.iter().enumerate() {
                let dot = (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2];
                let delta = if i == j { dot - 1.0 } else { dot };
                sum += delta * delta;
            }
        }
        Ok(fid_num::f::sqrt(sum)?)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SystemKind {
    Origin,
    AxisX,
    AxisY,
    AxisZ,
    PlaneXy,
    PlaneYz,
    PlaneZx,
    Csys,
}
impl SystemKind {
    pub const ALL: [Self; 8] =
        [Self::Origin, Self::AxisX, Self::AxisY, Self::AxisZ, Self::PlaneXy, Self::PlaneYz, Self::PlaneZx, Self::Csys];
    pub fn axes(self) -> &'static [usize] {
        match self {
            Self::Origin => &[],
            Self::AxisX => &[0],
            Self::AxisY => &[1],
            Self::AxisZ => &[2],
            Self::PlaneXy => &[0, 1],
            Self::PlaneYz => &[1, 2],
            Self::PlaneZx => &[2, 0],
            Self::Csys => &[0, 1, 2],
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct SystemElement {
    pub kind: SystemKind,
    pub origin: [f64; 3],
    pub axes: Vec<[f64; 3]>,
    /// The remaining rotation column for a plane, copied without a cross product.
    pub normal: Option<[f64; 3]>,
}
impl SystemElement {
    pub(crate) fn encode(&self, s: &mut String) {
        s.push(char::from(b'0' + self.kind as u8));
        numbers(s, &self.origin);
        for axis in &self.axes {
            numbers(s, axis)
        }
        if let Some(normal) = self.normal {
            numbers(s, &normal)
        }
    }
}
#[derive(Clone)]
pub struct System {
    declared: Declared,
}
impl System {
    pub fn new(id: ElementId) -> Result<Self, ConstructError> {
        Ok(Self {
            declared: Declared::new(
                ConstructAlgorithmId::parse(ALGORITHM)?,
                &[ElementRef::new(id, Role::new("frame")?)],
            )?,
        })
    }
    pub fn params(kind: SystemKind, tolerance: f64) -> Result<ConstructParams, ConstructError> {
        ConstructParams::new(0.0, 0.0)?.with("kind", QuantityKind::Count, f64::from(kind as u8))?.with(
            "orthonormality",
            QuantityKind::Dimensionless,
            tolerance,
        )
    }
}
impl Construction for System {
    fn declare(&self, p: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, p)
    }
    fn evaluate(&self, input: &Inputs<'_>, p: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        let (_, g) = input.iter().next().ok_or_else(|| bad("frame"))?;
        let ElementGeom::Compound(x) = g else { return Err(wrong(Kind::Frame, g.kind(), 0)) };
        let Geometry::Frame(f) = x.as_ref() else { return Err(wrong(Kind::Frame, g.kind(), 0)) };
        let code = p.get("kind", QuantityKind::Count)?;
        let kind = SystemKind::ALL.into_iter().find(|k| f64::from(*k as u8) == code).ok_or_else(|| bad("kind"))?;
        Condition::check(Measure::Orthonormality, f.defect()?, p.get("orthonormality", QuantityKind::Dimensionless)?)?;
        let axes = kind.axes().iter().map(|&i| f.columns[i]).collect();
        let normal = match kind {
            SystemKind::PlaneXy => Some(f.columns[2]),
            SystemKind::PlaneYz => Some(f.columns[0]),
            SystemKind::PlaneZx => Some(f.columns[1]),
            _ => None,
        };
        Ok(ConstructedElement::compound(Geometry::System(SystemElement { kind, origin: f.origin, axes, normal })))
    }
}
