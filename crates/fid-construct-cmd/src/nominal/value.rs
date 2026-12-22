//! The value of an element of surface points or edge curves, and what it has to look like. An event is
//! checked when a command makes it and again on each replay: the result is read back from the value and
//! its digest compared with `output_digest`, so no damaged value becomes an element. It is also held
//! against the parameters ([`fits_points`], [`fits_curves`]): one point for each query, no chord error above
//! the tolerance. That the points are those of the geometry is not checked here: the value holds only the
//! digest of the geometry.
//!
//! | member | what |
//! |---|---|
//! | `algorithm` | the algorithm ID, `construct.sample_surface_points.uv@1.0.0` |
//! | `frame` | the frame whose coordinates the geometry and the result have, null for those of the project |
//! | `inputs` | one input: the element of the nominal geometry, the digest of that geometry, its role |
//! | `params`, `params_digest` | `variant` and every parameter of the command, null where the variant has none |
//! | `output_digest` | the digest of the exact result |
//! | `points` | for each query a point (`c`, `n`, `face`, `uv`, `triangle`), or the `reason` why there is none |
//! | `undefined` | how many queries have no point |
//! | `curves` | the polylines with their `source` |
//! | `undecided` | the mesh edges whose angle is not known |
//!
//! The ID of a face, an edge or a loop is an object with either `label` or `uuid`.

use std::f64::consts::PI;

use fid_canon::CValue;
use fid_construct::contract::ConstructAlgorithmId;
use fid_construct::deriv_edge::{Curve, CurveKind, Curves, MeshEdge, Source};
use fid_construct::deriv_spt::{Outcome, PointReason, Points, SurfacePoint, MAX_QUERIES};
use fid_fit_cmd::shape::{digest, exactly, number, text as text_of, vector, wrong, Members};
use fid_fit_cmd::{num, nums, obj, text};
use fid_geo_cad::{Label, TopologyId};
use fid_geo_cmd::valued::digest_of;
use fid_project::{TreeError, Uuid};

use super::{What, MAX_CURVE_POINTS};
use crate::shape::check_inputs;

/// The largest index that a JSON number holds exactly.
const MAX_INDEX: f64 = 9_007_199_254_740_992.0;

fn index(i: u64) -> CValue {
    CValue::Num(i as f64)
}

fn name(id: &TopologyId) -> CValue {
    match id {
        TopologyId::Imported(label) => obj([("label", text(label.as_str()))]),
        TopologyId::Derived(bytes) => obj([("uuid", text(&Uuid::from_bytes(*bytes).to_string()))]),
    }
}

fn or_null<T>(v: Option<T>, f: impl Fn(T) -> CValue) -> CValue {
    v.map_or(CValue::Null, f)
}

/// `points` and `undefined`.
pub(crate) fn of_points(p: &Points) -> Members {
    let undefined = p.0.iter().filter(|o| matches!(o, Outcome::Undefined { .. })).count();
    let one = |o: &Outcome| match o {
        Outcome::Undefined { reason, .. } => {
            obj([("detail", or_null(reason.detail(), text)), ("reason", text(reason.as_str()))])
        }
        Outcome::Point(p) => obj([
            ("c", nums(&p.c)),
            ("face", or_null(p.face.as_ref(), name)),
            ("n", nums(&p.n)),
            ("triangle", or_null(p.triangle, index)),
            ("uv", or_null(p.uv.as_ref(), |uv| nums(uv))),
        ]),
    };
    Members::from([
        ("points".to_string(), CValue::Arr(p.0.iter().map(one).collect())),
        ("undefined".to_string(), index(undefined as u64)),
    ])
}

/// `curves` and `undecided`.
pub(crate) fn of_curves(c: &Curves) -> Members {
    let source = |s: &Source| match s {
        Source::Edge { edge, range, curve, params } => obj([
            ("curve", text(curve.as_str())),
            ("edge", name(edge)),
            ("kind", text("edge")),
            ("params", nums(params)),
            ("range", nums(range)),
        ]),
        Source::Loop { id, outer, edges } => obj([
            ("edges", CValue::Arr(edges.iter().map(name).collect())),
            ("kind", text("loop")),
            ("loop", name(id)),
            ("outer", CValue::Bool(*outer)),
        ]),
        Source::Mesh { kind, vertices } => obj([
            ("kind", text(kind.as_str())),
            ("vertices", CValue::Arr(vertices.iter().map(|v| index(*v)).collect())),
        ]),
    };
    let one = |c: &Curve| {
        obj([
            ("chord_error", num(c.chord_error)),
            ("closed", CValue::Bool(c.closed)),
            ("left_checked", CValue::Bool(c.left_checked)),
            ("points", CValue::Arr(c.points.iter().map(|p| nums(p)).collect())),
            ("source", source(&c.source)),
        ])
    };
    Members::from([
        ("curves".to_string(), CValue::Arr(c.curves.iter().map(one).collect())),
        ("undecided".to_string(), index(c.undecided)),
    ])
}

fn list<'v>(o: &'v Members, key: &str) -> Result<&'v [CValue], TreeError> {
    match o.get(key) {
        Some(CValue::Arr(a)) => Ok(a),
        _ => Err(wrong(&format!("{key} is not a list"))),
    }
}

fn flag(o: &Members, key: &str) -> Result<bool, TreeError> {
    match o.get(key) {
        Some(CValue::Bool(b)) => Ok(*b),
        _ => Err(wrong(&format!("{key} is neither true nor false"))),
    }
}

fn whole(v: &CValue) -> Result<u64, TreeError> {
    match v {
        CValue::Num(x) if *x >= 0.0 && *x <= MAX_INDEX && x.fract() == 0.0 => Ok(*x as u64),
        _ => Err(wrong("an index or a count is not a whole number")),
    }
}

fn name_of(v: &CValue) -> Result<TopologyId, TreeError> {
    let bad = || wrong("an ID of the body is neither a label nor a UUID");
    let CValue::Obj(o) = v else { return Err(bad()) };
    match (o.len(), o.get("label"), o.get("uuid")) {
        (1, Some(CValue::Str(s)), _) => Label::new(s).map(TopologyId::Imported).ok_or_else(bad),
        (1, _, Some(CValue::Str(s))) => Ok(TopologyId::Derived(*Uuid::parse(s).map_err(|_| bad())?.as_bytes())),
        _ => Err(bad()),
    }
}

fn unless_null<T>(v: Option<&CValue>, f: impl Fn(&CValue) -> Result<T, TreeError>) -> Result<Option<T>, TreeError> {
    match v {
        None | Some(CValue::Null) => Ok(None),
        Some(v) => f(v).map(Some),
    }
}

fn read_points(o: &Members) -> Result<Points, TreeError> {
    let mut out = Vec::new();
    for (at, v) in list(o, "points")?.iter().enumerate() {
        if matches!(v, CValue::Obj(p) if p.contains_key("reason")) {
            let p = exactly(Some(v), "a point", &["detail", "reason"])?;
            let detail = unless_null(p.get("detail"), |_| text_of(p, "detail").map(str::to_string))?;
            let reason = match (text_of(p, "reason")?, detail) {
                ("outside_trim", None) => PointReason::OutsideTrim,
                ("no_projection", None) => PointReason::NoProjection,
                ("not_unique", None) => PointReason::NotUnique,
                ("no_normal", None) => PointReason::NoNormal,
                ("not_computed", Some(code)) => PointReason::NotComputed(code),
                _ => return Err(wrong("a point has no reason that this version knows")),
            };
            out.push(Outcome::Undefined { reason, index: at });
            continue;
        }
        let p = exactly(Some(v), "a point", &["c", "face", "n", "triangle", "uv"])?;
        out.push(Outcome::Point(SurfacePoint {
            c: vector(p, "c")?,
            n: vector(p, "n")?,
            face: unless_null(p.get("face"), name_of)?,
            uv: unless_null(p.get("uv"), |_| vector(p, "uv"))?,
            triangle: unless_null(p.get("triangle"), whole)?,
        }));
    }
    let points = Points(out);
    if o.get("undefined") != of_points(&points).get("undefined") {
        return Err(wrong("undefined is not the number of queries without a point"));
    }
    Ok(points)
}

fn read_source(v: Option<&CValue>) -> Result<Source, TreeError> {
    let Some(CValue::Obj(o)) = v else { return Err(wrong("the source of a curve is not an object")) };
    let unknown = || wrong("the source of a curve is of no kind that this version knows");
    let kind = text_of(o, "kind")?;
    Ok(match kind {
        "edge" => {
            let o = exactly(v, "the source", &["curve", "edge", "kind", "params", "range"])?;
            let curve = text_of(o, "curve")?;
            let params = list(o, "params")?.iter().map(|x| match x {
                CValue::Num(x) => Ok(*x),
                _ => Err(wrong("a parameter is not a number")),
            });
            Source::Edge {
                edge: name_of(o.get("edge").unwrap_or(&CValue::Null))?,
                range: vector(o, "range")?,
                curve: CurveKind::ALL.into_iter().find(|k| k.as_str() == curve).ok_or_else(unknown)?,
                params: params.collect::<Result<_, _>>()?,
            }
        }
        "loop" => {
            let o = exactly(v, "the source", &["edges", "kind", "loop", "outer"])?;
            Source::Loop {
                id: name_of(o.get("loop").unwrap_or(&CValue::Null))?,
                outer: flag(o, "outer")?,
                edges: list(o, "edges")?.iter().map(name_of).collect::<Result<_, _>>()?,
            }
        }
        _ => {
            let o = exactly(v, "the source", &["kind", "vertices"])?;
            Source::Mesh {
                kind: MeshEdge::ALL.into_iter().find(|k| k.as_str() == kind).ok_or_else(unknown)?,
                vertices: list(o, "vertices")?.iter().map(whole).collect::<Result<_, _>>()?,
            }
        }
    })
}

fn read_curves(o: &Members) -> Result<Curves, TreeError> {
    let mut curves = Vec::new();
    for v in list(o, "curves")? {
        let c = exactly(Some(v), "a curve", &["chord_error", "closed", "left_checked", "points", "source"])?;
        let points = list(c, "points")?.iter().map(|p| match p {
            CValue::Arr(a) => match a.as_slice() {
                [CValue::Num(x), CValue::Num(y), CValue::Num(z)] => Ok([*x, *y, *z]),
                _ => Err(wrong("a point of a curve is not three numbers")),
            },
            _ => Err(wrong("a point of a curve is not three numbers")),
        });
        let points: Vec<[f64; 3]> = points.collect::<Result<_, _>>()?;
        let source = read_source(c.get("source"))?;
        let along = match &source {
            Source::Edge { params, .. } => params.len(),
            Source::Mesh { vertices, .. } => vertices.len(),
            Source::Loop { .. } => points.len(),
        };
        if points.len() < 2 || along != points.len() {
            return Err(wrong("a curve has too few points, or not one for each parameter or vertex"));
        }
        let chord_error = number(c, "chord_error")?;
        curves.push(Curve {
            source,
            points,
            closed: flag(c, "closed")?,
            chord_error,
            left_checked: flag(c, "left_checked")?,
        });
    }
    Ok(Curves { curves, undecided: whole(o.get("undecided").unwrap_or(&CValue::Null))? })
}

/// The parameters by themselves: those that the variant needs are there, those that it does not use are not,
/// and each is in its range. Gives the name of the variant.
fn check_params(what: What, p: &Members) -> Result<&'static str, TreeError> {
    let name = text_of(p, "variant")?;
    let variant = what.variants().into_iter().find(|v| v.name == name);
    let variant = variant.ok_or_else(|| wrong("the variant is of no kind that this version knows"))?;
    for key in what.names() {
        let there = given(p, key).is_some();
        // A tolerance that the call does not name is stored as the one that was used.
        let must = variant.needs.contains(key) || *key == "topo_tol" && variant.may.contains(key);
        if must && !there || there && !must && !variant.may.contains(key) {
            return Err(wrong(&format!("{key} is missing, or the variant does not use it")));
        }
    }
    for key in ["chord_tol", "dihedral_min", "max_distance", "topo_tol"] {
        if given(p, key).is_some() {
            let x = number(p, key)?;
            if !(x.is_finite() && x >= 0.0) || x == 0.0 && key != "max_distance" || x > PI && key == "dihedral_min" {
                return Err(wrong(&format!("{key} is out of its range")));
            }
        }
    }
    Ok(variant.name)
}

fn given<'o>(o: &'o Members, key: &str) -> Option<&'o CValue> {
    o.get(key).filter(|v| !matches!(v, CValue::Null))
}

/// Whether `id` is what the text at `key` names, by its label or its UUID.
fn is_named(p: &Members, key: &str, id: &TopologyId) -> Result<bool, TreeError> {
    let name = text_of(p, key)?;
    Ok(match id {
        TopologyId::Imported(label) => label.as_str() == name,
        TopologyId::Derived(bytes) => Uuid::parse(name).is_ok_and(|u| u.as_bytes() == bytes),
    })
}

/// A list of queries of `N` numbers.
fn queries<const N: usize>(p: &Members, key: &str) -> Result<Vec<[f64; N]>, TreeError> {
    let bad = || wrong(&format!("{key} is not a list of 1 to {MAX_QUERIES} entries of {N} numbers"));
    let all = list(p, key)?;
    if all.is_empty() || all.len() > MAX_QUERIES {
        return Err(bad());
    }
    let one = |v: &CValue| -> Option<[f64; N]> {
        let CValue::Arr(a) = v else { return None };
        let a: Option<Vec<f64>> =
            a.iter().map(|x| if let CValue::Num(x) = x { Some(*x).filter(|x| x.is_finite()) } else { None }).collect();
        a?.try_into().ok()
    };
    all.iter().map(one).collect::<Option<_>>().ok_or_else(bad)
}

fn largest(v: &[f64]) -> f64 {
    v.iter().fold(0.0, |m: f64, x| if x.abs() > m { x.abs() } else { m })
}

/// Whether the points can be the answer to the queries.
fn fits_points(variant: &str, p: &Members, points: &Points) -> Result<(), TreeError> {
    let (uv, at) = if variant == "uv" {
        (queries::<2>(p, "uv")?, Vec::new())
    } else {
        (Vec::new(), queries::<3>(p, "locations")?)
    };
    if points.0.len() != uv.len() + at.len() {
        return Err(wrong("there is not one point for each query"));
    }
    for (k, o) in points.0.iter().enumerate() {
        let Outcome::Point(q) = o else { continue };
        let length = q.n.iter().map(|x| x * x).sum::<f64>();
        if (length - 1.0).abs() > 1e-9 {
            return Err(wrong("a normal is not a unit vector"));
        }
        let on_mesh = variant == "mesh";
        if (q.face.is_none(), q.uv.is_none(), q.triangle.is_some()) != (on_mesh, on_mesh, on_mesh) {
            return Err(wrong("a point of a mesh names a triangle, and one of a body a face and its parameters"));
        }
        if let (Some(id), Some(_)) = (&q.face, given(p, "face")) {
            if !is_named(p, "face", id)? {
                return Err(wrong("a point is on another face"));
            }
        }
        if uv.get(k).is_some_and(|uv| q.uv != Some(*uv)) {
            return Err(wrong("a point is at other parameters than its query"));
        }
        if let (Some(from), Some(_)) = (at.get(k), given(p, "max_distance")) {
            let d = [q.c[0] - from[0], q.c[1] - from[1], q.c[2] - from[2]];
            let d = fid_num::f::hypot(fid_num::f::hypot(d[0], d[1]).unwrap_or(f64::NAN), d[2]).unwrap_or(f64::NAN);
            // The foot and the distance are rounded, each for itself.
            let slack = 1e-12 * (1.0 + largest(&q.c) + largest(from));
            if d.is_nan() || d > number(p, "max_distance")? + slack {
                return Err(wrong("a point is farther from its location than max_distance"));
            }
        }
    }
    Ok(())
}

/// Whether the curves can be what was asked for.
fn fits_curves(variant: &str, p: &Members, curves: &Curves) -> Result<(), TreeError> {
    let all = &curves.curves;
    if all.iter().map(|c| c.points.len()).sum::<usize>() > MAX_CURVE_POINTS {
        return Err(wrong("the curves have more points than an element holds"));
    }
    if variant != "mesh_edges" && curves.undecided != 0 {
        return Err(wrong("undecided counts edges of a mesh, and this is none"));
    }
    match variant {
        "brep_edge" if all.len() != 1 => return Err(wrong("one edge has one curve")),
        "face_loops" if all.is_empty() => return Err(wrong("a face without a loop has no result")),
        _ => {}
    }
    for c in all {
        let good = match &c.source {
            Source::Edge { edge, range, params, .. } => {
                let ends = params.first() == Some(&range[0]) && params.last() == Some(&range[1]);
                let rising = params.windows(2).all(|w| matches!(w, [a, b] if a < b));
                variant == "brep_edge" && is_named(p, "edge", edge)? && ends && rising && !c.closed && c.left_checked
            }
            Source::Loop { .. } => variant == "face_loops" && c.closed,
            Source::Mesh { .. } => variant == "mesh_edges" && c.chord_error == 0.0 && c.left_checked,
        };
        if !good {
            return Err(wrong("a curve is not of the kind that the variant gives"));
        }
        if variant != "mesh_edges" && !(c.chord_error >= 0.0 && c.chord_error <= number(p, "chord_tol")?) {
            return Err(wrong("chord_error is above chord_tol"));
        }
    }
    let outer = |c: &Curve| matches!(c.source, Source::Loop { outer: true, .. });
    if all.windows(2).any(|w| matches!(w, [a, b] if outer(b) && !outer(a))) {
        return Err(wrong("an outer loop stands after an inner one"));
    }
    Ok(())
}

/// Whether `value` is one that the command can give.
pub(crate) fn check(what: What, value: &CValue) -> Result<(), TreeError> {
    let own = match what {
        What::Points => ["points", "undefined"],
        What::Edges => ["curves", "undecided"],
    };
    let keys = ["algorithm", "frame", "inputs", "output_digest", "params", "params_digest", own[0], own[1]];
    let o = exactly(Some(value), "it", &keys)?;
    let stands = o.get("params");
    let mut keys = what.names().to_vec();
    keys.push("variant");
    let params = exactly(stands, "params", &keys)?;
    let variant = check_params(what, params)?;
    let made = match what {
        What::Points => {
            let points = read_points(o)?;
            fits_points(variant, params, &points)?;
            points.digest()
        }
        What::Edges => {
            let curves = read_curves(o)?;
            fits_curves(variant, params, &curves)?;
            curves.digest()
        }
    };
    if digest(o, "output_digest")? != made {
        return Err(wrong("output_digest is not the digest of the result"));
    }
    unless_null(o.get("frame"), |_| Uuid::parse(text_of(o, "frame")?).map_err(|_| wrong("frame is not a UUID")))?;
    let inputs = list(o, "inputs")?;
    if inputs.len() != 1 {
        return Err(wrong("there is not one input"));
    }
    check_inputs(inputs)?;
    let algorithm =
        ConstructAlgorithmId::parse(text_of(o, "algorithm")?).map_err(|_| wrong("algorithm is not an ID"))?;
    let of = format!("construct.{}.{}@", algorithm.op(), variant);
    let command = what.event().trim_end_matches('1');
    if !algorithm.to_string().starts_with(&of) || command != format!("construct.{}@", algorithm.op()) {
        return Err(wrong("the algorithm is of another command or variant"));
    }
    if digest(o, "params_digest")? != digest_of(stands.unwrap_or(&CValue::Null))? {
        return Err(wrong("params_digest is not the digest of params"));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::nominal::{EXTRACT, SAMPLE};

    const FACE: &str = "01900000-0000-4000-8000-0000000000ff";

    fn label(s: &str) -> TopologyId {
        TopologyId::Imported(Label::new(s).unwrap())
    }

    /// One place for each query; the last ones have no point.
    fn points(on_mesh: bool, face: Option<TopologyId>) -> Points {
        let p = SurfacePoint { c: [0.1, 0.2, 0.3], n: [0.0, 0.6, 0.8], face: None, uv: None, triangle: Some(7) };
        let faces = match face {
            Some(f) => vec![f],
            // A label that reads like a UUID stays a label.
            None => vec![label("f 1"), label(FACE), TopologyId::Derived([9; 16])],
        };
        let mut out: Vec<Outcome> = if on_mesh {
            vec![Outcome::Point(p)]
        } else {
            let of = |f| SurfacePoint { face: Some(f), uv: Some([0.5, 0.25]), triangle: None, ..p.clone() };
            faces.into_iter().map(|f| Outcome::Point(of(f))).collect()
        };
        for reason in [
            PointReason::OutsideTrim,
            PointReason::NoProjection,
            PointReason::NotUnique,
            PointReason::NoNormal,
            PointReason::NotComputed("NonConvergence".into()),
        ] {
            out.push(Outcome::Undefined { reason, index: out.len() });
        }
        Points(out)
    }

    fn edges(sources: Vec<Source>, closed: bool, chord_error: f64, undecided: u64) -> Curves {
        let points = vec![[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]];
        let curve = |source| Curve { source, points: points.clone(), closed, chord_error, left_checked: true };
        Curves { curves: sources.into_iter().map(curve).collect(), undecided }
    }

    fn put(
        what: What,
        variant: &str,
        mut o: Members,
        digest: &fid_types::Digest,
        params: &[(&str, CValue)],
    ) -> Members {
        let mut all = Members::from([("variant".to_string(), text(variant))]);
        all.extend(what.names().iter().map(|k| (k.to_string(), CValue::Null)));
        all.extend(params.iter().map(|(k, v)| (k.to_string(), v.clone())));
        let params = CValue::Obj(all);
        let input = obj([
            ("digest", text(digest.as_str())),
            ("element", text("0190a3b2-0000-7000-8000-000000000001")),
            ("role", text("nominal")),
        ]);
        let command = what.event().trim_end_matches("@1");
        o.extend([
            ("algorithm".to_string(), text(&format!("{command}.{variant}@1.0.0"))),
            ("frame".to_string(), CValue::Null),
            ("inputs".to_string(), CValue::Arr(vec![input])),
            ("output_digest".to_string(), text(digest.as_str())),
            ("params_digest".to_string(), text(digest_of(&params).unwrap().as_str())),
            ("params".to_string(), params),
        ]);
        o
    }

    fn of_p(variant: &str, p: &Points, params: &[(&str, CValue)]) -> Members {
        put(What::Points, variant, of_points(p), &p.digest(), params)
    }

    fn of_c(variant: &str, c: &Curves, params: &[(&str, CValue)]) -> Members {
        put(What::Edges, variant, of_curves(c), &c.digest(), params)
    }

    fn at(n: usize) -> CValue {
        CValue::Arr((0..n).map(|_| nums(&[0.1, 0.2, 0.4])).collect())
    }

    fn uv(n: usize) -> CValue {
        CValue::Arr((0..n).map(|_| nums(&[0.5, 0.25])).collect())
    }

    fn edge(params: Vec<f64>) -> Source {
        Source::Edge { edge: label("e"), range: [0.0, 2.0], curve: CurveKind::Nurbs, params }
    }

    fn ring(outer: bool) -> Source {
        Source::Loop { id: TopologyId::Derived([1; 16]), outer, edges: vec![label("e"), label("g")] }
    }

    fn rim() -> Source {
        Source::Mesh { kind: MeshEdge::Boundary, vertices: vec![0, 1, 2] }
    }

    /// A value of each variant.
    fn values() -> Vec<(What, Members)> {
        let derived = TopologyId::Derived(*Uuid::parse(FACE).unwrap().as_bytes());
        let (tol, face) = (("topo_tol", num(1e-8)), ("face", text(FACE)));
        let far = ("max_distance", num(0.1));
        vec![
            (What::Points, of_p("mesh", &points(true, None), &[("locations", at(6)), far.clone()])),
            (What::Points, of_p("project", &points(false, None), &[("locations", at(8)), far, tol.clone()])),
            (What::Points, of_p("uv", &points(false, Some(derived)), &[("uv", uv(6)), face, tol])),
            (
                What::Edges,
                of_c(
                    "brep_edge",
                    &edges(vec![edge(vec![0.0, 1.0, 2.0])], false, 1e-7, 0),
                    &[("edge", text("e")), ("chord_tol", num(1e-7))],
                ),
            ),
            (
                What::Edges,
                of_c(
                    "face_loops",
                    &edges(vec![ring(true), ring(false)], true, 1e-7, 0),
                    &[("face", text("f")), ("chord_tol", num(1e-6))],
                ),
            ),
            (What::Edges, of_c("mesh_edges", &edges(vec![rim()], true, 0.0, 3), &[("dihedral_min", num(0.5))])),
        ]
    }

    /// Every number and every word of a result is under its digest, also after JSON.
    #[test]
    fn a_value_is_read_back_as_it_was_and_a_changed_one_is_refused() {
        fn numbers<'v>(v: &'v mut CValue, all: &mut Vec<&'v mut f64>) {
            match v {
                CValue::Num(x) => all.push(x),
                CValue::Arr(a) => a.iter_mut().for_each(|v| numbers(v, all)),
                CValue::Obj(o) => o.values_mut().for_each(|v| numbers(v, all)),
                _ => {}
            }
        }
        for (what, value) in values() {
            let key = if what == What::Points { "points" } else { "curves" };
            let value = CValue::Obj(value);
            let again = fid_canon::parse(&fid_canon::to_canonical_bytes(&value).unwrap()).unwrap();
            assert_eq!(check(what, &again), Ok(()));
            let CValue::Obj(o) = &again else { panic!() };
            let count = |o: &Members| {
                let mut v = o[key].clone();
                let mut all = Vec::new();
                numbers(&mut v, &mut all);
                all.len()
            };
            for i in 0..count(o) {
                let mut o = o.clone();
                let mut all = Vec::new();
                numbers(o.get_mut(key).unwrap(), &mut all);
                *all[i] += 1.0;
                assert!(check(what, &CValue::Obj(o)).is_err(), "{key} {i}");
            }
            for member in o.keys() {
                let mut less = o.clone();
                less.remove(member);
                assert!(check(what, &CValue::Obj(less)).is_err(), "without {member}");
                let mut other = o.clone();
                other.insert(member.clone(), text("x"));
                assert!(check(what, &CValue::Obj(other)).is_err(), "another {member}");
            }
            // The value of one command is not one of the other.
            assert!(check(if what == What::Points { What::Edges } else { What::Points }, &again).is_err());
        }
        assert_eq!(What::ALL.map(What::event), [SAMPLE, EXTRACT]);
    }

    /// A value whose digests are all right, but which its command cannot have made.
    #[test]
    fn a_result_has_to_fit_its_parameters() {
        let refused = |what, o: Members, why: &str| {
            let e = check(what, &CValue::Obj(o)).unwrap_err().to_string();
            assert!(e.contains(why), "{e} instead of {why}");
        };
        // Each parameter gone, given where it does not belong, and out of its range.
        for (what, o) in values() {
            let Some(CValue::Obj(params)) = o.get("params") else { panic!() };
            let with = |key: &str, v: CValue| {
                let mut p = params.clone();
                p.insert(key.to_string(), v);
                let p = CValue::Obj(p);
                let mut o = o.clone();
                o.insert("params_digest".into(), text(digest_of(&p).unwrap().as_str()));
                o.insert("params".into(), p);
                o
            };
            for (key, v) in params {
                let filled = match key.as_str() {
                    "variant" => continue,
                    "locations" => at(8),
                    "uv" => uv(8),
                    "face" | "edge" => text("e"),
                    _ => num(0.25),
                };
                if *v == CValue::Null {
                    if !(key == "face" && text_of(params, "variant").unwrap() == "project") {
                        refused(what, with(key, filled), "does not use it");
                    }
                    continue;
                }
                if key != "max_distance" {
                    refused(what, with(key, CValue::Null), "is missing");
                }
                if matches!(v, CValue::Num(_)) {
                    refused(what, with(key, num(-1.0)), "out of its range");
                    if key != "max_distance" {
                        refused(what, with(key, num(0.0)), "out of its range");
                    }
                }
            }
        }
        let tol = ("topo_tol", num(1e-8));
        let on = |change: &dyn Fn(&mut SurfacePoint)| {
            let mut p = points(false, None);
            let Outcome::Point(q) = &mut p.0[0] else { panic!() };
            change(q);
            p
        };
        let project =
            |p: &Points, n, max| of_p("project", p, &[("locations", at(n)), ("max_distance", num(max)), tol.clone()]);
        refused(What::Points, project(&points(false, None), 7, 0.1), "one point for each query");
        refused(What::Points, project(&points(false, None), 8, 0.099), "farther");
        refused(What::Points, project(&on(&|q| q.n = [0.0, 0.0, 0.9]), 8, 0.1), "unit vector");
        refused(What::Points, project(&on(&|q| q.triangle = Some(1)), 8, 0.1), "names a triangle");
        refused(What::Points, project(&on(&|q| q.uv = None), 8, 0.1), "names a triangle");
        refused(What::Points, project(&points(true, None), 6, 0.1), "names a triangle");
        let at_uv = |uv: CValue, face: &str| {
            of_p("uv", &points(false, Some(label("f"))), &[("uv", uv), ("face", text(face)), tol.clone()])
        };
        assert_eq!(check(What::Points, &CValue::Obj(at_uv(uv(6), "f"))), Ok(()));
        refused(What::Points, at_uv(uv(6), "g"), "another face");
        refused(What::Points, at_uv(CValue::Arr(vec![nums(&[0.5, 0.5]); 6]), "f"), "other parameters");
        refused(What::Points, at_uv(CValue::Arr(vec![nums(&[0.5]); 6]), "f"), "2 numbers");

        let brep = |c: &Curves, tol| of_c("brep_edge", c, &[("edge", text("e")), ("chord_tol", num(tol))]);
        let good = edges(vec![edge(vec![0.0, 1.0, 2.0])], false, 1e-7, 0);
        assert_eq!(check(What::Edges, &CValue::Obj(brep(&good, 1e-7))), Ok(()));
        refused(What::Edges, brep(&good, 1e-12), "above chord_tol");
        for (c, why) in [
            (edges(vec![edge(vec![0.0, 1.0, 1.5])], false, 0.0, 0), "not of the kind"),
            (edges(vec![edge(vec![0.0, 0.0, 2.0])], false, 0.0, 0), "not of the kind"),
            (edges(vec![edge(vec![0.0, 1.0, 2.0])], true, 0.0, 0), "not of the kind"),
            (edges(vec![ring(true)], true, 0.0, 0), "not of the kind"),
            (edges(vec![rim()], false, 0.0, 0), "not of the kind"),
            (edges(vec![edge(vec![0.0, 1.0, 2.0])], false, 0.0, 1), "undecided"),
            (edges(vec![edge(vec![0.0, 1.0, 2.0]); 2], false, 0.0, 0), "one curve"),
            (edges(vec![], false, 0.0, 0), "one curve"),
        ] {
            refused(What::Edges, brep(&c, 1e-6), why);
        }
        let loops = |c: &Curves| of_c("face_loops", c, &[("face", text("f")), ("chord_tol", num(1e-6))]);
        refused(What::Edges, loops(&edges(vec![ring(false), ring(true)], true, 0.0, 0)), "after an inner one");
        refused(What::Edges, loops(&edges(vec![], true, 0.0, 0)), "without a loop");
        let on_mesh = |c: &Curves| of_c("mesh_edges", c, &[("dihedral_min", num(0.5))]);
        assert_eq!(check(What::Edges, &CValue::Obj(on_mesh(&edges(vec![], false, 0.0, 0)))), Ok(()));
        refused(What::Edges, on_mesh(&edges(vec![rim()], false, 1e-9, 0)), "not of the kind");
        refused(What::Edges, on_mesh(&edges(vec![ring(true)], true, 0.0, 0)), "not of the kind");
    }

    /// The algorithm has to be that of the variant.
    #[test]
    fn the_algorithm_goes_with_the_variant() {
        let (_, mut o) = values().remove(2);
        o.insert("algorithm".into(), text("construct.sample_surface_points.mesh@1.0.0"));
        assert!(check(What::Points, &CValue::Obj(o.clone())).is_err());
        o.insert("algorithm".into(), text("construct.sample_surface_points.uv@1.1.0"));
        assert_eq!(check(What::Points, &CValue::Obj(o)), Ok(()));
    }
}
