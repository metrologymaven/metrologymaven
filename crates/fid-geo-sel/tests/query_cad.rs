//! Acceptance tests AC-1..AC-5 for `GEO.SEL.QUERY.CAD` (`fid_geo_sel::query::cad`).
//!
//! Fixture `fixtures/geo/sel/query/cad_bracket` (body, membership and expected results) is
//! written by its independent exact-arithmetic oracle `make_cad_bracket.py`. Every case runs on
//! both representations of the bracket: faces with imported labels, and the same body without
//! labels (derived UUIDv5 topology IDs, which the oracle computes with hashlib).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::f64::consts::{FRAC_PI_2, TAU};

use fid_geo_cad::{
    derive_pcurves, validate, Adjacency, Body, BodyBuilder, Curve2, CurveDef, CurveParams, EntityIx, FailReason, Frame,
    Label, PcurveError, Pcurves, Sense, SurfaceDef, SurfaceParams, TopologyId as CadId, TrimCurve, DEFAULT_TOL_M,
    DEFAULT_VALID_TOL_M,
};
use fid_geo_frame::{AngleUnit, AuthoredQuantity, Unit};
use fid_geo_nurbs::{NurbsCurve, NurbsCurveParts};
use fid_geo_sel::model::{Domain, EntityId, IndexSet, SelError};
use fid_geo_sel::query::{
    evaluate, parse_entity_id, parse_query, CadEvaluator, CadEvaluatorImpl, CadMembership, CadPred, CadSetupError,
    EvalContext, EvalError, Expr, Member, Predicate, SelectionQuery, TopologyId, Unresolved, ANGLE_FLOOR_RAD,
    MAX_TANGENT_NESTING,
};
use fid_geo_types::{Aabb, CadBodyRef, FrameRef, GeometryElement, Mesh};
use fid_types::Digest;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/geo/sel/query/cad_bracket/");

// ---------------------------------------------------------------- minimal JSON reader

#[derive(Debug, Clone)]
enum J {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(BTreeMap<String, J>),
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn string(&mut self) -> String {
        assert_eq!(self.s[self.i], b'"');
        self.i += 1;
        let mut raw = Vec::new();
        while self.s[self.i] != b'"' {
            if self.s[self.i] == b'\\' {
                // Only `\"` and `\\` occur in the fixtures (the query texts).
                self.i += 1;
                assert!(matches!(self.s[self.i], b'"' | b'\\'), "unsupported escape");
            }
            raw.push(self.s[self.i]);
            self.i += 1;
        }
        self.i += 1;
        String::from_utf8(raw).unwrap()
    }

    fn value(&mut self) -> J {
        self.ws();
        let c = self.s[self.i];
        match c {
            b'"' => J::Str(self.string()),
            b'n' | b't' | b'f' => {
                for (w, v) in [("null", J::Null), ("true", J::Bool(true)), ("false", J::Bool(false))] {
                    if self.s[self.i..].starts_with(w.as_bytes()) {
                        self.i += w.len();
                        return v;
                    }
                }
                panic!("bad literal at {}", self.i)
            }
            b'[' | b'{' => {
                self.i += 1;
                let (mut arr, mut obj) = (Vec::new(), BTreeMap::new());
                let close = if c == b'[' { b']' } else { b'}' };
                loop {
                    self.ws();
                    if self.s[self.i] == close {
                        self.i += 1;
                        break;
                    }
                    if c == b'[' {
                        arr.push(self.value());
                    } else {
                        let k = self.string();
                        self.ws();
                        assert_eq!(self.s[self.i], b':');
                        self.i += 1;
                        assert!(obj.insert(k, self.value()).is_none(), "duplicate key");
                    }
                    self.ws();
                    if self.s[self.i] == b',' {
                        self.i += 1;
                    }
                }
                if c == b'[' {
                    J::Arr(arr)
                } else {
                    J::Obj(obj)
                }
            }
            _ => {
                let start = self.i;
                while matches!(self.s[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    self.i += 1;
                }
                J::Num(std::str::from_utf8(&self.s[start..self.i]).unwrap().parse().unwrap())
            }
        }
    }
}

impl J {
    fn get(&self, k: &str) -> &J {
        self.opt(k).unwrap_or_else(|| panic!("missing key {k}"))
    }
    fn opt(&self, k: &str) -> Option<&J> {
        match self {
            J::Obj(m) => m.get(k),
            _ => panic!("not an object"),
        }
    }
    fn arr(&self) -> &[J] {
        match self {
            J::Arr(v) => v,
            _ => panic!("not an array"),
        }
    }
    fn str(&self) -> &str {
        match self {
            J::Str(s) => s,
            _ => panic!("not a string"),
        }
    }
    fn f(&self) -> f64 {
        match self {
            J::Num(x) => *x,
            _ => panic!("not a number"),
        }
    }
    fn u(&self) -> usize {
        let x = self.f();
        assert!(x >= 0.0 && x.fract() == 0.0);
        x as usize
    }
    fn bool(&self) -> bool {
        match self {
            J::Bool(b) => *b,
            _ => panic!("not a bool"),
        }
    }
    fn is_null(&self) -> bool {
        matches!(self, J::Null)
    }
    fn v3(&self) -> [f64; 3] {
        let v: Vec<f64> = self.arr().iter().map(J::f).collect();
        assert_eq!(v.len(), 3);
        [v[0], v[1], v[2]]
    }
}

fn load(name: &str) -> J {
    let text = std::fs::read(format!("{DIR}{name}")).unwrap();
    assert!(!text.contains(&b'\r'), "{name} must have LF line endings");
    let mut p = Parser { s: &text, i: 0 };
    let v = p.value();
    p.ws();
    assert_eq!(p.i, text.len(), "trailing bytes in {name}");
    v
}

// ---------------------------------------------------------------- fixture -> body

fn uuid(s: &str) -> EntityId {
    parse_entity_id(s).unwrap_or_else(|| panic!("bad uuid {s}"))
}

fn frame(g: &J) -> Frame {
    Frame { origin: g.get("origin").v3(), axis: g.get("axis").v3(), ref_dir: g.get("ref_dir").v3() }
}

fn curve(g: &J) -> CurveDef {
    let p = match g.get("type").str() {
        // GEO.NURBS.ANALYTIC: a line runs along its reference direction.
        "line" => CurveParams::Line { frame: frame(g) },
        "circle" => CurveParams::Circle { frame: frame(g), radius: g.get("radius").f() },
        t => panic!("curve type {t}"),
    };
    CurveDef::analytic(p).unwrap()
}

fn surface(g: &J) -> SurfaceDef {
    let p = match g.get("type").str() {
        "plane" => SurfaceParams::Plane { frame: frame(g) },
        "cylinder" => SurfaceParams::Cylinder { frame: frame(g), radius: g.get("radius").f() },
        t => panic!("surface type {t}"),
    };
    SurfaceDef::analytic(p).unwrap()
}

fn sense(j: &J) -> Sense {
    match j.str() {
        "same" => Sense::Same,
        "reversed" => Sense::Reversed,
        s => panic!("sense {s}"),
    }
}

fn range(e: &J) -> [f64; 2] {
    if let Some(r) = e.opt("range") {
        let v = r.arr();
        return [v[0].f(), v[1].f()];
    }
    let q = e.get("range_quarter_turns").arr();
    [q[0].f() * FRAC_PI_2, q[1].f() * FRAC_PI_2]
}

/// The bracket's builder; `face_label` maps a face's fixture label to the label it gets
/// (`None`: derived ID), and edge labels are kept only when `edge_labels`.
fn builder_with(doc: &J, face_label: &dyn Fn(&str) -> Option<String>, edge_labels: bool) -> BodyBuilder {
    let mut b = BodyBuilder::new(uuid(doc.get("body_id").str()).to_bytes());
    for v in doc.get("vertices").arr() {
        b.add_vertex(v.get("point").v3(), None);
    }
    for e in doc.get("edges").arr() {
        let label = if edge_labels { e.opt("label").map(J::str) } else { None };
        b.add_edge(Some(curve(e.get("curve"))), e.get("start").u(), e.get("end").u(), range(e), label);
    }
    for c in doc.get("coedges").arr() {
        b.add_coedge(c.get("edge").u(), sense(c.get("sense")), None, None);
    }
    for l in doc.get("loops").arr() {
        b.add_loop(l.get("coedges").arr().iter().map(J::u).collect(), l.get("outer").bool(), None);
    }
    for f in doc.get("faces").arr() {
        let label = face_label(f.get("label").str());
        b.add_face(
            surface(f.get("surface")),
            sense(f.get("sense")),
            f.get("loops").arr().iter().map(J::u).collect(),
            label.as_deref(),
        );
    }
    for s in doc.get("shells").arr() {
        b.add_shell(s.get("faces").arr().iter().map(J::u).collect(), s.get("closed").bool());
    }
    b
}

/// The two representations of the bracket: imported labels, and derived IDs only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rep {
    Labelled,
    Derived,
}

const REPS: [Rep; 2] = [Rep::Labelled, Rep::Derived];

fn bracket(rep: Rep) -> Body {
    let doc = load("body.json");
    let b = match rep {
        Rep::Labelled => builder_with(&doc, &|l| Some(l.to_string()), true),
        Rep::Derived => builder_with(&doc, &|_| None, false),
    };
    b.build().unwrap()
}

fn pcurves(body: &Body) -> Pcurves {
    let p = derive_pcurves(body, DEFAULT_TOL_M).unwrap();
    assert!(p.errors().is_empty(), "{:?}", p.errors());
    p
}

fn element_of(body: &Body) -> GeometryElement {
    let aabb = Aabb::new([0.0, 0.0, 0.0], [6.0, 2.0, 4.0]).unwrap();
    GeometryElement::CadBody(CadBodyRef::new(
        FrameRef::from_bytes([4; 16]),
        *body.id(),
        Digest::from_bytes([3; 32]),
        aabb,
    ))
}

// ---------------------------------------------------------------- membership

#[derive(Debug, Clone, Default)]
struct Groups {
    groups: BTreeMap<EntityId, Vec<Member>>,
    layers: BTreeMap<EntityId, Vec<Member>>,
}

impl CadMembership for Groups {
    fn group(&self, id: EntityId) -> Result<Vec<Member>, Unresolved> {
        self.groups.get(&id).cloned().ok_or(Unresolved)
    }
    fn layer(&self, id: EntityId) -> Result<Vec<Member>, Unresolved> {
        self.layers.get(&id).cloned().ok_or(Unresolved)
    }
}

fn membership(rep: Rep) -> Groups {
    let doc = load("membership.json");
    let read = |list: &J| -> BTreeMap<EntityId, Vec<Member>> {
        let mut out = BTreeMap::new();
        for g in list.arr() {
            let members = g
                .get("members")
                .arr()
                .iter()
                .map(|m| {
                    let body = uuid(m.get("body").str());
                    let face = m.get("face");
                    if face.is_null() {
                        return Member::whole_body(body);
                    }
                    let id = match rep {
                        Rep::Labelled => CadId::Imported(Label::new(face.str()).unwrap()),
                        Rep::Derived => CadId::Derived(uuid(m.get("face_derived").str()).to_bytes()),
                    };
                    Member::face(body, id)
                })
                .collect();
            out.insert(uuid(g.get("id").str()), members);
        }
        out
    };
    Groups { groups: read(doc.get("groups")), layers: read(doc.get("layers")) }
}

/// The members of every group and layer returned shuffled (Fisher-Yates, SplitMix64 seed 47).
struct Shuffled<'a>(&'a Groups);

struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

fn shuffle(mut v: Vec<Member>) -> Vec<Member> {
    let mut rng = SplitMix64(47);
    for i in (1..v.len()).rev() {
        let j = (rng.next_u64() % (i as u64 + 1)) as usize;
        v.swap(i, j);
    }
    v
}

impl CadMembership for Shuffled<'_> {
    fn group(&self, id: EntityId) -> Result<Vec<Member>, Unresolved> {
        self.0.group(id).map(shuffle)
    }
    fn layer(&self, id: EntityId) -> Result<Vec<Member>, Unresolved> {
        self.0.layer(id).map(shuffle)
    }
}

/// The members in reverse order.
struct Reversed<'a>(&'a Groups);

impl CadMembership for Reversed<'_> {
    fn group(&self, id: EntityId) -> Result<Vec<Member>, Unresolved> {
        self.0.group(id).map(|mut v| {
            v.reverse();
            v
        })
    }
    fn layer(&self, id: EntityId) -> Result<Vec<Member>, Unresolved> {
        self.0.layer(id).map(|mut v| {
            v.reverse();
            v
        })
    }
}

// ---------------------------------------------------------------- running queries

fn run(ev: &dyn CadEvaluator, element: &GeometryElement, text: &str) -> Result<IndexSet, EvalError> {
    let q = parse_query(text.as_bytes()).unwrap_or_else(|e| panic!("{text}: {e}"));
    let ctx = EvalContext { element, near: None, cad: Some(ev) };
    evaluate(&q, &ctx)
}

fn run_ast(
    ev: &dyn CadEvaluator,
    element: &GeometryElement,
    domain: Domain,
    root: Expr,
) -> Result<IndexSet, EvalError> {
    let ctx = EvalContext { element, near: None, cad: Some(ev) };
    evaluate(&SelectionQuery { domain, root }, &ctx)
}

fn members(s: &IndexSet) -> Vec<u64> {
    s.iter().collect()
}

fn case<'j>(expected: &'j J, name: &str) -> &'j J {
    expected.get("cases").arr().iter().find(|c| c.get("name").str() == name).unwrap_or_else(|| panic!("case {name}"))
}

fn query_of(c: &J, rep: Rep) -> &str {
    match rep {
        Rep::Labelled => c.get("query").str(),
        Rep::Derived => c.get("query_derived").str(),
    }
}

fn expected_set(c: &J) -> Vec<u64> {
    c.get("expected").arr().iter().map(|x| x.u() as u64).collect()
}

const BODY: &str = "0190b2c4-5d6e-7f80-9a1b-2c3d4e5f6071";
const OTHER_BODY: &str = "0190b2c4-5d6e-7f80-9a1b-2c3d4e5f6072";

fn deg(text: &str) -> AuthoredQuantity {
    AuthoredQuantity::parse(text, Unit::Angle(AngleUnit::Deg)).unwrap()
}

fn face_ids_expr(ids: &[&str]) -> Expr {
    Expr::Pred(Predicate::FaceIds {
        body: uuid(BODY),
        ids: ids.iter().map(|s| TopologyId::new((*s).to_string()).unwrap()).collect(),
    })
}

fn tangent_expr(seed: Expr, angle: AuthoredQuantity) -> Expr {
    Expr::Pred(Predicate::TangentGrow { seed: Box::new(seed), angle })
}

fn unresolved(detail: &str) -> EvalError {
    EvalError::UnresolvedReference { channel: None, index: None, detail: detail.to_string() }
}

fn invalid(detail: &str) -> EvalError {
    EvalError::InvalidPredicate { detail: detail.to_string() }
}

// ---------------------------------------------------------------- fixture checks

#[test]
fn fixture_is_a_valid_body_matching_the_oracle_tables() {
    let expected = load("expected.json");
    for rep in REPS {
        let body = bracket(rep);
        let report = validate(&body, DEFAULT_VALID_TOL_M, None).unwrap();
        assert!(report.is_valid(), "{rep:?}: {report:?}");
        assert_eq!(body.faces().len(), expected.get("face_count").u());
        assert_eq!(body.edges().len(), expected.get("edge_count").u());
        assert_eq!(*body.id(), uuid(expected.get("body").str()).to_bytes());
        pcurves(&body);
        for f in expected.get("faces").arr() {
            let index = f.get("index").u();
            let id = body.faces()[index].id().to_string();
            match rep {
                // Display escapes an imported label in quotes (C6).
                Rep::Labelled => assert_eq!(id, format!("{:?}", f.get("label").str())),
                // The oracle's hashlib UUIDv5 equals the GEO.CAD.TOPO.MODEL derivation.
                Rep::Derived => assert_eq!(id, f.get("derived_id").str()),
            }
        }
    }
    // The oracle's exact angles: four tangent edges, one sharp 90 degree edge.
    let angles: Vec<u64> =
        expected.get("shared_edge_angles").arr().iter().map(|a| a.get("degrees").u() as u64).collect();
    assert_eq!(angles, [0, 0, 0, 0, 90]);
}

#[test]
fn every_oracle_case_on_both_representations() {
    let expected = load("expected.json");
    let cases = expected.get("cases").arr();
    assert_eq!(cases.len(), 30);
    let mut checked = 0usize;
    for rep in REPS {
        let body = bracket(rep);
        let adj = Adjacency::build(&body);
        let pc = pcurves(&body);
        let groups = membership(rep);
        let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
        let element = element_of(&body);
        for c in cases {
            let name = c.get("name").str();
            let got = run(&ev, &element, query_of(c, rep));
            if let Some(code) = c.opt("error") {
                let err = got.expect_err(name);
                assert_eq!(err.code(), code.str(), "{rep:?} {name}: {err}");
            } else {
                let set = got.unwrap_or_else(|e| panic!("{rep:?} {name}: {e}"));
                assert_eq!(members(&set), expected_set(c), "{rep:?} {name}");
                let domain = if name.ends_with("_edges") { Domain::Edges } else { Domain::Faces };
                assert_eq!(set.domain(), domain, "{rep:?} {name}");
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 60);
}

// ---------------------------------------------------------------- acceptance criteria

#[test]
fn ac1_tangent_chain_stops_at_the_sharp_edge() {
    let expected = load("expected.json");
    let c = case(&expected, "ac1_tangent_1deg_from_F1");
    // F4, F1, F2, F5, F3 (canonical 0, 1, 3, 4, 5): the three planes and two fillets, not F6.
    assert_eq!(expected_set(c), [0, 1, 3, 4, 5]);
    for rep in REPS {
        let body = bracket(rep);
        let adj = Adjacency::build(&body);
        let pc = pcurves(&body);
        let groups = membership(rep);
        let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
        let set = run(&ev, &element_of(&body), query_of(c, rep)).unwrap();
        assert_eq!(members(&set), [0, 1, 3, 4, 5], "{rep:?}");
        assert!(!set.contains(2), "{rep:?}: the fourth plane F6 is not selected");
    }
}

#[test]
fn ac2_wide_angle_includes_the_fourth_plane() {
    let expected = load("expected.json");
    for (name, all) in
        [("ac2_tangent_91deg_from_F1", true), ("tangent_90deg_from_F1", true), ("tangent_89deg_from_F1", false)]
    {
        let c = case(&expected, name);
        for rep in REPS {
            let body = bracket(rep);
            let adj = Adjacency::build(&body);
            let pc = pcurves(&body);
            let groups = membership(rep);
            let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
            let set = run(&ev, &element_of(&body), query_of(c, rep)).unwrap();
            assert_eq!(members(&set), expected_set(c), "{rep:?} {name}");
            assert_eq!(set.contains(2), all, "{rep:?} {name}");
        }
    }
}

#[test]
fn ac3_group_and_layer_equal_the_membership_lists() {
    let expected = load("expected.json");
    for (name, want) in [("in_group_G1", &[3u64, 4][..]), ("in_layer_L1", &[0, 1, 2][..])] {
        let c = case(&expected, name);
        assert_eq!(expected_set(c), want);
        for rep in REPS {
            let body = bracket(rep);
            let adj = Adjacency::build(&body);
            let pc = pcurves(&body);
            let groups = membership(rep);
            let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
            let set = run(&ev, &element_of(&body), query_of(c, rep)).unwrap();
            assert_eq!(members(&set), want, "{rep:?} {name}");
        }
    }
}

#[test]
fn ac4_missing_face_and_mesh_target() {
    let body = bracket(Rep::Labelled);
    let adj = Adjacency::build(&body);
    let pc = pcurves(&body);
    let groups = membership(Rep::Labelled);
    let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
    let element = element_of(&body);
    let q = format!(r#"{{"v":1,"domain":"faces","where":{{"face_ids":{{"body":"{BODY}","ids":["F9","F1"]}}}}}}"#);
    assert_eq!(run(&ev, &element, &q), Err(unresolved(&format!("face \"F9\" does not exist on body {BODY}"))));

    // in_group on a mesh target: the CAD evaluator refuses the element.
    let mesh = GeometryElement::Mesh(
        Mesh::from_points(
            FrameRef::from_bytes([9; 16]),
            &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            &[[0, 1, 2]],
        )
        .unwrap(),
    );
    let g1 = "0190b2c4-0000-7000-8000-000000000a01";
    for domain in ["triangles", "points"] {
        let q = format!(r#"{{"v":1,"domain":"{domain}","where":{{"in_group":{{"group":"{g1}"}}}}}}"#);
        let d = if domain == "points" { Domain::Points } else { Domain::Triangles };
        assert_eq!(run(&ev, &mesh, &q), Err(EvalError::DomainMismatch { predicate: "in_group", domain: d }));
    }
    for (pred, w) in [
        ("face_ids", format!(r#"{{"face_ids":{{"body":"{BODY}","ids":["F1"]}}}}"#)),
        ("in_layer", r#"{"in_layer":{"layer":"0190b2c4-0000-7000-8000-000000000b01"}}"#.to_string()),
        ("in_body", format!(r#"{{"in_body":{{"body":"{BODY}"}}}}"#)),
        ("tangent_grow", r#"{"tangent_grow":{"seed":{"all":{}},"angle":{"text":"1","unit":"deg"}}}"#.to_string()),
    ] {
        let q = format!(r#"{{"v":1,"domain":"triangles","where":{w}}}"#);
        assert_eq!(run(&ev, &mesh, &q), Err(EvalError::DomainMismatch { predicate: pred, domain: Domain::Triangles }));
    }
    // AC-4's own case, a faces query on a mesh: GEO.SEL.QUERY.EVAL reports domain_mismatch
    // naming the first CAD predicate in canonical order (REQ-004), on faces and on edges.
    for (domain, d) in [("faces", Domain::Faces), ("edges", Domain::Edges)] {
        let q = format!(r#"{{"v":1,"domain":"{domain}","where":{{"in_group":{{"group":"{g1}"}}}}}}"#);
        assert_eq!(run(&ev, &mesh, &q), Err(EvalError::DomainMismatch { predicate: "in_group", domain: d }));
    }
    let q = format!(
        r#"{{"v":1,"domain":"faces","where":{{"or":[{{"not":{{"in_layer":{{"layer":"{g1}"}}}}}},{{"in_body":{{"body":"{BODY}"}}}}]}}}}"#
    );
    // Canonical order sorts the `or` operands by their canonical bytes: in_body before not.
    assert_eq!(run(&ev, &mesh, &q), Err(EvalError::DomainMismatch { predicate: "in_body", domain: Domain::Faces }));
    // Without a CAD predicate the element still lacks the domain: element_mismatch.
    let q = r#"{"v":1,"domain":"faces","where":{"all":{}}}"#;
    assert_eq!(run(&ev, &mesh, q).unwrap_err().code(), "element_mismatch");
}

#[test]
fn ac5_membership_order_does_not_change_results() {
    let expected = load("expected.json");
    let names = [
        "in_group_G1",
        "in_group_G2",
        "in_group_G_empty",
        "in_layer_L1",
        "or_group_layer",
        "and_layer_face_ids",
        "err_in_group_member_face_missing",
        "err_in_group_member_not_a_face",
        "err_in_group_three_bad_members",
    ];
    for rep in REPS {
        let body = bracket(rep);
        let adj = Adjacency::build(&body);
        let pc = pcurves(&body);
        let groups = membership(rep);
        // The shuffle really reorders the four members of G1.
        let g1 = uuid("0190b2c4-0000-7000-8000-000000000a01");
        assert_ne!(Shuffled(&groups).group(g1).unwrap(), groups.group(g1).unwrap());
        // ... and the six members of G_bad2, three of them bad (two absent faces and an edge).
        let bad2 = uuid("0190b2c4-0000-7000-8000-000000000a06");
        assert_ne!(Shuffled(&groups).group(bad2).unwrap(), groups.group(bad2).unwrap());
        let mut rev = groups.group(bad2).unwrap();
        rev.reverse();
        assert_ne!(Shuffled(&groups).group(bad2).unwrap(), rev);
        let shuffled = Shuffled(&groups);
        let reversed = Reversed(&groups);
        let plain = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
        let ev_s = CadEvaluatorImpl::new(&adj, &pc, &shuffled).unwrap();
        let ev_r = CadEvaluatorImpl::new(&adj, &pc, &reversed).unwrap();
        let element = element_of(&body);
        for name in names {
            let q = query_of(case(&expected, name), rep);
            let a = run(&plain, &element, q);
            assert_eq!(run(&ev_s, &element, q), a, "{rep:?} {name}");
            assert_eq!(run(&ev_r, &element, q), a, "{rep:?} {name}");
        }
        // Every order names the same bad member: the smallest in member order, "AAA" in both
        // representations (its derived stand-in ...fffe sorts first among the derived IDs).
        let q = query_of(case(&expected, "err_in_group_three_bad_members"), rep);
        let named = match rep {
            Rep::Labelled => "\"AAA\"",
            Rep::Derived => "0190b2c4-0000-7000-8000-00000000fffe",
        };
        let want = Err(unresolved(&format!(
            "group 0190b2c4-0000-7000-8000-000000000a06 member face {named} does not exist on body {BODY}"
        )));
        for ev in [&plain, &ev_s, &ev_r] {
            assert_eq!(run(ev, &element, q), want, "{rep:?}");
        }
    }
}

// ---------------------------------------------------------------- exact error outcomes

#[test]
fn unresolved_references_name_what_is_missing() {
    let body = bracket(Rep::Labelled);
    let adj = Adjacency::build(&body);
    let pc = pcurves(&body);
    let groups = membership(Rep::Labelled);
    let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
    let element = element_of(&body);
    let faces = |w: &str| format!(r#"{{"v":1,"domain":"faces","where":{w}}}"#);
    let cases = [
        (
            format!(r#"{{"face_ids":{{"body":"{OTHER_BODY}","ids":["F1"]}}}}"#),
            format!("body {OTHER_BODY} does not exist on the target (its body is {BODY})"),
        ),
        (
            format!(r#"{{"in_body":{{"body":"{OTHER_BODY}"}}}}"#),
            format!("body {OTHER_BODY} does not exist on the target (its body is {BODY})"),
        ),
        (
            r#"{"in_group":{"group":"0190b2c4-0000-7000-8000-000000000a0f"}}"#.to_string(),
            "group 0190b2c4-0000-7000-8000-000000000a0f does not exist".to_string(),
        ),
        (
            r#"{"in_layer":{"layer":"0190b2c4-0000-7000-8000-000000000b0f"}}"#.to_string(),
            "layer 0190b2c4-0000-7000-8000-000000000b0f does not exist".to_string(),
        ),
        (
            r#"{"in_group":{"group":"0190b2c4-0000-7000-8000-000000000a04"}}"#.to_string(),
            format!("group 0190b2c4-0000-7000-8000-000000000a04 member face \"NOPE\" does not exist on body {BODY}"),
        ),
        (
            r#"{"in_group":{"group":"0190b2c4-0000-7000-8000-000000000a05"}}"#.to_string(),
            format!("\"E5\" names an entity of kind edge on body {BODY}, not a face"),
        ),
        (
            format!(r#"{{"face_ids":{{"body":"{BODY}","ids":["E5"]}}}}"#),
            format!("\"E5\" names an entity of kind edge on body {BODY}, not a face"),
        ),
    ];
    for (w, detail) in cases {
        assert_eq!(run(&ev, &element, &faces(&w)), Err(unresolved(&detail)), "{w}");
    }

    // A CAD target that is another body than the one the evaluator holds.
    let aabb = Aabb::new([0.0; 3], [1.0; 3]).unwrap();
    let other = GeometryElement::CadBody(CadBodyRef::new(
        FrameRef::from_bytes([4; 16]),
        uuid(OTHER_BODY).to_bytes(),
        Digest::from_bytes([3; 32]),
        aabb,
    ));
    let q = faces(&format!(r#"{{"in_body":{{"body":"{OTHER_BODY}"}}}}"#));
    assert_eq!(
        run(&ev, &other, &q),
        Err(unresolved(&format!("target CAD body {OTHER_BODY} is not the body {BODY} this evaluator holds")))
    );

    // The derived representation: an absent UUID and a group member naming an absent face.
    let body = bracket(Rep::Derived);
    let adj = Adjacency::build(&body);
    let pc = pcurves(&body);
    let groups = membership(Rep::Derived);
    let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
    let absent = "0190b2c4-0000-7000-8000-00000000ffff";
    let q = faces(&format!(r#"{{"face_ids":{{"body":"{BODY}","ids":["{absent}"]}}}}"#));
    assert_eq!(run(&ev, &element, &q), Err(unresolved(&format!("face \"{absent}\" does not exist on body {BODY}"))));
    let q = faces(r#"{"in_group":{"group":"0190b2c4-0000-7000-8000-000000000a04"}}"#);
    assert_eq!(
        run(&ev, &element, &q),
        Err(unresolved(&format!(
            "group 0190b2c4-0000-7000-8000-000000000a04 member face {absent} does not exist on body {BODY}"
        )))
    );
}

#[test]
fn a_label_equal_to_another_faces_derived_id_is_ambiguous() {
    let doc = load("body.json");
    // The derived ID of canonical face 0 (F4) when F4 has no label.
    let plain = builder_with(&doc, &|_| None, false).build().unwrap();
    let f4_derived = plain.faces()[0].id().to_string();
    // Give F1 that string as its imported label; F4 keeps its derived ID.
    let label = f4_derived.clone();
    let body = builder_with(&doc, &move |l| (l == "F1").then(|| label.clone()), false).build().unwrap();
    assert_eq!(body.faces()[0].id().to_string(), f4_derived);
    let adj = Adjacency::build(&body);
    let pc = pcurves(&body);
    let groups = Groups::default();
    let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
    let q = format!(r#"{{"v":1,"domain":"faces","where":{{"face_ids":{{"body":"{BODY}","ids":["{f4_derived}"]}}}}}}"#);
    assert_eq!(
        run(&ev, &element_of(&body), &q),
        Err(unresolved(&format!(
            "face \"{f4_derived}\" is ambiguous on body {BODY}: it is both an imported label and a derived ID"
        )))
    );
}

#[test]
fn tangent_grow_refuses_bad_angles_and_deep_nesting() {
    let body = bracket(Rep::Labelled);
    let adj = Adjacency::build(&body);
    let pc = pcurves(&body);
    let groups = Groups::default();
    let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
    let element = element_of(&body);
    for text in ["-1", "181"] {
        let a = deg(text);
        let si = a.si();
        let root = tangent_expr(face_ids_expr(&["F1"]), a);
        assert_eq!(
            run_ast(&ev, &element, Domain::Faces, root),
            Err(invalid(&format!("tangent_grow angle {si:e} rad is outside [0, pi]")))
        );
    }
    // MAX_TANGENT_NESTING nested growths are evaluated; one more is refused.
    let nest = |n: usize| {
        let mut e = face_ids_expr(&["F6"]);
        for _ in 0..n {
            e = tangent_expr(e, deg("1"));
        }
        e
    };
    let set = run_ast(&ev, &element, Domain::Faces, nest(MAX_TANGENT_NESTING)).unwrap();
    assert_eq!(members(&set), [2]);
    assert_eq!(
        run_ast(&ev, &element, Domain::Faces, nest(MAX_TANGENT_NESTING + 1)),
        Err(invalid("tangent_grow seeds nested deeper than 32"))
    );
    // The nesting counter is restored after a refusal.
    assert_eq!(members(&run_ast(&ev, &element, Domain::Faces, nest(2)).unwrap()), [2]);
}

#[test]
fn tangent_grow_checks_the_seed_set() {
    let body = bracket(Rep::Labelled);
    let adj = Adjacency::build(&body);
    let pc = pcurves(&body);
    let groups = Groups::default();
    let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
    let element = element_of(&body);
    let seed = face_ids_expr(&["F1"]);
    let angle = deg("1");
    let pred = CadPred::TangentGrow { seed: &seed, angle: &angle };
    let points = |_: &Expr| IndexSet::from_indices(Domain::Points, &[0], 1).map_err(EvalError::from);
    assert_eq!(
        ev.eval(&element, Domain::Faces, &pred, &points),
        Err(invalid("tangent_grow seed is a Points set, not a faces set"))
    );
    let beyond = |_: &Expr| IndexSet::from_indices(Domain::Faces, &[6], 7).map_err(EvalError::from);
    assert_eq!(
        ev.eval(&element, Domain::Faces, &pred, &beyond),
        Err(EvalError::Sel(SelError::IndexOutOfRange { index: 6, count: 6 }))
    );
    let failing = |_: &Expr| -> Result<IndexSet, EvalError> { Err(invalid("seed failed")) };
    assert_eq!(ev.eval(&element, Domain::Faces, &pred, &failing), Err(invalid("seed failed")));
    let empty = |_: &Expr| -> Result<IndexSet, EvalError> { Ok(IndexSet::empty(Domain::Faces)) };
    assert_eq!(ev.eval(&element, Domain::Faces, &pred, &empty), Ok(IndexSet::empty(Domain::Faces)));
}

#[test]
fn zero_degrees_still_crosses_exactly_tangent_edges() {
    // The oracle's exact angle of the four fillet edges is 0; the computed one is a few
    // roundings, within ANGLE_FLOOR_RAD.
    let expected = load("expected.json");
    let c = case(&expected, "tangent_0deg_from_F3");
    assert_eq!(expected_set(c), [0, 1, 3, 4, 5]);
    assert_eq!(ANGLE_FLOOR_RAD.to_bits(), 0x3d30_0000_0000_0000, "2^-44");
    for rep in REPS {
        let body = bracket(rep);
        let adj = Adjacency::build(&body);
        let pc = pcurves(&body);
        let groups = membership(rep);
        let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
        assert_eq!(members(&run(&ev, &element_of(&body), query_of(c, rep)).unwrap()), [0, 1, 3, 4, 5], "{rep:?}");
    }
}

// ---------------------------------------------------------------- trim curves and failures

/// The coedge IDs of the edge with imported label `label`, with the faces they lie on.
fn coedges_of(body: &Body, adj: &Adjacency<'_>, label: &str) -> Vec<(usize, String)> {
    let id = CadId::Imported(Label::new(label).unwrap());
    let mut out = Vec::new();
    for c in adj.coedges_of_edge(&id).unwrap() {
        let Some(EntityIx::Coedge(ix)) = body.lookup(&c) else { panic!("coedge") };
        let lp = body.r#loop(body.coedge(ix).unwrap().r#loop()).unwrap();
        out.push((ix.index(), body.face(lp.face()).unwrap().id().to_string()));
    }
    out
}

#[test]
fn a_missing_trim_curve_fails_closed_only_where_it_is_needed() {
    let body = bracket(Rep::Labelled);
    let adj = Adjacency::build(&body);
    let mut pc = pcurves(&body);
    // Break the trim curve of the sharp edge E5 on its F6 side.
    let sides = coedges_of(&body, &adj, "E5");
    let (c, _) = sides.iter().find(|(_, f)| f == "\"F6\"").unwrap().clone();
    let Some(EntityIx::Coedge(cix)) = body.lookup(body.coedges()[c].id()) else { panic!("coedge") };
    let failure =
        PcurveError::PcurveFailed { coedge: cix, best_deviation_m: f64::INFINITY, reason: FailReason::Tolerance };
    pc.curves[c] = Err(failure);
    let groups = Groups::default();
    let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
    let element = element_of(&body);
    let coedge_id = body.coedges()[c].id().to_string();
    let want = invalid(&format!(
        "tangent_grow: the dihedral angle at edge \"E5\" cannot be evaluated: coedge {coedge_id} has no trim curve ({failure})"
    ));
    // Growing from F1 reaches F5, whose edge E5 to F6 must be decided: refused.
    assert_eq!(
        run_ast(&ev, &element, Domain::Faces, tangent_expr(face_ids_expr(&["F1"]), deg("1"))),
        Err(want.clone())
    );
    assert_eq!(run_ast(&ev, &element, Domain::Faces, tangent_expr(face_ids_expr(&["F6"]), deg("1"))), Err(want));
    // Faces and groups never evaluate an angle.
    let set = run_ast(&ev, &element, Domain::Faces, face_ids_expr(&["F6"])).unwrap();
    assert_eq!(members(&set), [2]);
}

#[test]
fn imported_pcurves_are_evaluated_at_the_edge_parameter() {
    let body = bracket(Rep::Labelled);
    let adj = Adjacency::build(&body);
    let element = element_of(&body);
    let groups = Groups::default();
    // Edge L1 (x = 2, z = 0, along +y, t in [0, 2]) between F1 (plane z = 0: uv = (x, y)) and F2
    // (fillet: u = 3 pi / 2, v = y), here labelled through its coedges' faces.
    let base = pcurves(&body);
    let mut l1 = Vec::new();
    for (c, co) in body.coedges().iter().enumerate() {
        let e = body.edge(co.edge()).unwrap();
        let p0 = body.vertex(e.start()).unwrap().point();
        let p1 = body.vertex(e.end()).unwrap().point();
        if p0 == [2.0, 0.0, 0.0] && p1 == [2.0, 2.0, 0.0] {
            let lp = body.r#loop(co.r#loop()).unwrap();
            l1.push((c, body.face(lp.face()).unwrap().id().to_string()));
        }
    }
    assert_eq!(l1.len(), 2);
    let line = |c: &str| {
        let uv0 = if c == "\"F1\"" { [2.0, 0.0] } else { [3.0 * FRAC_PI_2, 0.0] };
        Curve2::line(uv0, [0.0, 1.0]).unwrap()
    };
    let nurbs = |c: &str, hi: f64| {
        let u = if c == "\"F1\"" { 2.0 } else { 3.0 * FRAC_PI_2 };
        let curve = NurbsCurve::new(NurbsCurveParts {
            degree: 1,
            knots: vec![0.0, 0.0, hi, hi],
            ctrl: vec![[u, 0.0, 0.0], [u, hi, 0.0]],
            weights: None,
            periodic: false,
        })
        .unwrap();
        Curve2::nurbs(curve).unwrap()
    };
    let grow = tangent_expr(face_ids_expr(&["F1"]), deg("1"));
    for kind in ["line", "nurbs"] {
        let mut pc = base.clone();
        for (c, f) in &l1 {
            let p = if kind == "line" { line(f) } else { nurbs(f, 2.0) };
            pc.curves[*c] = Ok(TrimCurve::Imported(p));
        }
        let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
        assert_eq!(members(&run_ast(&ev, &element, Domain::Faces, grow.clone()).unwrap()), [0, 1, 3, 4, 5], "{kind}");
    }
    // A NURBS pcurve whose domain [0, 1] does not cover the edge range [0, 2].
    let mut pc = base.clone();
    let (c, f) = &l1[0];
    pc.curves[*c] = Ok(TrimCurve::Imported(nurbs(f, 1.0)));
    let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
    let err = run_ast(&ev, &element, Domain::Faces, grow.clone()).unwrap_err();
    let EvalError::InvalidPredicate { detail } = &err else { panic!("{err:?}") };
    let coedge_id = body.coedges()[*c].id().to_string();
    assert!(
        detail.starts_with(&format!(
            "tangent_grow: the dihedral angle at edge {} cannot be evaluated: coedge {coedge_id}: its imported pcurve cannot be evaluated (",
            body.edge(body.coedges()[*c].edge()).unwrap().id()
        )),
        "{detail}"
    );
    // A line pcurve that overflows to non-finite parameters.
    let mut pc = base;
    pc.curves[*c] = Ok(TrimCurve::Imported(Curve2::line([0.0, 0.0], [f64::MAX, 0.0]).unwrap()));
    let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
    assert_eq!(
        run_ast(&ev, &element, Domain::Faces, grow),
        Err(invalid(&format!(
            "tangent_grow: the dihedral angle at edge {} cannot be evaluated: coedge {coedge_id}: its trim curve gives non-finite parameters",
            body.edge(body.coedges()[*c].edge()).unwrap().id()
        )))
    );
}

#[test]
fn pcurves_of_another_body_are_refused() {
    let body = bracket(Rep::Labelled);
    let adj = Adjacency::build(&body);
    let empty = Pcurves { curves: Vec::new(), charts: Vec::new(), windings: Vec::new() };
    let groups = Groups::default();
    let err = CadEvaluatorImpl::new(&adj, &empty, &groups).err().unwrap();
    assert_eq!(err, CadSetupError::PcurveCount { coedges: 24, curves: 0 });
    assert_eq!(err.code(), "pcurve_count");
    assert_eq!(err.to_string(), "pcurve_count: 0 trim curves for a body of 24 coedges");
    let mut no_charts = pcurves(&body);
    no_charts.charts.clear();
    let err = CadEvaluatorImpl::new(&adj, &no_charts, &groups).err().unwrap();
    assert_eq!(err, CadSetupError::ChartCount { faces: 6, charts: 0 });
    assert_eq!(err.code(), "chart_count");
    assert_eq!(err.to_string(), "chart_count: 0 face charts for a body of 6 faces");
}

/// Two planar triangles sharing one edge whose parameter range spans the whole f64 range.
#[test]
fn an_edge_range_that_overflows_is_refused() {
    let id = uuid(BODY).to_bytes();
    let mut b = BodyBuilder::new(id);
    let v: Vec<usize> = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, -1.0, 0.0]]
        .iter()
        .map(|p| b.add_vertex(*p, None))
        .collect();
    let e0 = b.add_edge(None, v[0], v[1], [-f64::MAX, f64::MAX], Some("wide"));
    let e1 = b.add_edge(None, v[1], v[2], [0.0, 1.0], None);
    let e2 = b.add_edge(None, v[2], v[0], [0.0, 1.0], None);
    let e3 = b.add_edge(None, v[0], v[3], [0.0, 1.0], None);
    let e4 = b.add_edge(None, v[3], v[1], [0.0, 1.0], None);
    let c: Vec<usize> = [(e0, Sense::Same), (e1, Sense::Same), (e2, Sense::Same), (e3, Sense::Same), (e4, Sense::Same)]
        .iter()
        .map(|&(e, s)| b.add_coedge(e, s, None, None))
        .collect();
    let c0r = b.add_coedge(e0, Sense::Reversed, None, None);
    let l0 = b.add_loop(vec![c[0], c[1], c[2]], true, None);
    let l1 = b.add_loop(vec![c0r, c[3], c[4]], true, None);
    let z = Frame { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] };
    let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame: z }).unwrap();
    let f0 = b.add_face(plane.clone(), Sense::Same, vec![l0], Some("A"));
    let f1 = b.add_face(plane, Sense::Same, vec![l1], Some("B"));
    b.add_shell(vec![f0, f1], false);
    let body = b.build().unwrap();
    let adj = Adjacency::build(&body);
    let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
    let groups = Groups::default();
    let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
    let element = element_of(&body);
    let seed = Expr::Pred(Predicate::FaceIds { body: uuid(BODY), ids: vec![TopologyId::new("A".into()).unwrap()] });
    assert_eq!(
        run_ast(&ev, &element, Domain::Faces, tangent_expr(seed, deg("1"))),
        Err(invalid(
            "tangent_grow: the dihedral angle at edge \"wide\" cannot be evaluated: its parameter range width overflows"
        ))
    );
}

/// A full cylinder band: its seam edge is used twice by the one face and leads nowhere, even
/// when the seam coedges have no trim curve.
#[test]
fn seam_edges_are_skipped() {
    let id = uuid(BODY).to_bytes();
    let mut b = BodyBuilder::new(id);
    let v0 = b.add_vertex([1.0, 0.0, 0.0], None);
    let v1 = b.add_vertex([1.0, 0.0, 1.0], None);
    let z = |h: f64| Frame { origin: [0.0, 0.0, h], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] };
    let circle = |h: f64| CurveDef::analytic(CurveParams::Circle { frame: z(h), radius: 1.0 }).unwrap();
    let bottom = b.add_edge(Some(circle(0.0)), v0, v0, [0.0, TAU], None);
    let top = b.add_edge(Some(circle(1.0)), v1, v1, [0.0, TAU], None);
    let seam_line = Frame { origin: [1.0, 0.0, 0.0], axis: [1.0, 0.0, 0.0], ref_dir: [0.0, 0.0, 1.0] };
    let seam = b.add_edge(
        Some(CurveDef::analytic(CurveParams::Line { frame: seam_line }).unwrap()),
        v0,
        v1,
        [0.0, 1.0],
        Some("seam"),
    );
    let cs = [
        b.add_coedge(bottom, Sense::Same, None, None),
        b.add_coedge(seam, Sense::Same, None, None),
        b.add_coedge(top, Sense::Reversed, None, None),
        b.add_coedge(seam, Sense::Reversed, None, None),
    ];
    let lp = b.add_loop(cs.to_vec(), true, None);
    let cyl = SurfaceDef::analytic(SurfaceParams::Cylinder { frame: z(0.0), radius: 1.0 }).unwrap();
    let f = b.add_face(cyl, Sense::Same, vec![lp], Some("W"));
    b.add_shell(vec![f], false);
    let body = b.build().unwrap();
    let adj = Adjacency::build(&body);
    let mut pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
    for (c, _) in coedges_of(&body, &adj, "seam") {
        let Some(EntityIx::Coedge(cix)) = body.lookup(body.coedges()[c].id()) else { panic!("coedge") };
        pc.curves[c] =
            Err(PcurveError::PcurveFailed { coedge: cix, best_deviation_m: 0.0, reason: FailReason::CurveEval });
    }
    let groups = Groups::default();
    let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
    let seed = Expr::Pred(Predicate::FaceIds { body: uuid(BODY), ids: vec![TopologyId::new("W".into()).unwrap()] });
    let set = run_ast(&ev, &element_of(&body), Domain::Faces, tangent_expr(seed, deg("180"))).unwrap();
    assert_eq!(members(&set), [0]);
}

#[test]
fn in_body_on_an_empty_body_is_empty() {
    let body = BodyBuilder::new(uuid(BODY).to_bytes()).build().unwrap();
    let adj = Adjacency::build(&body);
    let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
    let groups = Groups::default();
    let ev = CadEvaluatorImpl::new(&adj, &pc, &groups).unwrap();
    for (domain, d) in [("faces", Domain::Faces), ("edges", Domain::Edges)] {
        let q = format!(r#"{{"v":1,"domain":"{domain}","where":{{"in_body":{{"body":"{BODY}"}}}}}}"#);
        assert_eq!(run(&ev, &element_of(&body), &q), Ok(IndexSet::empty(d)));
    }
}
