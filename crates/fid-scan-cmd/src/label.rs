//! Extremes of a field and deviation labels (spec nodes `SCAN.CMP.EXTR` and `SCAN.CMP.LABEL`).
//!
//! A label holds the value of the field point it reads, copied bit for bit, with the field and its
//! digest. A label on a comparison point holds its latest result (`fid-scan-cpt` keeps it).
use super::*;
use fid_geo_dist::Unanswered;
use fid_geo_index::PointTree;
use fid_geo_types::PointBuffer;
use fid_scan_cmp::extreme::{extremes, Extreme, ExtremeError, Rows as Columns};
use fid_scan_cmp::DevStatus;

pub const SPECS: &[Spec] = &[
    Spec {
        id: "compare.extreme_search",
        title: "Find the largest deviations of each sign, spaced apart",
        fields: &[("field", "id"), ("count", "integer"), ("separation", "number"), ("selection?", "id")],
    },
    Spec {
        id: "compare.point_add_label",
        title: "Label the value of a field at a position",
        fields: &[("source", "id"), ("at?", "numbers"), ("snap?", "number")],
    },
    Spec {
        id: "compare.point_add_labels_extremes",
        title: "Label every extreme of a search",
        fields: &[("extremes", "id")],
    },
];
const DEFAULT_SNAP: f64 = 0.001;

impl From<ExtremeError> for Error {
    fn from(e: ExtremeError) -> Self {
        Error::with(e.code(), format!("{e:?}"))
    }
}
fn invalid() -> Error {
    Error::new("scan.cmp.invalid_parameter")
}
fn missing() -> Error {
    Error::new("scan.cmp.field_not_found")
}

pub(super) fn run(p: &Project, id: &str, a: &Args) -> Result<Pending> {
    match id {
        "compare.extreme_search" => search(p, a),
        "compare.point_add_label" => label(p, a),
        "compare.point_add_labels_extremes" => labels(p, a),
        _ => Err(bad()),
    }
}

/// The points a field has one row for: those of a cloud or the vertices of a mesh.
pub(super) fn points(p: &Project, source: Uuid, rows: usize) -> Result<&PointBuffer> {
    let points = match p.elements.get(&source) {
        Some(Element::Cloud(c)) => c.data.buffer(),
        _ => p.mesh(source).map_err(|_| missing())?.mesh().vertices(),
    };
    if points.len() == rows as u64 {
        Ok(points)
    } else {
        Err(missing())
    }
}

fn search(p: &Project, a: &Args) -> Result<Pending> {
    let id = a.id("field")?;
    let field = p.scalar(id).ok_or_else(missing)?;
    let mask = p.selection(a, "selection", field.source, "geo.selection.stale", Rows::Points)?;
    let points = points(p, field.source, field.values.len())?;
    // A ball held by a side is no place where the wall is thin (D-095).
    let open: Option<Vec<bool>> = field
        .marked
        .map(|m| m.iter().enumerate().map(|(i, m)| !m && mask.is_none_or(|s| s.get(i) == Some(&true))).collect());
    let left_out = field.marked.map_or(0, |m| {
        m.iter().enumerate().filter(|(i, m)| **m && mask.is_none_or(|s| s.get(*i) == Some(&true))).count()
    });
    let rows = Columns {
        values: field.values,
        status: field.status,
        position: &|i| points.point(i),
        signed: matches!(p.elements.get(&id), Some(Element::Field { .. })),
    };
    let count = a.size("count")?;
    let found = extremes(&rows, open.as_deref().or(mask), count, a.num("separation")?)?;
    let list = |v: &[Extreme]| {
        CValue::Arr(
            v.iter()
                .map(|e| {
                    obj([
                        ("index", CValue::Num(e.index as f64)),
                        ("position", sect::numbers(&e.position)),
                        ("value", CValue::Num(e.value)),
                    ])
                })
                .collect(),
        )
    };
    let short = |v: &[Extreme]| CValue::Num((count - v.len()) as f64);
    let chosen = |i: u64| mask.is_none_or(|s| s.get(i as usize) == Some(&true));
    let lost = field.not_judged.iter().filter(|x| chosen(x.0)).count();
    let mut value = obj([
        ("field_digest", text(field.digest.as_str())),
        ("positive", list(&found.positive)),
        ("negative", list(&found.negative)),
        ("edge_limited", CValue::Num(left_out as f64)),
        ("shortfall", obj([("positive", short(&found.positive)), ("negative", short(&found.negative))])),
    ]);
    if let (CValue::Obj(entries), true) = (&mut value, lost > 0) {
        let sentence = format!(
            "{lost} of the points were not judged: the search for the nearest point of the nominal had no answer \
             there. The largest deviation can be among them."
        );
        entries.insert("attention".into(), CValue::Arr(vec![text(&sentence)]));
        entries.insert("not_judged".into(), CValue::Num(lost as f64));
    }
    // The positions come from the measured element, so it is an input too.
    let mut inputs = a.inputs(id)?;
    inputs.push(field.source);
    Ok(Pending { inputs, outputs: vec![Record::element("extremes", id, value.clone())?], report: value, effect: None })
}

/// What a label shows and where: all that a drawing or a report needs of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    /// The place it points to, in metres, in `frame`.
    pub anchor: [f64; 3],
    pub frame: fid_geo_types::FrameRef,
    /// The value in metres; `None` where there was none, which is shown as such and not as zero.
    pub value: Option<f64>,
    /// `deviation` or `thickness`.
    pub quantity: String,
    /// The field or comparison point it was read from and the digest that had.
    pub source: Uuid,
    pub source_digest: Digest,
    /// The wall may be thicker there than the value says (D-095).
    pub edge_limited: bool,
    /// What must be shown with the value, for example that points were left out.
    pub note: Option<String>,
    /// The source is gone or has another digest than the value was read from. It must be shown.
    pub stale: bool,
    /// For a comparison point its limits and what was decided; `None` for a field and when `stale`.
    pub judged: Option<Judged>,
}

/// What was decided about a comparison point. The label does not hold it: it is read from the result
/// that the label's value came from, so the two always belong together.
#[derive(Debug, Clone, PartialEq)]
pub struct Judged {
    pub characteristic: String,
    /// In metres.
    pub lower: f64,
    pub upper: f64,
    /// Whether the value lies within these limits: a comparison, never a decision.
    pub inside: Option<bool>,
    /// `CONFORMS`, `NONCONFORMS`, `NOT_DECIDABLE` and what else a decision rule gives.
    pub decision: String,
    /// What was measured around the place and what speaks against relying on the value. Its words must be shown
    /// wherever `inside` is.
    pub told: Told,
    /// Why it is not decided.
    pub reason: Option<String>,
    /// The evidence: the digest of the result record; `None` where the point got none.
    pub record: Option<Digest>,
    pub evaluation_basis: Option<String>,
    /// The class of the uncertainty that was used.
    pub uncertainty: Option<String>,
    /// The reading of the rules is not signed off. It must be shown.
    pub provisional: bool,
}

impl PointResult {
    fn of(r: &Record) -> Option<PointResult> {
        let string = |k: &str| if let Some(CValue::Str(s)) = r.get(k) { Some(s.clone()) } else { None };
        let Some(CValue::Arr(at)) = r.get("position") else { return None };
        let at: Vec<f64> = at.iter().filter_map(|v| if let CValue::Num(x) = v { Some(*x) } else { None }).collect();
        Some(PointResult {
            name: string("name"),
            position: at.try_into().ok()?,
            quantity: string("quantity")?,
            value: if let Some(CValue::Num(v)) = r.get("value") { Some(*v) } else { None },
            note: string("points_left_out"),
            judged: Judged::of(r)?,
        })
    }
}

impl Judged {
    fn of(r: &Record) -> Option<Judged> {
        let string = |k: &str| if let Some(CValue::Str(s)) = r.get(k) { Some(s.clone()) } else { None };
        let number = |k: &str| if let Some(CValue::Num(x)) = r.get(k) { Some(*x) } else { None };
        Some(Judged {
            characteristic: string("char")?,
            lower: number("lower")?,
            upper: number("upper")?,
            inside: if let Some(CValue::Bool(b)) = r.get("inside") { Some(*b) } else { None },
            decision: string("decision")?,
            told: Told::of(r.get("statement")?)?,
            reason: string("reason"),
            record: string("record").and_then(|d| Digest::parse(&d).ok()),
            evaluation_basis: string("evaluation_basis"),
            uncertainty: string("uncertainty"),
            provisional: r.get("provisional") != Some(&CValue::Bool(false)),
        })
    }
}

/// The latest result of a comparison point, for a table.
#[derive(Debug, Clone, PartialEq)]
pub struct PointResult {
    /// The name a person gave it.
    pub name: Option<String>,
    /// In metres, in the frame of the nominal or, for a thickness and an edge, of the scan.
    pub position: [f64; 3],
    /// `deviation` or `thickness`.
    pub quantity: String,
    /// In metres; `None` where there was none, which is shown as such and not as zero.
    pub value: Option<f64>,
    /// What must be shown with the value, for example that points were left out.
    pub note: Option<String>,
    pub judged: Judged,
}

impl Project {
    /// The latest result of every comparison point that was evaluated, in the order of the IDs.
    pub fn point_results(&self) -> impl Iterator<Item = (Uuid, PointResult)> + '_ {
        self.elements.keys().filter_map(|id| Some((*id, PointResult::of(self.record(*id, point::POINT_RESULT)?)?)))
    }

    /// The label `id`; `None` for any other element.
    pub fn label(&self, id: Uuid) -> Option<Label> {
        let r = self.record(id, "label")?;
        let string = |k: &str| if let Some(CValue::Str(s)) = r.get(k) { Some(s.as_str()) } else { None };
        let Some(CValue::Arr(at)) = r.get("anchor") else { return None };
        let at: Vec<f64> = at.iter().filter_map(|v| if let CValue::Num(x) = v { Some(*x) } else { None }).collect();
        let source_digest = Digest::parse(string("source_digest")?).ok()?;
        let point = self.record(r.source, point::POINT_RESULT);
        let now = point.map(Record::digest).or_else(|| self.scalar(r.source).map(|f| f.digest));
        let stale = now.as_ref() != Some(&source_digest);
        Some(Label {
            anchor: at.try_into().ok()?,
            frame: fid_geo_types::FrameRef::from_bytes(*Uuid::parse(string("frame")?).ok()?.as_bytes()),
            value: if let Some(CValue::Num(v)) = r.get("value") { Some(*v) } else { None },
            quantity: string("quantity")?.to_owned(),
            source: r.source,
            source_digest,
            edge_limited: r.get("edge_limited") == Some(&CValue::Bool(true)),
            note: string("points_left_out").map(str::to_owned).or_else(|| why_empty(r, point.filter(|_| !stale))),
            stale,
            judged: point.filter(|_| !stale).and_then(Judged::of),
        })
    }
    /// Every label with its ID, in the order of the IDs.
    pub fn labels(&self) -> impl Iterator<Item = (Uuid, Label)> + '_ {
        self.elements.keys().filter_map(|id| Some((*id, self.label(*id)?)))
    }

    /// What the values of a field are and the frame of its places.
    fn field_kind(&self, id: Uuid) -> Result<[(&'static str, CValue); 2]> {
        let (quantity, source) = match self.elements.get(&id) {
            Some(Element::Thickness { source, .. }) => ("thickness", *source),
            Some(Element::Field { actual, .. }) => ("deviation", *actual),
            _ => return Err(missing()),
        };
        Ok([("frame", frame_text(self.frame_of(source)?)), ("quantity", text(quantity))])
    }
}
/// A frame as its ID is written.
pub fn frame_text(frame: fid_geo_types::FrameRef) -> CValue {
    text(&Uuid::from_bytes(frame.to_bytes()).to_string())
}

/// `asked` is the place that was typed and its distance from the point that was read, in metres.
fn label_value(
    [frame, quantity]: [(&'static str, CValue); 2],
    anchor: &[f64],
    asked: Option<([f64; 3], Option<f64>)>,
    field: Digest,
    hit: Option<(u64, f64)>,
    limited: bool,
    lost: Option<Unanswered>,
) -> CValue {
    let why = |w| text(&format!("not judged: {}", compare::in_words(w)));
    let mut value = obj([
        ("edge_limited", CValue::Bool(limited)),
        ("anchor", sect::numbers(anchor)),
        ("asked_at_m", asked.map_or(CValue::Null, |(at, _)| sect::numbers(&at))),
        ("asked_distance_m", asked.and_then(|(_, d)| d).map_or(CValue::Null, CValue::Num)),
        frame,
        quantity,
        ("point", hit.map_or(CValue::Null, |(i, _)| CValue::Num(i as f64))),
        ("points_left_out", CValue::Null),
        ("source_digest", text(field.as_str())),
        ("status", text(if hit.is_some() { DevStatus::Valid } else { DevStatus::NoMatch }.as_str())),
        ("value", hit.map_or(CValue::Null, |(_, v)| CValue::Num(v))),
    ]);
    // Only where it is so: a label that an earlier version recorded stays the same.
    if let (CValue::Obj(entries), Some(w)) = (&mut value, lost) {
        entries.insert("not_judged".into(), why(w));
    }
    value
}

/// Why a label has no value, in words; `None` where it has one. `place` is the result that it was read from. A label of
/// an earlier version does not hold it, so it is worked out whenever the label is shown.
fn why_empty(label: &Record, place: Option<&Record>) -> Option<String> {
    if label.get("value") != Some(&CValue::Null) {
        return None;
    }
    if let Some(CValue::Str(why)) = label.get("not_judged") {
        return Some(why.clone());
    }
    let reason = place.and_then(|r| r.get("reason"));
    let code = if let Some(CValue::Str(code)) = reason { code.as_str() } else { "" };
    let known = told::AGAINST.iter().find(|row| row.0 == code).map(|row| row.1.to_owned());
    Some(known.unwrap_or_else(|| "no deviation is known at this point".to_owned()))
}
/// The answer of a command that made a label: the label, and why it has no value.
fn answer(made: &Element, place: Option<&Record>) -> CValue {
    let Element::Record(r) = made else { return CValue::Null };
    let mut value = r.value.clone();
    if let (CValue::Obj(all), Some(why)) = (&mut value, why_empty(r, place).filter(|_| r.get("not_judged").is_none())) {
        all.insert("no_value".into(), text(&why));
    }
    value
}

fn label(p: &Project, a: &Args) -> Result<Pending> {
    let id = a.id("source")?;
    if let Some(r) = p.record(id, point::POINT_RESULT) {
        // It has one place and one value.
        if a.has("at") || a.has("snap") {
            return Err(Error::with(
                "scan.cmp.invalid_parameter",
                "a comparison point has its place; leave out --at and --snap".into(),
            ));
        }
        let member = |k: &str| r.get(k).cloned().ok_or_else(invalid);
        let value = member("value")?;
        let status = if value == CValue::Null { DevStatus::NoMatch } else { DevStatus::Valid };
        let value = obj([
            ("anchor", member("position")?),
            ("asked_at_m", CValue::Null),
            ("asked_distance_m", CValue::Null),
            ("edge_limited", CValue::Bool(false)),
            ("frame", member("frame")?),
            ("quantity", member("quantity")?),
            ("point", CValue::Null),
            ("points_left_out", member("points_left_out")?),
            ("source_digest", text(r.digest().as_str())),
            ("status", text(status.as_str())),
            ("value", value),
        ]);
        let made = Record::element("label", id, value)?;
        let report = answer(&made, Some(r));
        return Ok(Pending { inputs: vec![id], outputs: vec![made], report, effect: None });
    }
    let field = p.scalar(id).ok_or_else(missing)?;
    let at: [f64; 3] = a
        .numbers("at")?
        .try_into()
        .map_err(|_| Error::with("scan.cmp.invalid_parameter", "--at needs three numbers x,y,z".into()))?;
    let snap = if a.has("snap") { a.num("snap")? } else { DEFAULT_SNAP };
    if snap < 0. {
        return Err(Error::with("scan.cmp.invalid_parameter", "--snap is below 0".into()));
    }
    let points = points(p, field.source, field.values.len())?;
    let (mut hit, mut lost) = (None, None);
    // A value stands where it was measured. Without one the label stays where it was asked for.
    let (mut anchor, mut distance) = (at, None);
    if !points.is_empty() {
        let tree = PointTree::build(points, 1).map_err(|_| invalid())?;
        // Nearest first, ties by lowest index.
        let near = tree.knn(points, at, 1).map_err(|_| invalid())?;
        hit = near.first().filter(|n| n.dist2 <= snap * snap).and_then(|n| {
            let i = n.index as usize;
            lost = field.not_judged.iter().find(|x| x.0 == n.index).map(|x| x.1);
            let valid = field.status.get(i) == Some(&DevStatus::Valid);
            field.values.get(i).filter(|_| valid).map(|v| (n.index, *v))
        });
    }
    if let Some((i, _)) = hit {
        anchor = points.point(i).ok_or_else(invalid)?;
        distance = Some(at.iter().zip(anchor).map(|(a, b)| (a - b) * (a - b)).sum::<f64>().sqrt());
    }
    let limited = hit.is_some_and(|(i, _)| field.marked.is_some_and(|m| m.get(i as usize) == Some(&true)));
    let value = label_value(p.field_kind(id)?, &anchor, Some((at, distance)), field.digest, hit, limited, lost);
    let inputs = vec![id, field.source];
    let made = Record::element("label", id, value)?;
    let report = answer(&made, None);
    Ok(Pending { inputs, outputs: vec![made], report, effect: None })
}

fn labels(p: &Project, a: &Args) -> Result<Pending> {
    let id = a.id("extremes")?;
    let found = p.record(id, "extremes").ok_or_else(|| Error::new("scan.cmp.extremes_not_found"))?;
    let field = p.scalar(found.source).ok_or_else(missing)?;
    if found.get("field_digest") != Some(&text(field.digest.as_str())) {
        return Err(Error::new("scan.cmp.stale_extremes"));
    }
    let (mut outputs, mut placed) = (Vec::new(), Vec::new());
    for side in ["positive", "negative"] {
        let Some(CValue::Arr(list)) = found.get(side) else { return Err(invalid()) };
        for e in list {
            let CValue::Obj(e) = e else { return Err(invalid()) };
            let (Some(CValue::Num(i)), Some(CValue::Arr(at))) = (e.get("index"), e.get("position")) else {
                return Err(invalid());
            };
            let at: Vec<f64> = at.iter().filter_map(|v| if let CValue::Num(x) = v { Some(*x) } else { None }).collect();
            let v = field.values.get(*i as usize).ok_or_else(invalid)?;
            let value =
                label_value(p.field_kind(found.source)?, &at, None, field.digest, Some((*i as u64, *v)), false, None);
            placed.push(obj([("anchor", sect::numbers(&at)), ("value", CValue::Num(*v))]));
            outputs.push(Record::element("label", found.source, value)?);
        }
    }
    // In the order of the outputs.
    let report = obj([("labels", CValue::Num(outputs.len() as f64)), ("placed", CValue::Arr(placed))]);
    Ok(Pending { inputs: vec![id, found.source], outputs, report, effect: None })
}
