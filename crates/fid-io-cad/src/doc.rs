//! The payload of an imported CAD body: a short JSON document that names the exact body
//! (`GEO.CAD.TOPO` encoding, metres, in the coordinates of its part) and the source file, both by
//! address. The place of the part in its assembly is kept beside the body and never baked into it.

use fid_canon::CValue;
use fid_geo_cad::{
    Body, BodyBuilder, CurveDef, CurveParams, Frame, SurfaceDef, SurfaceParams, TopoBuildError, TopologyId,
};
use fid_geo_frame::Rigid;
use fid_geo_nurbs::{NurbsCurve, NurbsSurface};
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;

/// The element type of an imported body.
pub const ELEMENT_TYPE: &str = "geo.cad_body";
/// Version 1 kept no more than the number of faces that are missing or turned. A program that knows only that
/// one refuses a document of version 2, as it must: it would compare with a body that is not fit for it.
const VERSION_1: &str = "fid-cad@1";
const VERSION: &str = "fid-cad@2";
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
    /// Why nothing can be compared with the body; empty when it is fit for that. `None` when the program
    /// that stored it did not keep the answer. Whoever measures on it refuses it unless this is empty.
    pub unfit: Option<Vec<Unfit>>,
}

/// Most entity numbers kept with one reason.
pub const MAX_NAMED: usize = 8;

/// One reason why nothing can be compared with a body, and its faces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unfit {
    /// `faces_missing`, `faces_turned`, `faces_unsure`, or what the reader says of a face that takes no
    /// comparison.
    pub reason: String,
    /// How many faces.
    pub count: u64,
    /// The first [`MAX_NAMED`] of their entity numbers; none in a document of version 1.
    pub faces: Vec<u64>,
}

impl Unfit {
    pub fn new(reason: &str, faces: impl IntoIterator<Item = u64>) -> Option<Unfit> {
        let (mut named, mut count) = (Vec::new(), 0);
        for f in faces {
            count += 1;
            if named.len() < MAX_NAMED {
                named.push(f);
            }
        }
        (count > 0).then(|| Unfit { reason: reason.into(), count, faces: named })
    }

    /// What it means, in words for one face and for many.
    pub fn why(&self) -> &'static str {
        match self.reason.as_str() {
            "faces_missing" => "not readable in the file, so a distance could go to the wrong face",
            "faces_turned" => {
                "stated in the file with a direction against that of the faces beside, so a deviation could have the \
                 wrong sign"
            }
            "faces_unsure" => "possibly the other part of the ball or ring, so a deviation could have the wrong sign",
            "boundary_undecided" => "it is not known which part of the surface belongs to the body",
            "surface_unsupported" => "a crease inside the surface, for which there is no closest point yet",
            "no_closest_point" => "no closest point could be found on the surface",
            "approximated_too_far" => "the surface could only be replaced by one too far off to measure on",
            "offset_folds" => "an offset deeper than the surface is bent, so that it folds over itself",
            _ => "no comparison is possible",
        }
    }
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
        o.insert("format".into(), text(VERSION_1));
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
        // Without an answer the document stays one of version 1, which has none.
        if let Some(unfit) = &self.unfit {
            let one = |u: &Unfit| {
                let fields = [
                    ("reason", text(&u.reason)),
                    ("count", number(&u.count)),
                    ("faces", CValue::Arr(u.faces.iter().map(number).collect())),
                ];
                CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
            };
            o.insert("format".into(), text(VERSION));
            o.insert("unfit".into(), CValue::Arr(unfit.iter().map(one).collect()));
        }
        fid_canon::to_canonical_bytes(&CValue::Obj(o)).ok()
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<CadDoc> {
        let v = fid_canon::parse_with_limits(bytes, usize::try_from(MAX_DOC_BYTES).ok()?, 8).ok()?;
        let now = match string(get(&v, "format"))? {
            VERSION => true,
            VERSION_1 => false,
            _ => return None,
        };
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
        let unfit = if now {
            let CValue::Arr(items) = get(&v, "unfit")? else { return None };
            let one = |u: &CValue| {
                let CValue::Arr(faces) = get(u, "faces")? else { return None };
                let faces = faces.iter().map(|f| number(Some(f))).collect::<Option<_>>()?;
                Some(Unfit { reason: string(get(u, "reason"))?.into(), count: number(get(u, "count"))?, faces })
            };
            Some(items.iter().map(one).collect::<Option<Vec<_>>>()?)
        } else {
            let mut known = Vec::new();
            for (key, reason) in [("missing_faces", "faces_missing"), ("turned_faces", "faces_turned")] {
                if let Some(count) = get(&v, key) {
                    known.push(Unfit { reason: reason.into(), count: number(Some(count))?, faces: Vec::new() });
                }
            }
            Some(known).filter(|k| !k.is_empty())
        };
        Some(CadDoc {
            body: BlobRef::from_value(get(&v, "body")?)?,
            source: BlobRef::from_value(get(&v, "source")?)?,
            entity: number(get(&v, "entity"))?,
            part: number(get(&v, "part"))?,
            path: path.iter().map(|v| number(Some(v))).collect::<Option<_>>()?,
            placement,
            unfit,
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn doc(unfit: Option<Vec<Unfit>>) -> CadDoc {
        let blob = |b: u8| BlobRef { address: Digest::from_bytes([b; 32]), bytes: 7 };
        CadDoc { body: blob(1), source: blob(2), entity: 15, part: 3, path: vec![4], placement: None, unfit }
    }

    #[test]
    fn a_document_keeps_why_a_body_is_not_fit() {
        let reasons = [("faces_turned", vec![9]), ("a_word_of_later", (1..=20).collect())];
        let unfit: Vec<Unfit> = reasons.into_iter().filter_map(|(r, f)| Unfit::new(r, f)).collect();
        assert_eq!((unfit[1].count, unfit[1].faces.len()), (20, MAX_NAMED));
        assert!(Unfit::new("faces_turned", []).is_none());
        for some in [Vec::new(), unfit] {
            let doc = doc(Some(some));
            let bytes = doc.to_bytes().unwrap();
            assert_eq!(CadDoc::from_bytes(&bytes), Some(doc));
            // A program that knows version 1 only does not take it for one.
            assert!(String::from_utf8(bytes).unwrap().contains("\"fid-cad@2\""));
        }
    }

    /// What earlier versions stored: two numbers when they were not zero, and nothing about other reasons.
    #[test]
    fn a_document_of_version_1_does_not_say_that_a_body_is_fit() {
        let of = |more: &str| {
            let plain = String::from_utf8(doc(None).to_bytes().unwrap()).unwrap();
            assert!(plain.contains("\"fid-cad@1\""));
            let text = plain.replacen('{', &format!("{{{more}"), 1);
            CadDoc::from_bytes(text.as_bytes()).unwrap().unfit
        };
        assert_eq!(of(""), None);
        let one = |reason: &str, count| Some(vec![Unfit { reason: reason.into(), count, faces: vec![] }]);
        assert_eq!(of("\"missing_faces\":\"2\","), one("faces_missing", 2));
        assert_eq!(of("\"turned_faces\":\"1\","), one("faces_turned", 1));
    }

    #[test]
    fn a_document_of_version_2_without_the_answer_is_none() {
        let text = String::from_utf8(doc(None).to_bytes().unwrap()).unwrap().replace("fid-cad@1", "fid-cad@2");
        assert_eq!(CadDoc::from_bytes(text.as_bytes()), None);
    }
}
