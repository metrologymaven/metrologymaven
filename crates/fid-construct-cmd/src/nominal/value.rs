//! The value of an element of surface points or edge curves, and what it has to look like. An event is
//! checked when a command makes it and again on each replay: the result is read back from the value and
//! its digest compared with `output_digest`, so no damaged value becomes an element.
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

use fid_canon::CValue;
use fid_construct::contract::ConstructAlgorithmId;
use fid_construct::deriv_edge::{Curve, CurveKind, Curves, MeshEdge, Source};
use fid_construct::deriv_spt::{Outcome, PointReason, Points, SurfacePoint};
use fid_fit_cmd::shape::{digest, exactly, number, text as text_of, vector, wrong, Members};
use fid_fit_cmd::{num, nums, obj, text};
use fid_geo_cad::{Label, TopologyId};
use fid_geo_cmd::valued::digest_of;
use fid_project::{TreeError, Uuid};

use super::What;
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

/// Whether `value` is one that the command can give.
pub(crate) fn check(what: What, value: &CValue) -> Result<(), TreeError> {
    let own = match what {
        What::Points => ["points", "undefined"],
        What::Edges => ["curves", "undecided"],
    };
    let keys = ["algorithm", "frame", "inputs", "output_digest", "params", "params_digest", own[0], own[1]];
    let o = exactly(Some(value), "it", &keys)?;
    let made = match what {
        What::Points => read_points(o)?.digest(),
        What::Edges => read_curves(o)?.digest(),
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
    let stands = o.get("params");
    let mut keys = what.names().to_vec();
    keys.push("variant");
    let params = exactly(stands, "params", &keys)?;
    let algorithm =
        ConstructAlgorithmId::parse(text_of(o, "algorithm")?).map_err(|_| wrong("algorithm is not an ID"))?;
    let of = format!("construct.{}.{}@", algorithm.op(), text_of(params, "variant")?);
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

    fn label(s: &str) -> TopologyId {
        TopologyId::Imported(Label::new(s).unwrap())
    }

    fn points() -> Points {
        let p = SurfacePoint {
            c: [0.1, 0.2, 0.3],
            n: [0.0, 0.0, 1.0],
            face: Some(label("f 1")),
            uv: Some([0.5, 0.25]),
            triangle: None,
        };
        // A label that reads like a UUID stays a label.
        let odd = "01900000-0000-4000-8000-0000000000ff";
        let mut out = vec![
            Outcome::Point(p.clone()),
            Outcome::Point(SurfacePoint { face: Some(label(odd)), ..p.clone() }),
            Outcome::Point(SurfacePoint { face: Some(TopologyId::Derived([9; 16])), ..p.clone() }),
            Outcome::Point(SurfacePoint { face: None, uv: None, triangle: Some(7), ..p }),
        ];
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

    fn edges() -> Curves {
        let line = vec![[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]];
        let curve =
            |source, closed| Curve { source, points: line.clone(), closed, chord_error: 1e-7, left_checked: true };
        let edge =
            Source::Edge { edge: label("e"), range: [0.0, 2.0], curve: CurveKind::Nurbs, params: vec![0.0, 1.0, 2.0] };
        let ring = Source::Loop { id: TopologyId::Derived([1; 16]), outer: true, edges: vec![label("e"), label("g")] };
        let rim = Source::Mesh { kind: MeshEdge::Boundary, vertices: vec![0, 1, 2] };
        Curves { curves: vec![curve(edge, false), curve(ring, true), curve(rim, true)], undecided: 3 }
    }

    fn whole_value(what: What) -> Members {
        let (mut o, digest, algorithm) = match what {
            What::Points => (of_points(&points()), points().digest(), "construct.sample_surface_points.uv@1.0.0"),
            What::Edges => (of_curves(&edges()), edges().digest(), "construct.extract_edge.brep_edge@1.0.0"),
        };
        let mut params = Members::from([("variant".to_string(), text(algorithm.split(['.', '@']).nth(2).unwrap()))]);
        params.extend(what.names().iter().map(|k| (k.to_string(), CValue::Null)));
        let params = CValue::Obj(params);
        let input = obj([
            ("digest", text(digest.as_str())),
            ("element", text("0190a3b2-0000-7000-8000-000000000001")),
            ("role", text("nominal")),
        ]);
        o.extend([
            ("algorithm".to_string(), text(algorithm)),
            ("frame".to_string(), CValue::Null),
            ("inputs".to_string(), CValue::Arr(vec![input])),
            ("output_digest".to_string(), text(digest.as_str())),
            ("params_digest".to_string(), text(digest_of(&params).unwrap().as_str())),
            ("params".to_string(), params),
        ]);
        o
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
        for (what, key) in [(What::Points, "points"), (What::Edges, "curves")] {
            let value = CValue::Obj(whole_value(what));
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

    /// The algorithm has to be that of the variant.
    #[test]
    fn the_algorithm_goes_with_the_variant() {
        let mut o = whole_value(What::Points);
        o.insert("algorithm".into(), text("construct.sample_surface_points.mesh@1.0.0"));
        assert!(check(What::Points, &CValue::Obj(o.clone())).is_err());
        o.insert("algorithm".into(), text("construct.sample_surface_points.uv@1.1.0"));
        assert_eq!(check(What::Points, &CValue::Obj(o)), Ok(()));
    }
}
