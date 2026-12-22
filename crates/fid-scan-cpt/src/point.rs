//! The definition of a comparison point and the three commands that make them.
use super::*;
use fid_gdt::chars::dprof::SemVer;
use fid_gdt::chars::model::{
    CharacteristicInput, CharacteristicKind, Definition, ExtKind, ExtOwner, Extension, Payload, Text,
};
use fid_geo_types::FrameRef;
use fid_kdec::RuleRef;
use fid_num::kdec::Decimal;
use fid_scan_cmd::{Element, FieldPlace, Probe};
use std::f64::consts::PI;

/// Version of the payload's format.
const VERSION: &str = "1.0.0";
/// Default of `max_angle`: 45 degrees [unverified: a choice of this program].
const MAX_ANGLE: f64 = 0.25 * PI;
/// Default of `snap`, as for labels.
const SNAP: f64 = 0.001;
const UNIT_TOL: f64 = 1e-12;
/// Most points one command makes.
const MAX_POINTS: usize = 4096;

/// Which deviation of an edge station.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    Trim,
    Normal,
}
impl Component {
    pub fn as_str(self) -> &'static str {
        match self {
            Component::Trim => "trim",
            Component::Normal => "normal",
        }
    }
}

/// What a comparison point reads.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// A place on the nominal surface in the coordinates of `frame`. The value is the deviation along
    /// `along`: the direction itself, or an axis.
    Surface { frame: FrameRef, probe: Probe, along: [f64; 3], kind: String },
    /// A station of an edge comparison.
    Edge { comparison: Uuid, digest: Digest, station: u64, component: Component },
    /// A point of a thickness field.
    Thickness { field: Uuid, digest: Digest, point: u64 },
}

/// A comparison point: what it reads, its tolerances in metres and the decision rule bound to it.
#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    pub source: Source,
    pub position: [f64; 3],
    pub lower: f64,
    pub upper: f64,
    pub decision_rule: Option<RuleRef>,
}

fn numbers(v: &[f64]) -> CValue {
    CValue::Arr(v.iter().map(|x| CValue::Num(*x + 0.)).collect())
}
fn three(v: Vec<f64>, name: &'static str) -> Result<[f64; 3]> {
    v.try_into().map_err(|_| Error::Parameter(name))
}

/// A tolerance as the decimal its shortest text says: 0.0001, not the double nearest to it.
pub(crate) fn decimal(v: f64) -> Result<Decimal> {
    let bytes = canonical(&CValue::Num(v))?;
    std::str::from_utf8(&bytes).ok().and_then(|t| Decimal::parse(t).ok()).ok_or(Error::Parameter("tolerance"))
}

impl Point {
    /// The kind of extension characteristic.
    fn kind(&self) -> &'static str {
        match self.source {
            Source::Surface { .. } => "comparison_point.surface",
            Source::Edge { .. } => "comparison_point.edge",
            Source::Thickness { .. } => "comparison_point.thickness",
        }
    }

    fn payload(&self) -> CValue {
        let source = match &self.source {
            Source::Surface { frame, probe, along, kind } => obj([
                ("along", numbers(along)),
                ("direction", numbers(&probe.direction)),
                ("frame", text(&Uuid::from_bytes(frame.to_bytes()).to_string())),
                ("max_angle", CValue::Num(probe.max_angle)),
                ("search_radius", CValue::Num(probe.search_radius)),
                ("type", text(kind)),
            ]),
            Source::Edge { comparison, digest, station, component } => obj([
                ("component", text(component.as_str())),
                ("digest", text(digest.as_str())),
                ("edge_comparison", text(&comparison.to_string())),
                ("station", CValue::Num(*station as f64)),
            ]),
            Source::Thickness { field, digest, point } => obj([
                ("digest", text(digest.as_str())),
                ("field", text(&field.to_string())),
                ("point", CValue::Num(*point as f64)),
            ]),
        };
        obj([
            ("decision_rule", self.decision_rule.as_ref().map_or(CValue::Null, |r| text(&r.to_string()))),
            ("lower", CValue::Num(self.lower)),
            ("position", numbers(&self.position)),
            ("source", source),
            ("upper", CValue::Num(self.upper)),
        ])
    }

    /// Reads a point back from its characteristic; `None` when it is not one.
    pub fn of(kind: &CharacteristicKind) -> Option<Point> {
        let CharacteristicKind::Extension(e) = kind else { return None };
        if e.owner != ExtOwner::ScanCmp || Some(&e.schema_version) != SemVer::parse(VERSION).as_ref() {
            return None;
        }
        let CValue::Obj(m) = e.payload.clone().into_inner() else { return None };
        let CValue::Obj(s) = m.get("source")? else { return None };
        let num = |v: Option<&CValue>| if let Some(CValue::Num(x)) = v { Some(*x) } else { None };
        let string = |v: Option<&CValue>| if let Some(CValue::Str(x)) = v { Some(x.clone()) } else { None };
        let vector = |v: Option<&CValue>| -> Option<[f64; 3]> {
            let Some(CValue::Arr(a)) = v else { return None };
            a.iter().map(|x| num(Some(x))).collect::<Option<Vec<_>>>()?.try_into().ok()
        };
        let id = |k: &str| Uuid::parse(&string(s.get(k))?).ok();
        let digest = || Digest::parse(&string(s.get("digest"))?).ok();
        let position = vector(m.get("position"))?;
        let source = match e.kind.as_str() {
            "comparison_point.surface" => Source::Surface {
                frame: FrameRef::from_bytes(*id("frame")?.as_bytes()),
                probe: Probe {
                    position,
                    direction: vector(s.get("direction"))?,
                    search_radius: num(s.get("search_radius"))?,
                    max_angle: num(s.get("max_angle"))?,
                },
                along: vector(s.get("along"))?,
                kind: string(s.get("type"))?,
            },
            "comparison_point.edge" => Source::Edge {
                comparison: id("edge_comparison")?,
                digest: digest()?,
                station: num(s.get("station"))? as u64,
                component: match string(s.get("component"))?.as_str() {
                    "trim" => Component::Trim,
                    "normal" => Component::Normal,
                    _ => return None,
                },
            },
            "comparison_point.thickness" => {
                Source::Thickness { field: id("field")?, digest: digest()?, point: num(s.get("point"))? as u64 }
            }
            _ => return None,
        };
        let decision_rule = match m.get("decision_rule")? {
            CValue::Null => None,
            CValue::Str(r) => Some(RuleRef::parse(r).ok()?),
            _ => return None,
        };
        // An edit of the characteristic can write any payload, so the limits are looked at again.
        let (lower, upper) = (num(m.get("lower"))?, num(m.get("upper"))?);
        (upper > lower).then_some(Point { source, position, lower, upper, decision_rule })
    }

    fn input(&self, name: Option<&str>) -> Result<CharacteristicInput> {
        let model = |e| Error::Char(CharError::Model(e));
        let kind = Extension {
            owner: ExtOwner::ScanCmp,
            kind: ExtKind::parse(self.kind()).map_err(model)?,
            schema_version: SemVer::parse(VERSION).ok_or(Error::Parameter("version"))?,
            payload: Payload::new(self.payload()).map_err(model)?,
        };
        Ok(CharacteristicInput {
            kind: CharacteristicKind::Extension(kind),
            definition: Definition { name: name.map(Text::parse).transpose().map_err(model)?, ..Default::default() },
            what_to_measure: None,
            fcf: None,
            dimension: None,
            nominal: None,
            item: None,
            measurement: None,
            simultaneous_groups: Vec::new(),
            ext_attrs: Vec::new(),
        })
    }
}

/// The points a command asks for and the digests of what they were read from.
pub(crate) struct Planned {
    pub plan: String,
    pub points: Vec<CharacteristicInput>,
    pub inputs: Vec<(Uuid, Digest)>,
}

fn digest_of(p: &Project, id: Uuid) -> Result<(Uuid, Digest)> {
    p.elements.get(&id).map(|e| (id, e.digest())).ok_or(Error::Parameter("element"))
}
fn whole(v: Vec<f64>, name: &'static str) -> Result<Vec<u64>> {
    let ok = |x: &f64| (0.0..=9007199254740991.).contains(x) && x.fract() == 0.;
    if v.is_empty() || !v.iter().all(ok) {
        return Err(Error::Parameter(name));
    }
    Ok(v.into_iter().map(|x| x as u64).collect())
}

pub(crate) fn plan(p: &Project, spec: &Spec, a: &Args<'_>) -> Result<Planned> {
    let (lower, upper) = (a.num("lower")?, a.num("upper")?);
    if upper <= lower {
        return Err(Error::BadTolerance);
    }
    decimal(lower)?;
    decimal(upper)?;
    let decision_rule = match a.string("decision_rule") {
        Ok(r) => {
            let r = RuleRef::parse(r).map_err(|e| Error::Decision(e.to_string()))?;
            // Refuse now what could not be run later.
            eval::rule(&r)?;
            Some(r)
        }
        Err(_) => None,
    };
    let point = |source, position| Point { source, position, lower, upper, decision_rule: decision_rule.clone() };
    let mut inputs = Vec::new();
    let points = if spec.id == EDGE_POINTS.id {
        let id = a.id("edge_comparison")?;
        let record = p.record(id, "edge_comparison").ok_or(Error::Parameter("edge_comparison"))?;
        inputs.push((id, record.digest()));
        let component = if a.string("component")? == "trim" { Component::Trim } else { Component::Normal };
        let one = |station: u64| {
            let row = eval::station(record, station).ok_or(Error::Parameter("stations"))?;
            let position = eval::vector(row.get("point")).ok_or(Error::Parameter("stations"))?;
            Ok(point(Source::Edge { comparison: id, digest: record.digest(), station, component }, position))
        };
        whole(a.numbers("stations")?, "stations")?.into_iter().map(one).collect::<Result<Vec<_>>>()?
    } else if spec.id == THICKNESS_POINTS.id {
        let id = a.id("field")?;
        let Some(Element::Thickness { field, .. }) = p.elements.get(&id) else {
            return Err(Error::Parameter("field"));
        };
        let digest = field.digest();
        inputs.push((id, digest));
        let snap = if a.has("snap") { a.num("snap")? } else { SNAP };
        let places: Vec<FieldPlace> = match (a.has("indices"), a.has("at")) {
            (true, false) if !a.has("snap") => {
                whole(a.numbers("indices")?, "indices")?.into_iter().map(FieldPlace::Index).collect()
            }
            (false, true) if snap >= 0. => {
                let (triples, rest) = {
                    let v = a.numbers("at")?;
                    let t: Vec<[f64; 3]> = v.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
                    (t, v.len() % 3)
                };
                if triples.is_empty() || rest != 0 {
                    return Err(Error::Parameter("at"));
                }
                triples.into_iter().map(|q| FieldPlace::Near(q, snap)).collect()
            }
            _ => return Err(Error::Parameter("at")),
        };
        let one = |place| {
            let (index, position) = p.field_point(id, place)?;
            Ok(point(Source::Thickness { field: id, digest, point: index }, position))
        };
        places.into_iter().map(one).collect::<Result<Vec<_>>>()?
    } else {
        let nominal = a.id("nominal")?;
        inputs.push(digest_of(p, nominal)?);
        let frame = p.frame_of(nominal)?;
        let (position, direction) = if a.has("face") {
            if a.has("position") || a.has("direction") {
                return Err(Error::Parameter("position"));
            }
            let uv = a.numbers("uv")?.try_into().map_err(|_| Error::Parameter("uv"))?;
            p.face_point(nominal, a.string("face")?, uv)?
        } else {
            (three(a.numbers("position")?, "position")?, three(a.numbers("direction")?, "direction")?)
        };
        let square = direction.iter().map(|x| x * x).sum::<f64>();
        // | |d| - 1 | = |d.d - 1| / (|d| + 1), so half of it near one.
        if (square - 1.).abs() > 2. * UNIT_TOL {
            return Err(Error::BadDirection);
        }
        let kind = a.string("type").unwrap_or("normal");
        let axis = ["axis_x", "axis_y", "axis_z"].iter().position(|t| *t == kind);
        let along = match axis {
            None if a.has("frame") => return Err(Error::Parameter("frame")),
            None => direction,
            Some(k) if a.has("frame") => {
                let id = a.id("frame")?;
                let Some(Element::Alignment { to, pose, .. }) = p.elements.get(&id) else {
                    return Err(Error::Parameter("frame"));
                };
                if *to != frame {
                    return Err(Error::Scan(fid_scan_cmd::Error {
                        code: "geo.frame.mismatch",
                        detail: "the frame of the axis is not placed in the nominal's".into(),
                    }));
                }
                inputs.push(digest_of(p, id)?);
                pose.r().map(|row| row[k])
            }
            Some(k) => std::array::from_fn(|i| if i == k { 1. } else { 0. }),
        };
        let search_radius = a.num("search_radius")?;
        let max_angle = if a.has("max_angle") { a.num("max_angle")? } else { MAX_ANGLE };
        if search_radius <= 0. || !(0. ..=PI).contains(&max_angle) {
            return Err(Error::Parameter("search_radius"));
        }
        let probe = Probe { position, direction, search_radius, max_angle };
        vec![point(Source::Surface { frame, probe, along, kind: kind.into() }, position)]
    };
    if points.len() > MAX_POINTS {
        return Err(Error::Parameter("points"));
    }
    let name = a.string("name").ok();
    let points = points.iter().map(|q| q.input(name)).collect::<Result<_>>()?;
    Ok(Planned { plan: a.string("plan")?.to_owned(), points, inputs })
}
