//! Extremes of a field and deviation labels (spec nodes `SCAN.CMP.EXTR` and `SCAN.CMP.LABEL`).
//!
//! A label holds the value of the field point it reads, copied bit for bit, with the field and its
//! digest. A label on a comparison point holds its latest result (`fid-scan-cpt` keeps it).
use super::*;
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
    let value = obj([
        ("field_digest", text(field.digest.as_str())),
        ("positive", list(&found.positive)),
        ("negative", list(&found.negative)),
        ("edge_limited", CValue::Num(left_out as f64)),
        ("shortfall", obj([("positive", short(&found.positive)), ("negative", short(&found.negative))])),
    ]);
    // The positions come from the measured element, so it is an input too.
    let mut inputs = a.inputs(id)?;
    inputs.push(field.source);
    Ok(Pending { inputs, outputs: vec![Record::element("extremes", id, value.clone())?], report: value, effect: None })
}

fn label_value(anchor: &[f64], field: Digest, hit: Option<(u64, f64)>, limited: bool) -> CValue {
    obj([
        ("edge_limited", CValue::Bool(limited)),
        ("anchor", sect::numbers(anchor)),
        ("point", hit.map_or(CValue::Null, |(i, _)| CValue::Num(i as f64))),
        ("source_digest", text(field.as_str())),
        ("status", text(if hit.is_some() { DevStatus::Valid } else { DevStatus::NoMatch }.as_str())),
        ("value", hit.map_or(CValue::Null, |(_, v)| CValue::Num(v))),
    ])
}

fn label(p: &Project, a: &Args) -> Result<Pending> {
    let id = a.id("source")?;
    if let Some(r) = p.record(id, point::POINT_RESULT) {
        // It has one place and one value.
        if a.has("at") || a.has("snap") {
            return Err(invalid());
        }
        let member = |k: &str| r.get(k).cloned().ok_or_else(invalid);
        let value = member("value")?;
        let status = if value == CValue::Null { DevStatus::NoMatch } else { DevStatus::Valid };
        let value = obj([
            ("anchor", member("position")?),
            ("point", CValue::Null),
            ("points_left_out", member("points_left_out")?),
            ("source_digest", text(r.digest().as_str())),
            ("status", text(status.as_str())),
            ("value", value),
        ]);
        let outputs = vec![Record::element("label", id, value.clone())?];
        return Ok(Pending { inputs: vec![id], outputs, report: value, effect: None });
    }
    let field = p.scalar(id).ok_or_else(missing)?;
    let at: [f64; 3] = a.numbers("at")?.try_into().map_err(|_| invalid())?;
    let snap = if a.has("snap") { a.num("snap")? } else { DEFAULT_SNAP };
    if snap < 0. {
        return Err(invalid());
    }
    let points = points(p, field.source, field.values.len())?;
    let mut hit = None;
    if !points.is_empty() {
        let tree = PointTree::build(points, 1).map_err(|_| invalid())?;
        // Nearest first, ties by lowest index.
        let near = tree.knn(points, at, 1).map_err(|_| invalid())?;
        hit = near.first().filter(|n| n.dist2 <= snap * snap).and_then(|n| {
            let i = n.index as usize;
            let valid = field.status.get(i) == Some(&DevStatus::Valid);
            field.values.get(i).filter(|_| valid).map(|v| (n.index, *v))
        });
    }
    let limited = hit.is_some_and(|(i, _)| field.marked.is_some_and(|m| m.get(i as usize) == Some(&true)));
    let value = label_value(&at, field.digest, hit, limited);
    let inputs = vec![id, field.source];
    Ok(Pending { inputs, outputs: vec![Record::element("label", id, value.clone())?], report: value, effect: None })
}

fn labels(p: &Project, a: &Args) -> Result<Pending> {
    let id = a.id("extremes")?;
    let found = p.record(id, "extremes").ok_or_else(|| Error::new("scan.cmp.extremes_not_found"))?;
    let field = p.scalar(found.source).ok_or_else(missing)?;
    if found.get("field_digest") != Some(&text(field.digest.as_str())) {
        return Err(Error::new("scan.cmp.stale_extremes"));
    }
    let mut outputs = Vec::new();
    for side in ["positive", "negative"] {
        let Some(CValue::Arr(list)) = found.get(side) else { return Err(invalid()) };
        for e in list {
            let CValue::Obj(e) = e else { return Err(invalid()) };
            let (Some(CValue::Num(i)), Some(CValue::Arr(at))) = (e.get("index"), e.get("position")) else {
                return Err(invalid());
            };
            let at: Vec<f64> = at.iter().filter_map(|v| if let CValue::Num(x) = v { Some(*x) } else { None }).collect();
            let v = field.values.get(*i as usize).ok_or_else(invalid)?;
            let value = label_value(&at, field.digest, Some((*i as u64, *v)), false);
            outputs.push(Record::element("label", found.source, value)?);
        }
    }
    let report = obj([("labels", CValue::Num(outputs.len() as f64))]);
    Ok(Pending { inputs: vec![id, found.source], outputs, report, effect: None })
}
