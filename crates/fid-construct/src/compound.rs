//! Additional typed inputs and outputs of the construction harness. Every field
//! affecting the result participates in a tagged, length-delimited wire encoding.
use crate::{
    auto_face::{NominalFaceView, Report},
    contract::*,
    deriv_edge::Curves,
    deriv_spt::Points,
    deriv_sys::{Frame, SystemElement},
    formula::Quantity,
    nominal::Nominal,
};
use fid_types::{CommandId, Determinism};
use std::fmt::Write as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Frame,
    System,
    Members,
    Faces,
    Report,
    Quantity,
    Nominal,
    SurfacePoints,
    EdgeCurves,
}
impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Frame => "frame",
            Self::System => "system",
            Self::Members => "members",
            Self::Faces => "faces",
            Self::Report => "auto_face",
            Self::Quantity => "quantity",
            Self::Nominal => "nominal",
            Self::SurfacePoints => "surface_points",
            Self::EdgeCurves => "edge_curves",
        }
    }
}
#[derive(Debug, Clone, PartialEq)]
pub enum Geometry {
    Frame(Frame),
    System(SystemElement),
    Members(Vec<ElementId>),
    Faces(Vec<NominalFaceView>),
    Report(Report),
    Quantity(Quantity),
    /// A CAD body, one face or edge of it, or a nominal mesh.
    Nominal(Nominal),
    SurfacePoints(Points),
    EdgeCurves(Curves),
}
impl Geometry {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Frame(_) => Kind::Frame,
            Self::System(_) => Kind::System,
            Self::Members(_) => Kind::Members,
            Self::Faces(_) => Kind::Faces,
            Self::Report(_) => Kind::Report,
            Self::Quantity(_) => Kind::Quantity,
            Self::Nominal(_) => Kind::Nominal,
            Self::SurfacePoints(_) => Kind::SurfacePoints,
            Self::EdgeCurves(_) => Kind::EdgeCurves,
        }
    }
    pub fn input(self) -> ElementGeom<'static> {
        ElementGeom::Compound(Box::new(self))
    }
    pub(crate) fn encode(&self) -> String {
        let mut out = self.kind().name().to_owned();
        out.push(':');
        match self {
            Self::Frame(v) => v.encode(&mut out),
            Self::System(v) => v.encode(&mut out),
            Self::Members(ids) => {
                for id in ids {
                    out.push_str(&id.to_text())
                }
            }
            Self::Faces(v) => {
                for f in v {
                    f.encode(&mut out)
                }
            }
            Self::Report(r) => r.encode(&mut out),
            Self::Quantity(q) => {
                for n in q.dim.exp.into_iter().chain([q.dim.angle]) {
                    let _ = write!(out, "{:02x}", n as u8);
                }
                numbers(&mut out, &[q.si])
            }
            Self::Nominal(n) => n.encode(&mut out),
            Self::SurfacePoints(p) => p.encode(&mut out),
            Self::EdgeCurves(c) => c.encode(&mut out),
        }
        out
    }
}
pub(crate) fn numbers(out: &mut String, n: &[f64]) {
    for value in n {
        let _ = write!(out, "{:016x}", value.to_bits());
    }
}
pub(crate) fn bad(field: &'static str) -> ConstructError {
    ConstructError::InvalidParams { field }
}
pub(crate) fn wrong(expected: Kind, got: InputKind, index: usize) -> ConstructError {
    ConstructError::WrongInputKind { index, expected: InputKind::Compound(expected), got }
}
pub fn command_rows() -> Result<Vec<CommandRow>, ConstructError> {
    let field = |k| Field::new(k, ValueType::String, None, true);
    let row = |name: &str, alg: &str, fields: &[Field]| {
        let cmd = CommandId::parse(name).map_err(|_| bad("command"))?;
        CommandRow::new(cmd, &[ConstructAlgorithmId::parse(alg)?], Determinism::D0, fields, &[field("result")])
            .map_err(|_| bad("row"))
    };
    Ok(vec![
        row(
            "construct.create_system_element@1",
            crate::deriv_sys::ALGORITHM,
            &[field("kind"), Field::new("frame", ValueType::ElementRef, None, true)],
        )?,
        row("construct.make_set@1", crate::elem_set::ALGORITHM, &[field("kind")])?,
        row("expr.evaluate_formula@1", crate::formula::ALGORITHM, &[field("ir")])?,
        row("construct.auto_from_cad@1", crate::auto_face::ALGORITHM, &[field("kinds"), field("min_area_m2")])?,
    ])
}
