//! The payload of an imported CAD body: a short JSON document that names the exact body
//! (`GEO.CAD.TOPO` encoding, metres, in the coordinates of its part) and the source file, both by
//! address. The place of the part in its assembly is kept beside the body and never baked into it.

use fid_canon::CValue;
use fid_geo_cad::{
    sample_curve, Body, BodyBuilder, CurveDef, CurveParams, EdgeTessParams, Frame, SurfaceDef, SurfaceParams,
    TopoBuildError, TopologyId,
};
use fid_geo_frame::Rigid;
use fid_geo_nurbs::{Curve, NurbsCurve, NurbsSurface};
use fid_io_reg::env::import::{Counted, ElementSize};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;

/// The element type of an imported body.
pub const ELEMENT_TYPE: &str = "geo.cad_body";
const VERSION: &str = "fid-cad@1";
/// Largest payload document, in bytes.
pub const MAX_DOC_BYTES: u64 = 64 << 10;

/// Bytes in the project store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlobRef {
    pub address: Digest,
    pub bytes: u64,
}

/// One imported body at one place.
#[derive(Debug, Clone, PartialEq)]
pub struct CadDoc {
    pub body: BlobRef,
    /// The file as it was imported.
    pub source: BlobRef,
    /// The entity number of the body in the file.
    pub entity: u64,
    /// The entity number of its part, and the occurrence numbers from the root of the assembly to
    /// it; empty for a part that stands by itself.
    pub part: u64,
    pub path: Vec<u64>,
    /// From the coordinates of the part to those of the file, when they differ.
    pub placement: Option<Rigid>,
    /// How many of its faces could not be read. Without them the body has another shape: a distance to
    /// it is wrong wherever a missing face is the nearest one, so whoever measures on it refuses it.
    pub missing_faces: u64,
}

/// Why a payload does not give a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CadDocError {
    /// The document is not one of this version.
    Document,
    /// The store refused the bytes of the body, with its reason.
    Store(String),
    /// The stored body does not decode, with the reason.
    Body(String),
    /// The body has no valid geometry at its place.
    Placement(String),
}
impl fmt::Display for CadDocError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CadDocError::Document => f.write_str("not a CAD body document"),
            CadDocError::Store(e) => write!(f, "CAD body unavailable: {e}"),
            CadDocError::Body(e) => write!(f, "stored CAD body: {e}"),
            CadDocError::Placement(e) => write!(f, "placed CAD body: {e}"),
        }
    }
}
impl std::error::Error for CadDocError {}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}
fn get<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    let CValue::Obj(fields) = v else { return None };
    fields.get(key)
}
fn string(v: Option<&CValue>) -> Option<&str> {
    match v? {
        CValue::Str(s) => Some(s),
        _ => None,
    }
}

impl BlobRef {
    fn to_value(self) -> CValue {
        let fields = [("address", text(self.address.as_str())), ("bytes", text(&self.bytes.to_string()))];
        CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
    fn from_value(v: &CValue) -> Option<BlobRef> {
        let address = Digest::parse(string(get(v, "address"))?).ok()?;
        Some(BlobRef { address, bytes: string(get(v, "bytes"))?.parse().ok()? })
    }
}

impl CadDoc {
    /// Whether `payload` is a document of this kind.
    pub fn is(payload: &[u8]) -> bool {
        payload.first() == Some(&b'{') && CadDoc::from_bytes(payload).is_some()
    }

    /// `None` when a number is not finite: a checked [`Rigid`] has none such.
    pub fn to_bytes(&self) -> Option<Vec<u8>> {
        let number = |n: &u64| text(&n.to_string());
        let mut o: BTreeMap<String, CValue> = BTreeMap::new();
        o.insert("format".into(), text(VERSION));
        o.insert("body".into(), self.body.to_value());
        o.insert("source".into(), self.source.to_value());
        o.insert("entity".into(), number(&self.entity));
        o.insert("part".into(), number(&self.part));
        o.insert("path".into(), CValue::Arr(self.path.iter().map(number).collect()));
        if let Some(p) = &self.placement {
            // `0.0` for either zero: JSON has one.
            let all = p.r().into_iter().flatten().chain(p.t()).map(|x| CValue::Num(x + 0.0));
            o.insert("placement".into(), CValue::Arr(all.collect()));
        }
        if self.missing_faces > 0 {
            o.insert("missing_faces".into(), number(&self.missing_faces));
        }
        fid_canon::to_canonical_bytes(&CValue::Obj(o)).ok()
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<CadDoc> {
        let v = fid_canon::parse_with_limits(bytes, usize::try_from(MAX_DOC_BYTES).ok()?, 8).ok()?;
        if string(get(&v, "format")) != Some(VERSION) {
            return None;
        }
        let number = |v: Option<&CValue>| string(v)?.parse::<u64>().ok();
        let CValue::Arr(path) = get(&v, "path")? else { return None };
        let placement = match get(&v, "placement") {
            None => None,
            Some(CValue::Arr(items)) => {
                let all = items.iter().map(|v| if let CValue::Num(n) = v { Some(*n) } else { None });
                let all: [f64; 12] = all.collect::<Option<Vec<f64>>>()?.try_into().ok()?;
                let [a, b, c, d, e, f, g, h, i, x, y, z] = all;
                Some(Rigid::new([[a, b, c], [d, e, f], [g, h, i]], [x, y, z]).ok()?)
            }
            Some(_) => return None,
        };
        Some(CadDoc {
            body: BlobRef::from_value(get(&v, "body")?)?,
            source: BlobRef::from_value(get(&v, "source")?)?,
            entity: number(get(&v, "entity"))?,
            part: number(get(&v, "part"))?,
            path: path.iter().map(|v| number(Some(v))).collect::<Option<_>>()?,
            placement,
            missing_faces: match get(&v, "missing_faces") {
                None => 0,
                given => number(given)?,
            },
        })
    }
}

/// The body of a payload in the coordinates of its file. `blob` gives the stored bytes of an
/// address; the decoder checks them.
pub fn read(
    payload: &[u8],
    blob: impl FnOnce(&BlobRef) -> Result<Vec<u8>, String>,
) -> Result<(CadDoc, Body), CadDocError> {
    let doc = CadDoc::from_bytes(payload).ok_or(CadDocError::Document)?;
    let bytes = blob(&doc.body).map_err(CadDocError::Store)?;
    let body = fid_geo_cad::decode(&bytes).map_err(|e| CadDocError::Body(e.to_string()))?;
    let body = match &doc.placement {
        None => body,
        Some(p) => placed(&body, p).map_err(|e| CadDocError::Placement(e.to_string()))?,
    };
    Ok((doc, body))
}

/// How many faces a body has, and the box around its edges where `m` places it.
pub fn size(body: &Body, m: &Rigid) -> ElementSize {
    let mut points: Vec<[f64; 3]> = body.vertices().iter().map(|v| at(m, v.point())).collect();
    for edge in body.edges() {
        if let Some(curve) = edge.curve() {
            points.extend(extremes(m, curve, edge.param_range()));
        }
    }
    ElementSize::around(Counted::Faces, body.faces().len() as u64, points)
}

/// The points of an edge that can be the outermost ones along an axis, without its ends. Those of a circle
/// or an ellipse are exact; of a NURBS curve they are found to a micrometre.
fn extremes(m: &Rigid, curve: &CurveDef, range: [f64; 2]) -> Vec<[f64; 3]> {
    use core::f64::consts::PI;
    let (frame, a, b) = match curve.params() {
        Some(CurveParams::Line { .. }) => return Vec::new(),
        Some(CurveParams::Circle { frame, radius }) => (framed(m, *frame), *radius, *radius),
        Some(CurveParams::Ellipse { frame, semi_axis_1, semi_axis_2 }) => {
            (framed(m, *frame), *semi_axis_1, *semi_axis_2)
        }
        None => {
            let samples = EdgeTessParams::new(1e-6, 0.2).and_then(|p| sample_curve(curve, range, &p));
            return samples.map(|s| s.points.iter().map(|p| at(m, *p)).collect()).unwrap_or_default();
        }
    };
    let ([x, y, z], [u, v, w]) = (frame.axis, frame.ref_dir);
    let second = [y * w - z * v, z * u - x * w, x * v - y * u];
    let mut out = Vec::new();
    for (first, second) in frame.ref_dir.into_iter().zip(second) {
        let Ok(turn) = fid_num::f::atan2(b * second, a * first) else { continue };
        // The place on the other side is half a turn further, and a range can begin anywhere.
        for t in (-4..=4).map(|half| turn + f64::from(half) * PI).filter(|t| range[0] <= *t && *t <= range[1]) {
            if let Some(Ok(p)) = curve.as_analytic().map(|c| c.eval(t, 0)) {
                out.push(at(m, p.p));
            }
        }
    }
    out
}

fn turn(m: &Rigid, v: [f64; 3]) -> [f64; 3] {
    fid_geo_frame::xform::mat_vec(&m.r(), &v)
}
fn at(m: &Rigid, p: [f64; 3]) -> [f64; 3] {
    let ([x, y, z], [a, b, c]) = (turn(m, p), m.t());
    [x + a, y + b, z + c]
}
fn framed(m: &Rigid, f: Frame) -> Frame {
    Frame { origin: at(m, f.origin), axis: turn(m, f.axis), ref_dir: turn(m, f.ref_dir) }
}

fn curve(m: &Rigid, c: &CurveDef) -> Result<CurveDef, String> {
    if let Some(params) = c.params() {
        return CurveDef::analytic(match *params {
            CurveParams::Line { frame } => CurveParams::Line { frame: framed(m, frame) },
            CurveParams::Circle { frame, radius } => CurveParams::Circle { frame: framed(m, frame), radius },
            CurveParams::Ellipse { frame, semi_axis_1, semi_axis_2 } => {
                CurveParams::Ellipse { frame: framed(m, frame), semi_axis_1, semi_axis_2 }
            }
        })
        .map_err(|e| e.to_string());
    }
    let mut parts = c.as_nurbs().ok_or("a curve without geometry")?.clone().into_parts();
    parts.ctrl.iter_mut().for_each(|p| *p = at(m, *p));
    CurveDef::nurbs(NurbsCurve::new(parts).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

fn surface(m: &Rigid, s: &SurfaceDef) -> Result<SurfaceDef, String> {
    if let Some(params) = s.params() {
        use SurfaceParams as P;
        return SurfaceDef::analytic(match *params {
            P::Plane { frame } => P::Plane { frame: framed(m, frame) },
            P::Cylinder { frame, radius } => P::Cylinder { frame: framed(m, frame), radius },
            P::Cone { frame, radius, half_angle } => P::Cone { frame: framed(m, frame), radius, half_angle },
            P::Sphere { frame, radius } => P::Sphere { frame: framed(m, frame), radius },
            P::Torus { frame, major_radius, minor_radius } => {
                P::Torus { frame: framed(m, frame), major_radius, minor_radius }
            }
        })
        .map_err(|e| e.to_string());
    }
    let mut parts = s.as_nurbs().ok_or("a surface without geometry")?.clone().into_parts();
    parts.ctrl.iter_mut().for_each(|p| *p = at(m, *p));
    SurfaceDef::nurbs(NurbsSurface::new(parts).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// Why [`placed`] gave no body.
#[derive(Debug, Clone, PartialEq)]
pub enum PlacedError {
    Geometry(String),
    Topology(TopoBuildError),
}
impl fmt::Display for PlacedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlacedError::Geometry(e) => f.write_str(e),
            PlacedError::Topology(e) => write!(f, "{e}"),
        }
    }
}

/// `body` moved by `m`, with the same topology, IDs and parameters. Parameter curves and edge
/// ranges stay: a rigid motion does not change them.
pub fn placed(body: &Body, m: &Rigid) -> Result<Body, PlacedError> {
    fn label(id: &TopologyId) -> Option<&str> {
        match id {
            TopologyId::Imported(l) => Some(l.as_str()),
            TopologyId::Derived(_) => None,
        }
    }
    let bad = PlacedError::Geometry;
    let mut b = BodyBuilder::new(*body.id());
    for v in body.vertices() {
        b.add_vertex(at(m, v.point()), label(v.id()));
    }
    for e in body.edges() {
        let moved = e.curve().map(|c| curve(m, c)).transpose().map_err(bad)?;
        b.add_edge(moved, e.start().index(), e.end().index(), e.param_range(), label(e.id()));
    }
    for c in body.coedges() {
        b.add_coedge(c.edge().index(), c.sense(), c.pcurve().cloned(), label(c.id()));
    }
    for l in body.loops() {
        b.add_loop(l.coedges().iter().map(|c| c.index()).collect(), l.outer(), label(l.id()));
    }
    for f in body.faces() {
        let loops = f.loops().iter().map(|l| l.index()).collect();
        b.add_face(surface(m, f.surface()).map_err(bad)?, f.sense(), loops, label(f.id()));
    }
    for s in body.shells() {
        b.add_shell(s.faces().iter().map(|f| f.index()).collect(), s.closed());
    }
    b.build().map_err(PlacedError::Topology)
}
